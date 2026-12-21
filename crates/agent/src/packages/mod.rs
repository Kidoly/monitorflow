//! Package operations (ADR-0031): one [`PackageManager`] per OS family,
//! the `apply_updates` command and the periodic [`PackageReport`]; the
//! source configuration commands in [`configure`] (ADR-0035).
//!
//! Privileged steps run through `sudo -n` with fixed command lines (see
//! [`exec`]): updates go to the root helper in [`update`] (ADR-0036).
//! Everything else runs as the agent's user.
//!
//! On Windows, [`windows_update`] takes the place of apt, dnf and the root
//! helpers, which are Unix only (ADR-0047, ADR-0049).

#[cfg(unix)]
pub mod app_update;
#[cfg(unix)]
pub mod apply;
#[cfg(unix)]
pub mod apt;
#[cfg(unix)]
pub mod configure;
#[cfg(unix)]
pub mod dnf;
#[cfg(unix)]
pub mod exclude;
pub mod exec;
#[cfg(unix)]
pub mod flatpak;
pub mod msi;
#[cfg(unix)]
pub mod snap;
#[cfg(unix)]
pub mod sources;
#[cfg(unix)]
pub mod third_party;
#[cfg(unix)]
pub mod update;
pub mod windows_update;
pub mod winget;

use std::sync::Arc;
use std::time::Duration;

use monitorflow_common::command;
use monitorflow_common::proto::v1::{
    MajorUpgradeReport, Package, PackageManagerStatus, PackageReport, StorageReport,
    ThirdPartyPackage, WindowsUpdateSource,
};
use tokio::sync::watch;

#[cfg(unix)]
use crate::os::OsFamily;
use crate::shutdown::Shutdown;
use crate::unix_ms;
#[cfg(unix)]
pub use apply::ApplyUpdatesHandler;
#[cfg(unix)]
pub use configure::{SourcesAction, SourcesHandler};
pub use exec::{Run, Tools};

/// Wait before collecting again after a failed collection, when shorter
/// than the report interval (ADR-0049).
pub const REPORT_RETRY: Duration = Duration::from_secs(5 * 60);

/// Most held packages a report lists, as the server keeps them.
pub const MAX_HELD: usize = 10_000;

/// Longest stderr line quoted in an error.
const STDERR_QUOTED: usize = 200;
/// Longest helper error line, which quotes a command line and its stderr.
const HELPER_QUOTED: usize = 600;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PackageError {
    #[error("cannot run {0}: {1}")]
    Spawn(String, String),
    #[error("`{0}` did not finish in time")]
    Timeout(String),
    #[error("`{line}` exited with {code}: {stderr}")]
    Failed {
        line: String,
        code: i32,
        stderr: String,
    },
    /// A root helper failed; its own error line.
    #[error("{0}")]
    Helper(String),
    /// Refused on a host outside the package families (ADR-0063).
    #[error("package updates are not available on this system")]
    Unavailable,
}

impl PackageError {
    pub fn failed(run: &Run) -> Self {
        let stderr = String::from_utf8_lossy(&run.stderr);
        let first = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        Self::Failed {
            line: run.line.clone(),
            code: run.code,
            stderr: first.chars().take(STDERR_QUOTED).collect(),
        }
    }

    /// A root helper's failure: its last stderr line, where it prints
    /// `Error: …` after the output of what it ran.
    pub fn helper(run: &Run) -> Self {
        let stderr = String::from_utf8_lossy(&run.stderr);
        let last = stderr.lines().rev().find(|l| !l.trim().is_empty());
        match last {
            Some(line) => {
                let line = line.strip_prefix("Error: ").unwrap_or(line);
                Self::Helper(line.chars().take(HELPER_QUOTED).collect())
            }
            None => Self::failed(run),
        }
    }
}

/// What the agent reads of the host's package manager; upgrades go
/// through the root helper ([`update`]).
#[async_trait::async_trait]
pub trait PackageManager: Send + Sync + 'static {
    /// Installed packages with their upgradable version, from cached
    /// metadata.
    async fn inventory(&self) -> Result<Vec<Package>, PackageError>;
    async fn reboot_required(&self) -> Result<bool, PackageError>;
    /// Where Windows Update takes updates from (ADR-0086); `None` on
    /// Linux, and when it cannot be read.
    async fn windows_update_source(&self) -> Option<WindowsUpdateSource> {
        None
    }
    /// The system volumes and MonitorFlow's snapshots of them (ADR-0094);
    /// `None` on Windows.
    async fn storage(&self) -> Option<StorageReport> {
        None
    }
    /// Third-party apps and the status of every third-party manager of the
    /// platform (ADR-0138); empty when not collected.
    async fn third_party(&self) -> ThirdParty {
        ThirdParty::default()
    }
    /// The next release, the checks before upgrading to it and the last
    /// major upgrade (ADR-0182); `None` where there are none.
    async fn major_upgrade(&self, _packages: &[Package]) -> Option<MajorUpgradeReport> {
        None
    }
    /// OS packages the host holds, which apt and dnf leave alone whatever
    /// an update asks (ADR-0237): `apt-mark showhold`, or the names of
    /// dnf's version locks. Empty when there are none or it cannot tell.
    async fn held(&self) -> Vec<String> {
        Vec::new()
    }
}

/// The third-party part of a [`PackageReport`] (ADR-0138).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ThirdParty {
    pub packages: Vec<ThirdPartyPackage>,
    pub managers: Vec<PackageManagerStatus>,
}

/// apt on the Debian family, dnf on the RHEL family, none elsewhere.
#[cfg(unix)]
pub fn for_family(family: OsFamily, tools: Tools) -> Option<Arc<dyn PackageManager>> {
    match family {
        OsFamily::Debian => Some(Arc::new(apt::Apt::new(tools))),
        OsFamily::Rhel => Some(Arc::new(dnf::Dnf::new(tools))),
        OsFamily::Linux => None,
    }
}

/// Package names from the server reach a command line; see
/// [`command::valid_package_name`].
pub use command::valid_package_name as valid_name;

/// Collects package reports and publishes the latest one to the stream,
/// which sends it on the current connection, or on the next one when
/// disconnected.
#[derive(Clone)]
pub struct Reports {
    manager: Arc<dyn PackageManager>,
    latest: watch::Sender<Option<PackageReport>>,
}

impl Reports {
    /// Reports from `manager`, and the receiver for the stream.
    pub fn new(manager: Arc<dyn PackageManager>) -> (Self, watch::Receiver<Option<PackageReport>>) {
        let (latest, rx) = watch::channel(None);
        (Self { manager, latest }, rx)
    }

    /// Collects a report and publishes it; false when it failed. A
    /// failure is logged and publishes nothing: an empty inventory would
    /// look like a wiped host.
    pub async fn collect(&self) -> bool {
        let packages = match self.manager.inventory().await {
            Ok(packages) => packages,
            Err(error) => {
                tracing::warn!(%error, "cannot list installed packages; no package report");
                return false;
            }
        };
        let reboot_required = self
            .manager
            .reboot_required()
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "cannot tell whether a reboot is required; reporting none");
                false
            });
        let upgradable = packages
            .iter()
            .filter(|p| !p.upgradable_version.is_empty())
            .count();
        tracing::info!(
            packages = packages.len(),
            upgradable,
            reboot_required,
            "package report collected"
        );
        let windows_update_source = self.manager.windows_update_source().await;
        let storage = self.manager.storage().await.map(Box::new);
        let third_party = self.manager.third_party().await;
        let major_upgrade = self.manager.major_upgrade(&packages).await.map(Box::new);
        let mut held = self.manager.held().await;
        held.truncate(MAX_HELD);
        self.latest.send_replace(Some(PackageReport {
            packages,
            reboot_required,
            collected_at_unix_ms: unix_ms(),
            windows_update_source,
            storage,
            third_party: third_party.packages,
            managers: third_party.managers,
            major_upgrade,
            held,
        }));
        true
    }

    /// Sends the last report again with the major upgrade's progress as
    /// it stands now (ADR-0182), keeping its packages: apt's lists are not
    /// trustworthy halfway through an upgrade. Nothing before a first
    /// report.
    pub async fn refresh_major_upgrade(&self) {
        let Some(mut report) = self.latest.borrow().clone() else {
            return;
        };
        let fresh = self.manager.major_upgrade(&[]).await;
        let progress = fresh.and_then(|f| f.progress);
        match report.major_upgrade.as_deref_mut() {
            Some(part) => part.progress = progress,
            None if progress.is_some() => {
                report.major_upgrade = Some(Box::new(MajorUpgradeReport {
                    progress,
                    ..MajorUpgradeReport::default()
                }));
            }
            None => return,
        }
        report.collected_at_unix_ms = unix_ms();
        self.latest.send_replace(Some(report));
    }

    /// Collects at once, then every `interval`, or after [`REPORT_RETRY`]
    /// when a collection failed, until `shutdown`.
    pub async fn run(self, interval: Duration, mut shutdown: Shutdown) {
        loop {
            let wait = if self.collect().await {
                interval
            } else {
                interval.min(REPORT_RETRY)
            };
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = shutdown.wait() => return,
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
