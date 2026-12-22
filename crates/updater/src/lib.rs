//! The MonitorFlow updater (ADR-0056): the only container of the compose
//! deployment with the Docker socket. It installs a server release when
//! the server asks for one through the update volume, after verifying it
//! with the release keys built in, and reports through `status.json`.
//!
//! The update volume's root belongs to root; the server writes only in
//! its `inbox/` subdirectory, so nothing it plants can redirect what the
//! updater writes.

pub mod backup;
pub mod compose_file;
pub mod database;
pub mod env_file;
pub mod host;
pub mod project;
pub mod restore;
pub mod retired_ca;
pub mod source;
pub mod update;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use monitorflow_common::server_update::backup::{BackupKind, BackupRequest, BACKUP_REQUEST_FILE};
use monitorflow_common::server_update::retention::{RetentionRequest, RETENTION_REQUEST_FILE};
use monitorflow_common::server_update::{
    read_small, Request, HEARTBEAT, MAX_STATE_FILE, REQUEST_FILE,
};
use monitorflow_common::time::Timestamp;

use crate::update::Updater;

/// Subdirectory of the update volume the server writes requests in.
pub const INBOX: &str = "inbox";
/// The server's user in its image (`deploy/docker/server.Dockerfile`),
/// and its group since backups.
pub const SERVER_UID: u32 = 10001;
pub const SERVER_GID: u32 = 10001;
/// How often the inbox is read.
const POLL: Duration = Duration::from_secs(2);
/// How often the running version is asked again between updates.
const RUNNING_REFRESH: Duration = Duration::from_secs(300);

/// Settings, from the environment of the updater's container.
#[derive(Debug, Clone)]
pub struct Settings {
    pub update_dir: PathBuf,
    pub state_dir: PathBuf,
    pub backup_dir: PathBuf,
    /// `backup_dir` is a directory of the host (`BACKUP_DIR`), not a
    /// volume: see [`backup_dir_access`].
    pub backup_host_dir: bool,
    /// The server's data volume, saved in backups.
    pub serverdata_dir: PathBuf,
    /// Where compose mounts the project directory.
    pub deploy_dir: PathBuf,
    pub release_url: Option<String>,
    pub agent_download_url: String,
    /// How long the new containers may take to become healthy.
    pub timeout: Duration,
}

impl Settings {
    pub fn from_env() -> Result<Self, String> {
        let var = |key: &str| std::env::var(key).ok().filter(|v| !v.is_empty());
        let path = |key: &str, default: &str| PathBuf::from(var(key).unwrap_or(default.into()));
        let timeout = match var("MONITORFLOW_UPDATE_TIMEOUT") {
            None => 600,
            Some(text) => text
                .parse::<u64>()
                .ok()
                .filter(|s| (30..=3600).contains(s))
                .ok_or("MONITORFLOW_UPDATE_TIMEOUT must be 30 to 3600 seconds")?,
        };
        let check_url = |key: &str, url: &str| {
            if monitorflow_common::config::valid_mirror_url(url) {
                Ok(())
            } else {
                Err(format!(
                    "{key} must be an http or https URL without user, query or fragment"
                ))
            }
        };
        let release_url = var("MONITORFLOW_RELEASE_URL");
        if let Some(url) = &release_url {
            check_url("MONITORFLOW_RELEASE_URL", url)?;
        }
        let agent_download_url = var("MONITORFLOW_AGENT_DOWNLOAD_URL")
            .unwrap_or(monitorflow_common::config::DEFAULT_AGENT_DOWNLOAD_URL.into());
        check_url("MONITORFLOW_AGENT_DOWNLOAD_URL", &agent_download_url)?;
        Ok(Self {
            update_dir: path("MONITORFLOW_UPDATE_DIR", host::SERVER_UPDATE_DIR),
            state_dir: path(
                "MONITORFLOW_UPDATER_STATE_DIR",
                "/var/lib/monitorflow/updater",
            ),
            backup_dir: path("MONITORFLOW_BACKUP_DIR", "/backups"),
            backup_host_dir: var("MONITORFLOW_BACKUP_HOST_DIR").is_some(),
            serverdata_dir: path("MONITORFLOW_SERVERDATA_DIR", "/serverdata"),
            deploy_dir: path("MONITORFLOW_DEPLOY_DIR", "/deploy"),
            release_url,
            agent_download_url,
            timeout: Duration::from_secs(timeout),
        })
    }

    pub fn source(&self) -> &str {
        monitorflow_common::server_update::source(
            self.release_url.as_deref(),
            &self.agent_download_url,
        )
    }

    /// Creates the volumes' directories: the update volume and the private
    /// one for root, the inbox for the server's user, and the backups as
    /// [`backup_dir_access`] says.
    pub fn prepare_dirs(&self) -> std::io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let (backup_group, backup_mode) = backup_dir_access(self.backup_host_dir);
        for (dir, group, mode) in [
            (&self.update_dir, 0, 0o755),
            (&self.state_dir, 0, 0o700),
            (&self.backup_dir, backup_group, backup_mode),
        ] {
            std::fs::create_dir_all(dir)?;
            std::os::unix::fs::chown(dir, Some(0), Some(group))?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode))?;
        }
        if self.backup_host_dir {
            // Backups written while the directory was shared.
            for name in shared_backups(&self.backup_dir)? {
                std::os::unix::fs::lchown(self.backup_dir.join(name), Some(0), Some(0))?;
            }
        }
        let inbox = self.update_dir.join(INBOX);
        if std::fs::symlink_metadata(&inbox).is_ok_and(|m| !m.is_dir()) {
            std::fs::remove_file(&inbox)?;
        }
        std::fs::create_dir_all(&inbox)?;
        std::os::unix::fs::lchown(&inbox, Some(SERVER_UID), Some(SERVER_UID))?;
        std::fs::set_permissions(&inbox, std::fs::Permissions::from_mode(0o700))
    }
}

/// Group and mode of the backups directory. In a volume, which only root
/// on the host can reach under Docker's directory, the server's group
/// reads backups, and new files inherit it, for downloads (ADR-0058). In
/// a host directory the same numbers apply on the host, where gid 10001
/// may be a real group, so it belongs to root alone and the server cannot
/// offer downloads (ADR-0129).
pub fn backup_dir_access(host_dir: bool) -> (u32, u32) {
    if host_dir {
        (0, 0o700)
    } else {
        (SERVER_GID, 0o2750)
    }
}

/// Regular files directly in `dir` that are not root's group, by name.
fn shared_backups(dir: &Path) -> std::io::Result<Vec<std::ffi::OsString>> {
    use std::os::unix::fs::MetadataExt;
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let meta = std::fs::symlink_metadata(entry.path())?;
        if meta.is_file() && meta.gid() != 0 {
            names.push(entry.file_name());
        }
    }
    Ok(names)
}

/// An exclusive lock on the state volume: one update at a time, between
/// the service and a `docker compose run updater update`.
pub struct Lock(#[allow(dead_code)] std::fs::File);

impl Lock {
    pub fn acquire(state_dir: &Path) -> std::io::Result<Self> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(state_dir.join("lock"))?;
        rustix::fs::flock(&file, rustix::fs::FlockOperation::LockExclusive)?;
        Ok(Self(file))
    }

    /// [`Self::acquire`] on the blocking pool: waiting for a long update
    /// or backup of another process must not stop the async runtime.
    pub async fn acquire_async(state_dir: &Path) -> std::io::Result<Self> {
        let state_dir = state_dir.to_owned();
        tokio::task::spawn_blocking(move || Self::acquire(&state_dir))
            .await
            .map_err(std::io::Error::other)?
    }
}

/// Takes the file `name` out of the inbox, if it is there, and parses it.
/// It is consumed once, whatever it holds; `what` names it in the error.
fn take<T>(
    update_dir: &Path,
    name: &str,
    what: &str,
    parse: impl FnOnce(&[u8]) -> Result<T, String>,
) -> Option<Result<T, String>> {
    let path = update_dir.join(INBOX).join(name);
    let bytes = match read_small(&path, MAX_STATE_FILE) {
        Ok(None) => return None,
        Ok(Some(bytes)) => Ok(bytes),
        Err(e) => Err(format!("cannot read the {what}: {e}")),
    };
    let _ = std::fs::remove_file(&path);
    Some(bytes.and_then(|bytes| parse(&bytes)))
}

/// Takes the request out of the inbox, if there is one. `Err` carries why
/// a request was refused before any update began.
pub fn take_request(
    update_dir: &Path,
) -> Option<Result<(Request, monitorflow_common::release::Version), String>> {
    take(update_dir, REQUEST_FILE, "request", Request::parse)
}

/// Takes "Back up now" out of the inbox, if it is there.
pub fn take_backup_request(update_dir: &Path) -> Option<Result<BackupRequest, String>> {
    take(
        update_dir,
        BACKUP_REQUEST_FILE,
        "backup request",
        BackupRequest::parse,
    )
}

/// Takes a change of retention out of the inbox, if it is there.
pub fn take_retention_request(update_dir: &Path) -> Option<Result<RetentionRequest, String>> {
    take(
        update_dir,
        RETENTION_REQUEST_FILE,
        "retention request",
        RetentionRequest::parse,
    )
}

/// Serves requests and takes the daily backup until `stop` resolves. At
/// start it finishes what a restart interrupted and puts the compose
/// files of this release in place; `compose_files` are those the project
/// runs, as this container sees them.
pub async fn serve(
    updater: &mut Updater<'_>,
    settings: &Settings,
    compose_files: &[PathBuf],
    stop: impl std::future::Future<Output = ()>,
) {
    tokio::pin!(stop);
    {
        let _lock = Lock::acquire_async(&settings.state_dir).await;
        if let Some(state) = updater.recover().await {
            tracing::info!(?state, "interrupted update finished");
        }
        updater.recover_backup();
        let _ = updater
            .refresh_compose(
                Path::new(compose_file::BUNDLE_DIR),
                &settings.deploy_dir,
                compose_files,
                false,
            )
            .await;
    }
    let started = Timestamp::now();
    updater.read_retention();
    let running = updater.running().await;
    updater.reporter.set_running(running);
    let (mut last_beat, mut last_running) = (Instant::now(), Instant::now());
    loop {
        match take_request(&settings.update_dir) {
            None => {}
            Some(Err(error)) => tracing::warn!(%error, "request refused"),
            Some(Ok((request, version))) => {
                match Lock::acquire_async(&settings.state_dir).await {
                    Ok(_lock) => {
                        updater.update(&request, &version).await;
                    }
                    Err(e) => tracing::error!(error = %e, "cannot lock the state volume"),
                }
                last_running = Instant::now() - RUNNING_REFRESH;
            }
        }
        let asked = match take_backup_request(&settings.update_dir) {
            None => None,
            Some(Err(error)) => {
                tracing::warn!(%error, "backup request refused");
                None
            }
            Some(Ok(request)) => Some((BackupKind::Manual, request.id, request.requested_by)),
        };
        match take_retention_request(&settings.update_dir) {
            None => {}
            Some(Err(error)) => tracing::warn!(%error, "retention request refused"),
            Some(Ok(request)) => match Lock::acquire_async(&settings.state_dir).await {
                Ok(_lock) => updater.set_retention(&request).await,
                Err(e) => tracing::error!(error = %e, "cannot lock the state volume"),
            },
        }
        let next = updater.next_backup(started);
        updater.reporter.status.backups.next_at = Some(next);
        let job = asked.or_else(|| {
            (Timestamp::now() >= next).then(|| {
                let id = format!("daily-{}", Timestamp::now().strftime("%Y%m%d%H%M%S"));
                (BackupKind::Daily, id, String::new())
            })
        });
        if let Some((kind, id, by)) = job {
            match Lock::acquire_async(&settings.state_dir).await {
                Ok(_lock) => {
                    let _ = updater.backup(kind, id, &by).await;
                    updater.reporter.status.backups.next_at = Some(updater.next_backup(started));
                    updater.reporter.write();
                }
                Err(e) => tracing::error!(error = %e, "cannot lock the state volume"),
            }
        }
        if last_running.elapsed() >= RUNNING_REFRESH {
            if let Ok(_lock) = Lock::acquire_async(&settings.state_dir).await {
                updater.remove_previous_database().await;
            }
            updater.read_retention();
            let running = updater.running().await;
            updater.reporter.set_running(running);
            (last_beat, last_running) = (Instant::now(), Instant::now());
        } else if last_beat.elapsed() >= HEARTBEAT {
            updater.reporter.write();
            last_beat = Instant::now();
        }
        tokio::select! {
            () = &mut stop => return,
            () = tokio::time::sleep(POLL) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn waiting_for_the_lock_does_not_stop_the_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let first = Lock::acquire_async(dir.path()).await.unwrap();
        let path = dir.path().to_owned();
        let second = tokio::spawn(async move { Lock::acquire_async(&path).await.map(drop) });
        // The only thread of the runtime still runs timers meanwhile.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!second.is_finished(), "the lock is still held");
        drop(first);
        second.await.unwrap().unwrap();
    }

    #[test]
    fn a_volume_is_shared_with_the_servers_group() {
        assert_eq!(backup_dir_access(false), (SERVER_GID, 0o2750));
    }

    /// Gid 10001 can be a real group of the host, LDAP's for instance.
    #[test]
    fn a_host_directory_is_roots_alone() {
        let (group, mode) = backup_dir_access(true);
        assert_eq!(group, 0);
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }

    #[test]
    fn shared_backups_are_the_files_not_in_roots_group() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::TempDir::new().unwrap();
        let file = dir.path().join("monitorflow-backup.tar.gz");
        std::fs::write(&file, b"x").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::os::unix::fs::symlink(&file, dir.path().join("link")).unwrap();
        let gid = std::fs::metadata(&file).unwrap().gid();
        let found = shared_backups(dir.path()).unwrap();
        if gid == 0 {
            assert!(found.is_empty());
        } else {
            assert_eq!(found, ["monitorflow-backup.tar.gz"]);
        }
    }

    /// The server owns the inbox: a FIFO it plants there is refused like
    /// any bad request, at once, and the loop goes on to the backups.
    #[test]
    fn a_fifo_in_the_inbox_does_not_stop_the_loop() {
        use rustix::fs::{mknodat, FileType, Mode, CWD};
        let dir = tempfile::TempDir::new().unwrap();
        let inbox = dir.path().join(INBOX);
        std::fs::create_dir(&inbox).unwrap();
        for name in [REQUEST_FILE, BACKUP_REQUEST_FILE, RETENTION_REQUEST_FILE] {
            mknodat(
                CWD,
                inbox.join(name),
                FileType::Fifo,
                Mode::from_raw_mode(0o600),
                0,
            )
            .unwrap();
        }
        let (done, result) = std::sync::mpsc::channel();
        let update_dir = dir.path().to_owned();
        std::thread::spawn(move || {
            let refused = (
                take_request(&update_dir).map(|r| r.map(drop)),
                take_backup_request(&update_dir).map(|r| r.map(drop)),
                take_retention_request(&update_dir).map(|r| r.map(drop)),
            );
            done.send(refused)
        });
        let (update, backup, retention) = result
            .recv_timeout(Duration::from_secs(10))
            .expect("a read waits on a FIFO");
        for refused in [update, backup, retention] {
            assert!(refused.unwrap().unwrap_err().contains("is not a file"));
        }
        // Consumed like a request, so the next one is read.
        assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 0);
        assert!(take_request(dir.path()).is_none());
    }
}
