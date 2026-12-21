//! Windows Update (ADR-0049). The agent's account cannot install updates,
//! so the `update-service` of this binary, the Windows service
//! `MonitorFlowUpdate` running as LocalSystem, makes every Windows Update
//! Agent call. The agent sends it typed requests on a named pipe that only
//! SYSTEM and the agent's service SID may open.
//!
//! This module is the part both sides share and that builds everywhere,
//! so Linux tests cover it: the pipe protocol and its framing, request
//! checks, which pending updates a request selects, how updates become
//! [`Package`]s, the pipe's DACL and the service SID it names. [`client`]
//! holds the agent's side; the COM calls and the pipe itself are in
//! `wua` and `pipe`, Windows only. [`source`] reads where updates come
//! from (ADR-0086). Approvals, holds and software from the catalogue
//! follow ADR-0188.

pub mod client;
#[cfg(windows)]
pub mod pipe;
pub mod source;
#[cfg(windows)]
pub mod wua;

use base64::Engine;
use monitorflow_common::command::{
    valid_windows_update_name, APPLY_UPDATES, PROCESS_CHANGE, REGISTRY_CHANGE, SELF_UPDATE,
    SERVICE_CHANGE, SOFTWARE,
};
use monitorflow_common::proto::v1::software_change::Action;
use monitorflow_common::proto::v1::{
    ApplyUpdates, Command, Package, PackageManager, SelfUpdate, SoftwareChange,
};
use monitorflow_common::software;
use monitorflow_common::third_party;
use prost::Message;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::helper_trust::{self, HelperRequest, Place};
use crate::packages::msi::MsiPackage;

/// The pipe the update service listens on.
pub const PIPE_NAME: &str = r"\\.\pipe\MonitorFlowUpdate";
/// Name of the update service.
pub const SERVICE_NAME: &str = "MonitorFlowUpdate";
/// Name of the agent's service, whose SID may open the pipe.
pub const AGENT_SERVICE: &str = "MonitorFlowAgent";
/// Longest request read from the pipe.
pub const MAX_REQUEST_BYTES: usize = 64 * 1024;
/// Longest reply read from the pipe.
pub const MAX_REPLY_BYTES: usize = 16 * 1024 * 1024;
/// Most update names in one request.
pub const MAX_NAMES: usize = 1024;

/// Classification GUIDs of Windows Update, lower case, with their English
/// names: the names Windows gives are localized.
const CLASSIFICATIONS: [(&str, &str); 10] = [
    ("e6cf1350-c01b-414d-a61f-263d14d133b4", "Critical Updates"),
    ("e0789628-ce08-4437-be74-2495b842f43b", "Definition Updates"),
    ("ebfc1fc5-71a4-4f7b-9aca-3b9a503104a0", "Drivers"),
    ("b54e7d24-7add-428f-8b75-90a396fa584f", "Feature Packs"),
    (SECURITY_UPDATES, "Security Updates"),
    ("68c5b0a3-d1a6-4553-ae49-01d3a7827828", "Service Packs"),
    ("b4832bd8-e735-4761-8daf-37f882276dab", "Tools"),
    ("28bc880e-0592-4cbf-8f95-c79b17911d5f", "Update Rollups"),
    ("cd5ffd1e-e932-4e3a-bf74-18bf0b1bbd83", "Updates"),
    (UPGRADES, "Upgrades"),
];
const SECURITY_UPDATES: &str = "0fa1201d-4330-4fa8-8ae9-b877473b6441";
/// Feature updates to a new Windows version: only installed when named.
const UPGRADES: &str = "3689bdc8-b205-4af4-8d4a-a63924c5e9d5";

/// What to install, as in ADR-0036's update spec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Every pending update but feature upgrades.
    All,
    /// Pending security updates, of `updates` when not empty.
    Security,
    /// The pending updates named, at least one.
    Named,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Security => "security",
            Self::Named => "named",
        }
    }
}

/// What a signed command asks of the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// Install the updates of an `apply_updates`.
    Install,
    /// Restart after them, when the command allows it.
    Reboot,
    /// Install the staged release of a `self_update`.
    SelfUpdate,
    /// Update the winget apps of an `apply_updates` (ADR-0139).
    Winget,
    /// [`Self::Install`] for a command with approvals or holds
    /// (ADR-0188). A service that predates them refuses the step, rather
    /// than install what the command holds.
    InstallApproved,
    /// [`Self::Winget`] for a command that holds apps (ADR-0188).
    WingetApproved,
    /// Install or remove the winget packages of a `software` command
    /// (ADR-0188).
    Software,
    /// Install or remove the MSI packages of a `software` command
    /// (ADR-0188). A service that predates them refuses the step.
    SoftwareMsi,
    /// End a process and what it started, from the Processes tab
    /// (ADR-0241). A service that predates the tabs refuses the step.
    ProcessChange,
    /// Start, stop or restart a service, or set its start at boot, from
    /// the Services tab (ADR-0241).
    ServiceChange,
    /// Write the registry, from the Registry tab (ADR-0241).
    RegistryChange,
}

impl Step {
    fn as_str(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Reboot => "reboot",
            Self::SelfUpdate => "self_update",
            Self::Winget => "winget",
            Self::InstallApproved => "install_approved",
            Self::WingetApproved => "winget_approved",
            Self::Software => "software",
            Self::SoftwareMsi => "software_msi",
            Self::ProcessChange => "process_change",
            Self::ServiceChange => "service_change",
            Self::RegistryChange => "registry_change",
        }
    }

    /// A change of the Processes, Services or Registry tab (ADR-0241).
    pub fn tool_change(self) -> bool {
        matches!(
            self,
            Self::ProcessChange | Self::ServiceChange | Self::RegistryChange
        )
    }

    /// The step that runs the OS part of `apply`.
    pub fn install_for(apply: &ApplyUpdates) -> Self {
        if apply.classifications.is_empty() && apply.hold.is_empty() {
            Self::Install
        } else {
            Self::InstallApproved
        }
    }

    /// The step that runs the winget part of `apply`.
    pub fn winget_for(apply: &ApplyUpdates) -> Self {
        if apply.third_party.iter().any(|s| !s.hold.is_empty()) {
            Self::WingetApproved
        } else {
            Self::Winget
        }
    }
}

/// A package of a software install or removal, on the pipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WingetPackage {
    pub id: String,
    /// The source to install from; empty for a removal.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
}

/// A request on the pipe: `{"op": "scan"}`, or `{"op": "signed", "command":
/// "…", "step": "install"}` for anything that changes the host. The
/// agent's account writes the pipe and is not believed (ADR-0108): the
/// service runs `install`, `reboot` and `self_update` only as [`authorized`]
/// gives them, from a command the central server signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    /// Pending and installed updates, and whether a restart is pending.
    Scan,
    /// Whether a restart is pending.
    Status,
    Install {
        kind: Kind,
        /// KB numbers or update IDs.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        updates: Vec<String>,
        /// The classifications approved, by English name; empty for
        /// every one but `Upgrades` (ADR-0188).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        classifications: Vec<String>,
        /// Updates never installed, as KB numbers or update IDs.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        hold: Vec<String>,
    },
    /// Restart in one minute.
    Reboot,
    /// Install the agent release staged in the agent's data directory and
    /// restart the agent into it (ADR-0053).
    SelfUpdate(crate::self_update::swap::Request),
    /// winget's apps (ADR-0139). Changes nothing.
    WingetScan,
    /// Update these winget apps, every pending one when empty. Built by
    /// [`authorized`] from a signed command, refused from the pipe.
    WingetUpgrade {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ids: Vec<String>,
        /// Apps never updated (ADR-0188).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        hold: Vec<String>,
    },
    /// Install these winget packages (ADR-0188). Built by [`authorized`]
    /// from a signed `software` command, refused from the pipe.
    WingetInstall { packages: Vec<WingetPackage> },
    /// Remove these winget apps (ADR-0188), as [`Self::WingetInstall`].
    WingetRemove { packages: Vec<WingetPackage> },
    /// Download, check and install these MSI packages (ADR-0188), as
    /// [`Self::WingetInstall`].
    MsiInstall { packages: Vec<MsiPackage> },
    /// Remove these MSI packages by ProductCode, as [`Self::WingetInstall`].
    MsiRemove { packages: Vec<MsiPackage> },
    /// A change of the Processes, Services or Registry tab (ADR-0241),
    /// as [`Self::WingetInstall`]: the signed command's kind, and its
    /// payload in base64.
    ToolChange { kind: String, payload: String },
    /// One step of a command the central server signed.
    Signed {
        /// The [`HelperRequest`] holding the command, in base64.
        command: String,
        step: Step,
        /// The agent's data directory, as the agent says it. Read and
        /// ignored: the service uses the one in its own `agent.toml`, so
        /// the agent's account cannot point LocalSystem elsewhere. Still
        /// sent for a self-update, for a service older than the agent
        /// that needs it, and still read, for an agent older than the
        /// service (`deny_unknown_fields`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data_dir: Option<std::path::PathBuf>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RequestError {
    #[error("`{0}` installs take no update names")]
    UnexpectedNames(&'static str),
    #[error("`named` installs need at least one update name")]
    NoNames,
    #[error("more than {MAX_NAMES} update names")]
    TooManyNames,
    #[error("`{0}` is not a KB number or update ID")]
    InvalidName(String),
    #[error("`{0}` is not a winget package ID")]
    InvalidWingetId(String),
    #[error("{0}")]
    Approval(String),
    #[error("{0}")]
    Software(String),
    #[error("{0}")]
    SelfUpdate(String),
}

impl Request {
    /// `step` of `command`, for the service to check and run.
    pub fn signed(command: &Command, step: Step, data_dir: Option<&std::path::Path>) -> Self {
        Self::Signed {
            command: base64::engine::general_purpose::STANDARD
                .encode(HelperRequest::of(command).encode_to_vec()),
            step,
            data_dir: data_dir.map(std::path::Path::to_owned),
        }
    }

    /// The install an `apply_updates` command asks for; check it with
    /// [`Self::validate`].
    pub fn install(request: &ApplyUpdates) -> Self {
        let kind = if request.security_only {
            Kind::Security
        } else if request.packages.is_empty() {
            Kind::All
        } else {
            Kind::Named
        };
        Self::Install {
            kind,
            updates: request.packages.clone(),
            classifications: request.classifications.clone(),
            hold: request.hold.clone(),
        }
    }

    /// What a `software` command asks of winget; check it with
    /// [`Self::validate`].
    pub fn software(change: &SoftwareChange) -> Self {
        let packages = change
            .packages
            .iter()
            .filter(|p| p.msi.is_none())
            .map(|p| WingetPackage {
                id: p.id.clone(),
                source: p.source.clone(),
            })
            .collect();
        if change.action == i32::from(Action::Remove) {
            Self::WingetRemove { packages }
        } else {
            Self::WingetInstall { packages }
        }
    }

    /// What a `software` command asks of Windows Installer, `None` when it
    /// has no MSI package; check it with [`Self::validate`].
    pub fn software_msi(change: &SoftwareChange) -> Option<Self> {
        let packages: Vec<MsiPackage> = change.packages.iter().filter_map(MsiPackage::of).collect();
        if packages.is_empty() {
            None
        } else if change.action == i32::from(Action::Remove) {
            Some(Self::MsiRemove { packages })
        } else {
            Some(Self::MsiInstall { packages })
        }
    }

    /// Whether it installs or removes software (ADR-0188), which needs the
    /// host's consent.
    pub fn changes_software(&self) -> bool {
        self.change().is_some()
    }

    /// The `SoftwareChange` a software request stands for, for its check.
    fn change(&self) -> Option<SoftwareChange> {
        let (action, packages) = match self {
            Self::WingetInstall { packages } => (Action::Install, packages),
            Self::WingetRemove { packages } => (Action::Remove, packages),
            Self::MsiInstall { packages } | Self::MsiRemove { packages } => {
                let action = if matches!(self, Self::MsiInstall { .. }) {
                    Action::Install
                } else {
                    Action::Remove
                };
                return Some(SoftwareChange {
                    action: action.into(),
                    manager: PackageManager::Winget.into(),
                    packages: packages.iter().map(MsiPackage::to_package).collect(),
                    allow_reboot: false,
                });
            }
            _ => return None,
        };
        Some(SoftwareChange {
            action: action.into(),
            manager: PackageManager::Winget.into(),
            packages: packages
                .iter()
                .map(|p| monitorflow_common::proto::v1::SoftwarePackage {
                    id: p.id.clone(),
                    source: p.source.clone(),
                    msi: None,
                })
                .collect(),
            allow_reboot: false,
        })
    }

    /// Names are KB numbers or update IDs, and only `named` and
    /// `security` take them.
    pub fn validate(&self) -> Result<(), RequestError> {
        if let Self::SelfUpdate(request) = self {
            return request.validate().map_err(RequestError::SelfUpdate);
        }
        if let Some(change) = self.change() {
            return software::check_change(&change, Some("windows"))
                .map_err(|e| RequestError::Software(e.to_string()));
        }
        if let Self::WingetUpgrade { ids, hold } = self {
            if ids.len() + hold.len() > MAX_NAMES {
                return Err(RequestError::TooManyNames);
            }
            return match ids
                .iter()
                .chain(hold)
                .find(|id| !third_party::valid_id(PackageManager::Winget, id))
            {
                Some(bad) => Err(RequestError::InvalidWingetId(
                    bad.escape_debug().to_string(),
                )),
                None => Ok(()),
            };
        }
        let Self::Install {
            kind,
            updates,
            classifications,
            hold,
        } = self
        else {
            return Ok(());
        };
        let apply = ApplyUpdates {
            packages: updates.clone(),
            security_only: *kind == Kind::Security,
            classifications: classifications.clone(),
            hold: hold.clone(),
            ..ApplyUpdates::default()
        };
        software::check_approvals(&apply).map_err(|e| RequestError::Approval(e.to_string()))?;
        match kind {
            Kind::All if !updates.is_empty() => {
                return Err(RequestError::UnexpectedNames(kind.as_str()))
            }
            Kind::Named if updates.is_empty() => return Err(RequestError::NoNames),
            _ => {}
        }
        if updates.len() > MAX_NAMES {
            return Err(RequestError::TooManyNames);
        }
        match updates.iter().find(|n| !valid_windows_update_name(n)) {
            Some(bad) => Err(RequestError::InvalidName(bad.escape_debug().to_string())),
            None => Ok(()),
        }
    }
}

/// The service's check of what its pipe received (ADR-0108): `scan` and
/// `status` change nothing and pass; anything else must be a step of a
/// command the central server signed for this machine, checked against
/// the service's own trust anchor at `place`, and each step runs once.
/// Returns the request to run, built from the signed payload and, for a
/// self-update, `data_dir`, the agent's data directory from the service's
/// own configuration; the one the request carries is ignored.
pub fn authorized(
    request: &Request,
    place: &Place,
    data_dir: &std::path::Path,
    now_unix_ms: i64,
) -> Result<Request, String> {
    let (command, step) = match request {
        Request::Scan | Request::Status | Request::WingetScan => return Ok(request.clone()),
        Request::Signed { command, step, .. } => (command, *step),
        Request::Install { .. }
        | Request::Reboot
        | Request::SelfUpdate(_)
        | Request::WingetUpgrade { .. }
        | Request::WingetInstall { .. }
        | Request::WingetRemove { .. }
        | Request::MsiInstall { .. }
        | Request::MsiRemove { .. }
        | Request::ToolChange { .. } => {
            return Err("this needs the command the central server signed for it".into())
        }
    };
    let signed = base64::engine::general_purpose::STANDARD
        .decode(command)
        .ok()
        .and_then(|bytes| HelperRequest::decode(bytes.as_slice()).ok())
        .ok_or("the signed command does not decode")?;
    let kind = match step {
        // A restart may follow an update or a software change.
        Step::Reboot if signed.command.as_ref().is_some_and(|c| c.kind == SOFTWARE) => SOFTWARE,
        Step::Install
        | Step::InstallApproved
        | Step::Reboot
        | Step::Winget
        | Step::WingetApproved => APPLY_UPDATES,
        Step::Software | Step::SoftwareMsi => SOFTWARE,
        Step::SelfUpdate => SELF_UPDATE,
        Step::ProcessChange => PROCESS_CHANGE,
        Step::ServiceChange => SERVICE_CHANGE,
        Step::RegistryChange => REGISTRY_CHANGE,
    };
    let command = helper_trust::authorize_step(place, &signed, kind, step.as_str(), now_unix_ms)
        .map_err(|e| e.to_string())?;
    let payload = command.payload.as_slice();
    let run = match step {
        Step::Software => {
            let change =
                SoftwareChange::decode(payload).map_err(|_| "invalid SoftwareChange payload")?;
            Request::software(&change)
        }
        Step::SoftwareMsi => {
            let change =
                SoftwareChange::decode(payload).map_err(|_| "invalid SoftwareChange payload")?;
            Request::software_msi(&change).ok_or("the command has no MSI package")?
        }
        Step::Reboot if kind == SOFTWARE => {
            let change =
                SoftwareChange::decode(payload).map_err(|_| "invalid SoftwareChange payload")?;
            if !change.allow_reboot {
                return Err("the command does not allow a restart".into());
            }
            Request::Reboot
        }
        Step::Winget | Step::WingetApproved => {
            let apply =
                ApplyUpdates::decode(payload).map_err(|_| "invalid ApplyUpdates payload")?;
            third_party::check(&apply, Some("windows")).map_err(|e| e.to_string())?;
            let selection = apply
                .third_party
                .iter()
                .find(|s| s.manager == i32::from(PackageManager::Winget))
                .ok_or("the command selects no winget apps")?;
            Request::WingetUpgrade {
                ids: selection.packages.clone(),
                hold: selection.hold.clone(),
            }
        }
        Step::Install | Step::InstallApproved | Step::Reboot => {
            let apply =
                ApplyUpdates::decode(payload).map_err(|_| "invalid ApplyUpdates payload")?;
            match step {
                Step::Reboot if !apply.allow_reboot => {
                    return Err("the command does not allow a restart".into())
                }
                Step::Reboot => Request::Reboot,
                // A command that skips the OS must not read as "all".
                _ if apply.skip_os => return Err("the command skips Windows updates".into()),
                _ => Request::install(&apply),
            }
        }
        // The tab's own checks run with the change (ADR-0241).
        Step::ProcessChange | Step::ServiceChange | Step::RegistryChange => Request::ToolChange {
            kind: command.kind.clone(),
            payload: base64::engine::general_purpose::STANDARD.encode(payload),
        },
        Step::SelfUpdate => {
            let spec = SelfUpdate::decode(payload).map_err(|_| "invalid SelfUpdate payload")?;
            let health = crate::self_update::health_timeout(spec.health_timeout_seconds)?;
            Request::SelfUpdate(crate::self_update::swap::Request {
                command_id: command.command_id,
                version: spec.version,
                data_dir: data_dir.to_owned(),
                allow_downgrade: spec.allow_downgrade,
                health_timeout_ms: health.as_millis() as u64,
            })
        }
    };
    run.validate().map_err(|e| e.to_string())?;
    Ok(run)
}

/// An update as the service reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    /// `KB` and its first KB number, else its update ID.
    pub name: String,
    pub title: String,
    pub classification: String,
    pub severity: String,
    pub size_bytes: u64,
    pub revision: i64,
    pub installed: bool,
    /// Pending: installing it may need a restart. Installed: it waits for
    /// one.
    pub reboot_required: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scan {
    pub updates: Vec<Update>,
    pub reboot_required: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Status {
    pub reboot_required: bool,
}

/// What became of one update, from `OperationResultCode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    NotStarted,
    InProgress,
    Succeeded,
    SucceededWithErrors,
    Failed,
    Aborted,
}

impl Outcome {
    pub fn from_code(code: i32) -> Self {
        match code {
            1 => Self::InProgress,
            2 => Self::Succeeded,
            3 => Self::SucceededWithErrors,
            4 => Self::Failed,
            5 => Self::Aborted,
            _ => Self::NotStarted,
        }
    }

    pub fn succeeded(self) -> bool {
        matches!(self, Self::Succeeded | Self::SucceededWithErrors)
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::NotStarted => "not started",
            Self::InProgress => "in progress",
            Self::Succeeded => "succeeded",
            Self::SucceededWithErrors => "succeeded with errors",
            Self::Failed => "failed",
            Self::Aborted => "aborted",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallResult {
    pub name: String,
    pub title: String,
    pub result: Outcome,
    pub hresult: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Installed {
    pub results: Vec<InstallResult>,
    /// Names of the request that matched no pending update.
    pub not_pending: Vec<String>,
    pub reboot_required: bool,
    /// Updates or apps the request selected and held (ADR-0188).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<String>,
    /// Software already as asked: installed already for an install, not
    /// installed for a removal (ADR-0188).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unchanged: Vec<String>,
}

/// A reply on the pipe: `{"updates": {…}}`, `{"error": "…"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    Updates(Scan),
    Status(Status),
    Installed(Installed),
    Rebooting(()),
    /// What the self-update did, for the command's output.
    SelfUpdate(SelfUpdated),
    /// winget's apps (ADR-0139).
    Apps(crate::packages::winget::Apps),
    /// The answer to a change of a tool (ADR-0241): an encoded
    /// `ToolAnswer`, in base64.
    Tool(String),
    Error(String),
}

/// The reply to [`Request::SelfUpdate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelfUpdated {
    /// The agent is about to be restarted into the new version.
    pub restarting: bool,
    pub message: String,
}

#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("a message is larger than {0} bytes")]
    TooLarge(usize),
    #[error("a message is not valid: {0}")]
    Json(String),
}

/// Writes `value` as one message: a 4-byte big-endian length, then JSON.
pub async fn write_frame<W, T>(writer: &mut W, value: &T) -> Result<(), FrameError>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let body = serde_json::to_vec(value).map_err(|e| FrameError::Json(e.to_string()))?;
    let len = u32::try_from(body.len()).map_err(|_| FrameError::TooLarge(u32::MAX as usize))?;
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(&body).await?;
    writer.flush().await?;
    Ok(())
}

/// Reads one message of at most `max` bytes.
pub async fn read_frame<R, T>(reader: &mut R, max: usize) -> Result<T, FrameError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len = [0; 4];
    reader.read_exact(&mut len).await?;
    let len = u32::from_be_bytes(len) as usize;
    if len > max {
        return Err(FrameError::TooLarge(max));
    }
    let mut body = vec![0; len];
    reader.read_exact(&mut body).await?;
    serde_json::from_slice(&body).map_err(|e| FrameError::Json(e.to_string()))
}

/// An update as the service reads it from Windows Update, before it is
/// named or selected.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub title: String,
    /// KB article numbers, digits only.
    pub kb_ids: Vec<String>,
    pub update_id: String,
    pub revision: i64,
    /// The classification's GUID, any case; empty when none.
    pub classification_id: String,
    /// The classification's name, localized.
    pub classification_name: String,
    pub severity: String,
    pub size_bytes: u64,
    pub installed: bool,
    pub reboot_required: bool,
}

impl Found {
    pub fn name(&self) -> String {
        match self.kb_ids.first() {
            Some(kb) => format!("KB{kb}"),
            None => self.update_id.to_ascii_lowercase(),
        }
    }

    fn classification_is(&self, id: &str) -> bool {
        self.classification_id.eq_ignore_ascii_case(id)
    }

    /// The English name for a well-known classification, else Windows'.
    pub fn classification(&self) -> String {
        CLASSIFICATIONS
            .iter()
            .find(|(id, _)| self.classification_is(id))
            .map_or_else(|| self.classification_name.clone(), |(_, n)| n.to_string())
    }

    /// Whether `name`, a KB number or update ID, names this update.
    pub fn matches(&self, name: &str) -> bool {
        let kb = name
            .get(..2)
            .filter(|p| p.eq_ignore_ascii_case("kb"))
            .map(|_| &name[2..]);
        match kb {
            Some(number) => self.kb_ids.iter().any(|id| id == number),
            None => self.update_id.eq_ignore_ascii_case(name),
        }
    }

    pub fn to_update(&self) -> Update {
        Update {
            name: self.name(),
            title: self.title.clone(),
            classification: self.classification(),
            severity: self.severity.clone(),
            size_bytes: self.size_bytes,
            revision: self.revision,
            installed: self.installed,
            reboot_required: self.reboot_required,
        }
    }
}

/// What an install takes from the pending updates.
#[derive(Debug, Clone, Copy)]
pub struct Selection<'a> {
    pub kind: Kind,
    pub names: &'a [String],
    /// Approved classifications, by English name; empty for every one but
    /// `Upgrades` (ADR-0188).
    pub classifications: &'a [String],
    /// Updates never installed.
    pub hold: &'a [String],
}

impl<'a> Selection<'a> {
    /// The selection of an `Install` request; `None` for another request.
    pub fn of(request: &'a Request) -> Option<Self> {
        match request {
            Request::Install {
                kind,
                updates,
                classifications,
                hold,
            } => Some(Self {
                kind: *kind,
                names: updates,
                classifications,
                hold,
            }),
            _ => None,
        }
    }

    fn approves(&self, found: &Found) -> bool {
        if self.classifications.is_empty() {
            return !found.classification_is(UPGRADES);
        }
        let name = found.classification();
        self.classifications.contains(&name)
    }
}

/// Which of `found` an install takes, by index; the names that match no
/// pending update; and the pending updates it would take but holds.
pub fn select(selection: Selection<'_>, found: &[Found]) -> (Vec<usize>, Vec<String>, Vec<String>) {
    let names = selection.names;
    let named = |f: &Found| names.iter().any(|n| f.matches(n));
    let mut held = Vec::new();
    let picked = found
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.installed)
        .filter(|(_, f)| match selection.kind {
            Kind::All => selection.approves(f),
            Kind::Security => {
                f.classification_is(SECURITY_UPDATES)
                    && (names.is_empty() || named(f))
                    && (selection.classifications.is_empty() || selection.approves(f))
            }
            Kind::Named => named(f),
        })
        .filter(|(_, f)| {
            let hold = selection.hold.iter().any(|h| f.matches(h));
            if hold && !held.contains(&f.name()) {
                held.push(f.name());
            }
            !hold
        })
        .map(|(i, _)| i)
        .collect();
    let not_pending = names
        .iter()
        .filter(|n| !found.iter().any(|f| !f.installed && f.matches(n)))
        .cloned()
        .collect();
    (picked, not_pending, held)
}

/// Whether the host's administrator allowed `request`: software
/// installs and removals need `commands.software` in `agent.toml`, which
/// the update service reads itself (ADR-0188); everything else passes.
pub fn consented(request: &Request, software_allowed: bool) -> Result<(), String> {
    if request.changes_software() && !software_allowed {
        Err(SOFTWARE_NOT_ALLOWED.into())
    } else {
        Ok(())
    }
}

/// Why a software install or removal is refused on a host that did not
/// allow it.
pub const SOFTWARE_NOT_ALLOWED: &str = "software installs are not allowed on this server; an \
     administrator allows them with `monitorflow-agent.exe software on`";

/// The report's packages for `updates`, one per name: updates sharing a KB
/// number are one entry, pending when any of them is, with their sizes
/// added up (ADR-0049).
pub fn to_packages(updates: &[Update]) -> Vec<Package> {
    let mut names: Vec<&str> = Vec::new();
    for update in updates {
        if !names.contains(&update.name.as_str()) {
            names.push(&update.name);
        }
    }
    names
        .into_iter()
        .map(|name| {
            let same: Vec<&Update> = updates.iter().filter(|u| u.name == name).collect();
            let pending = same.iter().any(|u| !u.installed);
            let kept: Vec<&Update> = same
                .into_iter()
                .filter(|u| u.installed != pending)
                .collect();
            let first = kept[0];
            let revision = first.revision.to_string();
            let (version, upgradable_version) = if pending {
                (String::new(), revision)
            } else {
                (revision, String::new())
            };
            Package {
                name: name.to_owned(),
                version,
                arch: String::new(),
                upgradable_version,
                title: first.title.clone(),
                classification: first.classification.clone(),
                severity: first.severity.clone(),
                size_bytes: kept.iter().map(|u| u.size_bytes).sum(),
                reboot_required: kept.iter().any(|u| u.reboot_required),
            }
        })
        .collect()
}

/// The command's output for an install: one line per update, then the
/// names not pending, and the error when any update did not succeed.
pub fn describe(installed: &Installed) -> (String, Option<String>) {
    let mut out = result_lines(installed);
    for name in &installed.not_pending {
        out.push_str(&format!("{name} is not pending\n"));
    }
    for name in &installed.held {
        out.push_str(&format!("{name} is held\n"));
    }
    if installed.results.is_empty() {
        out.push_str("nothing to install\n");
    }
    if installed.reboot_required {
        out.push_str("a restart is required\n");
    }
    (out, failures(installed, "updates did not install"))
}

/// One line per result, with its HRESULT when it did not succeed.
fn result_lines(installed: &Installed) -> String {
    let mut out = String::new();
    for r in &installed.results {
        if r.result.succeeded() {
            out.push_str(&format!("{} {}: {}\n", r.name, r.result.as_str(), r.title));
        } else {
            out.push_str(&format!(
                "{} {} ({:#010x}): {}\n",
                r.name,
                r.result.as_str(),
                r.hresult,
                r.title
            ));
        }
    }
    out
}

/// The error of results that did not all succeed: "2 of 3 `what`: …".
fn failures(installed: &Installed, what: &str) -> Option<String> {
    let failed: Vec<String> = installed
        .results
        .iter()
        .filter(|r| !r.result.succeeded())
        .map(|r| format!("{} ({:#010x})", r.name, r.hresult))
        .collect();
    (!failed.is_empty()).then(|| {
        format!(
            "{} of {} {what}: {}",
            failed.len(),
            installed.results.len(),
            failed.join(", ")
        )
    })
}

/// The command's output for a software install (`install`) or removal:
/// one line per package, then those already as asked, and the error when
/// any package did not succeed (ADR-0188).
pub fn describe_change(installed: &Installed, install: bool) -> (String, Option<String>) {
    let mut out = result_lines(installed);
    let state = if install {
        "is installed already"
    } else {
        "is not installed"
    };
    for name in installed.unchanged.iter().chain(&installed.not_pending) {
        out.push_str(&format!("{name} {state}\n"));
    }
    if installed.reboot_required {
        out.push_str("a restart is required\n");
    }
    let verb = if install { "install" } else { "remove" };
    (
        out,
        failures(installed, &format!("packages did not {verb}")),
    )
}

/// The SID of a service's virtual account, `NT SERVICE\<name>`:
/// `S-1-5-80-` and the SHA-1 of the upper-case name in UTF-16LE, as five
/// little-endian numbers.
pub fn service_sid(name: &str) -> String {
    let utf16: Vec<u8> = name
        .to_uppercase()
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let digest = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, &utf16);
    let parts: Vec<String> = digest
        .as_ref()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c).to_string())
        .collect();
    format!("S-1-5-80-{}", parts.join("-"))
}

/// Owners the agent accepts for the pipe it opened: LocalSystem, which
/// the update service runs as, and Administrators, the default owner of
/// what an elevated administrator creates. An object's owner must be a SID
/// of its creator's token marked as a possible owner, so a user who is
/// neither cannot create a pipe that passes (ADR-0049).
pub const TRUSTED_PIPE_OWNERS: [&str; 2] = ["S-1-5-18", "S-1-5-32-544"];

/// Refuses a pipe `name` whose owner is not among `trusted`: another
/// process took the name while the update service was stopped.
/// `server_pid` is the process holding it, when Windows says.
pub fn check_pipe_owner(
    name: &str,
    owner: &str,
    server_pid: Option<u32>,
    trusted: &[&str],
) -> Result<(), String> {
    if trusted.contains(&owner) {
        return Ok(());
    }
    let process = server_pid.map_or_else(|| "a process".to_owned(), |pid| format!("process {pid}"));
    Err(format!(
        "refusing {name}: it is held by {process} owned by {owner}, not by the {SERVICE_NAME} \
         service; nothing was sent. Stop that process and restart {SERVICE_NAME}"
    ))
}

/// Why the update service cannot create the first instance of its pipe.
pub fn pipe_taken(name: &str, error: &std::io::Error) -> String {
    format!(
        "cannot create {name} ({error}): another process holds the name, so the agent \
         would talk to it instead of this service. Windows Update and agent updates are \
         stopped on this host until that process is stopped and {SERVICE_NAME} is restarted"
    )
}

/// The pipe's protected DACL: full access for SYSTEM, read and write for
/// `client`, nothing for anyone else.
pub fn pipe_sddl(client: &str) -> String {
    format!("D:P(A;;GA;;;SY)(A;;GRGW;;;{client})")
}

#[cfg(test)]
mod tests;
