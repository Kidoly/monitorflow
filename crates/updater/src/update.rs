//! One update, from a request to its result (ADR-0056), and the recovery
//! of an update the updater's own restart interrupted.

use std::path::{Path, PathBuf};

use monitorflow_common::release::{self, Version};
use monitorflow_common::server_update::{
    read_small, write_atomic, Candidate, Request, Running, Status, Step, UpdateRun, UpdateState,
    MAX_STATE_FILE, STATUS_FILE,
};
use monitorflow_common::time::Timestamp;
use serde::{Deserialize, Serialize};

use monitorflow_common::server_update::backup::BackupKind;
use monitorflow_common::server_update::retention::{Retention, RetentionRequest};

use crate::compose_file::{self, Plan};
use crate::database::{self, Record};
use crate::env_file::{self, EnvFile, Pins};
use crate::host::Host;
use crate::host::HostError;
use crate::source::Source;

/// The updater's private record of an update that changed `.env`, in its
/// own volume: what to roll back to after a restart.
const PENDING_FILE: &str = "pending.json";
/// Release files staged for the agent cache, under the update volume.
const RELEASE_DIR: &str = "release";
/// The ID of the last update after which the compose file was looked at,
/// in the updater's volume (ADR-0087).
const COMPOSE_CHECKED_FILE: &str = "compose-checked";
/// Who asks for the updates run with `monitorflow-updater update`: the
/// installer, which puts the compose files in place itself, and the
/// offline path.
pub const COMMAND_LINE: &str = "command line";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Pending {
    to: String,
    previous: Pins,
    migration_before: i64,
    phase: Phase,
}

impl Pending {
    /// What [`Updater::update`] writes: a version and image references.
    fn check(&self) -> Result<(), String> {
        self.to
            .parse::<Version>()
            .map_err(|e| format!("version `{}`: {e}", self.to.escape_debug()))?;
        self.previous.check()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    /// `.env` names the new images; the new server is not confirmed yet.
    Switching,
    /// The new server runs and reports the target version.
    Confirmed,
}

/// Keeps `status.json` in the update volume up to date.
pub struct Reporter {
    dir: PathBuf,
    pub status: Status,
}

impl Reporter {
    /// Starts from the status already there, so the last update stays
    /// visible across restarts.
    pub fn open(dir: &Path) -> Self {
        let previous = read_small(&dir.join(STATUS_FILE), MAX_STATE_FILE)
            .ok()
            .flatten()
            .and_then(|bytes| serde_json::from_slice::<Status>(&bytes).ok());
        let (update, backups, database) = previous
            .map(|s| (s.update, s.backups, s.database))
            .unwrap_or_default();
        Self {
            dir: dir.to_owned(),
            status: Status {
                updater_version: monitorflow_common::VERSION.to_owned(),
                heartbeat_at: Timestamp::now(),
                running: None,
                update,
                backups,
                retention: None,
                database,
            },
        }
    }

    pub fn write(&mut self) {
        self.status.heartbeat_at = Timestamp::now();
        let bytes = serde_json::to_vec_pretty(&self.status).expect("status serializes");
        if let Err(e) = write_atomic(&self.dir, STATUS_FILE, &bytes, 0o644) {
            tracing::error!(error = %e, "cannot write the status file");
        }
    }

    pub fn set_running(&mut self, running: Option<Running>) {
        self.status.running = running;
        self.write();
    }

    fn run(&mut self) -> &mut UpdateRun {
        self.status.update.as_mut().expect("an update is running")
    }

    fn begin(&mut self, request: &Request) {
        tracing::info!(id = %request.id, to = %request.version, by = %request.requested_by, "update requested");
        self.status.update = Some(UpdateRun {
            id: request.id.clone(),
            from: None,
            to: request.version.clone(),
            requested_by: request.requested_by.clone(),
            state: UpdateState::Verifying,
            steps: Vec::new(),
            error: None,
            backup: None,
            migrated: false,
            started_at: Timestamp::now(),
            finished_at: None,
        });
        self.write();
    }

    fn state(&mut self, state: UpdateState) {
        self.run().state = state;
        self.write();
    }

    pub(crate) fn step(&mut self, message: impl Into<String>) {
        let message = message.into();
        tracing::info!("{message}");
        self.run().steps.push(Step {
            at: Timestamp::now(),
            message,
        });
        self.write();
    }

    /// A step of the last update, which an administrator sees with it;
    /// only logged when no update ran yet.
    pub(crate) fn note(&mut self, message: impl Into<String>) {
        if self.status.update.is_some() {
            self.step(message);
        } else {
            tracing::info!("{}", message.into());
        }
    }

    fn finish(&mut self, state: UpdateState, error: Option<String>) -> UpdateState {
        if let Some(error) = &error {
            tracing::warn!(%error, ?state, "update ended");
        }
        let run = self.run();
        run.state = state;
        run.error = error;
        run.finished_at = Some(Timestamp::now());
        self.write();
        state
    }
}

/// Everything an update works with.
pub struct Updater<'a> {
    pub host: &'a dyn Host,
    pub source: &'a dyn Source,
    pub env: EnvFile,
    /// The update volume, as this container sees it.
    pub update_dir: PathBuf,
    /// The same volume in the server container.
    pub server_update_dir: PathBuf,
    /// The updater's own volume.
    pub state_dir: PathBuf,
    /// Where backups go.
    pub backup_dir: PathBuf,
    /// The server's data volume, which backups include.
    pub serverdata_dir: PathBuf,
    pub reporter: Reporter,
}

impl Updater<'_> {
    /// After an update to this release requested from the web interface,
    /// puts the release's compose files in `deploy` when they differ, moves
    /// the database to the PostgreSQL they run when that changes
    /// (ADR-0196), applies them and checks that the server reaches its
    /// stores; puts the previous files back and applies them again when
    /// that fails (ADR-0087). Once per update: runs at start, before any
    /// request, so in the updater that update put in place. A change a
    /// restart interrupted is finished the same way, and a database move it
    /// interrupted is undone. `forced`: whatever the last update, for
    /// `monitorflow-updater install-compose`. `compose_files` are those the
    /// project runs, in this container. `Err` says why the release's files
    /// are not the ones running.
    pub async fn refresh_compose(
        &mut self,
        bundle: &Path,
        deploy: &Path,
        compose_files: &[PathBuf],
        forced: bool,
    ) -> Result<(), String> {
        if let Some(record) = database::read_record(&self.state_dir) {
            return self.recover_move(record, deploy).await;
        }
        if !compose_file::pending(&self.state_dir) {
            if !forced {
                let Some(id) = self.compose_due() else {
                    return Ok(());
                };
                if let Err(e) = std::fs::write(self.state_dir.join(COMPOSE_CHECKED_FILE), &id) {
                    tracing::warn!(error = %e, "compose file left as is: cannot write the updater's state");
                    return Ok(());
                }
            }
            match compose_file::plan(bundle, deploy, compose_files) {
                Ok(Plan::Install) => {}
                // Nothing to install, but the files in place must run the
                // PostgreSQL that runs, on its data.
                Ok(Plan::Same) if forced => return self.database_matches().await,
                Ok(plan) => {
                    tracing::debug!(?plan, "compose file left as is");
                    return Ok(());
                }
                Err(e) => {
                    let error = format!("cannot compare the compose file with this release's: {e}");
                    tracing::warn!(%error);
                    return Err(error);
                }
            }
            if let Err(e) = compose_file::save_previous(deploy, &self.state_dir) {
                let error = format!("compose file left as is: cannot save the current one: {e}");
                tracing::warn!(%error);
                return Err(error);
            }
        }
        self.reporter
            .note("installing the compose file of this release; the server restarts");
        // The compose file of ADR-0109 needs a password for the server's own
        // role, which no older installation has.
        let installed = self
            .env
            .ensure_secret(env_file::POSTGRES_APP_PASSWORD)
            .and_then(|_| compose_file::install(bundle, deploy));
        let mut moved = None;
        let applied = match installed {
            Err(e) => Err(format!("cannot write the compose file: {e}")),
            Ok(()) => match self.move_database().await {
                Err(e) => Err(e),
                Ok(record) => {
                    moved = record;
                    match self.host.apply_compose().await {
                        Ok(()) => self.host.check_stores().await,
                        Err(e) => Err(e),
                    }
                    .map_err(|e| e.to_string())
                }
            },
        };
        let result = match applied {
            Ok(()) => {
                if let Some(record) = &mut moved {
                    self.confirm_move(record);
                }
                self.reporter
                    .note("compose file of this release in place; the server reaches its stores");
                if let Some(record) = &moved {
                    self.finish_move(record, None);
                }
                Ok(())
            }
            Err(e) => {
                self.reporter.note(format!(
                    "warning: the compose file of this release did not work ({e}); the previous one is back"
                ));
                let record = database::read_record(&self.state_dir);
                self.put_back_previous(deploy, record.as_ref()).await;
                if let Some(record) = &record {
                    self.finish_move(record, Some(e.clone()));
                }
                Err(e)
            }
        };
        if let Err(e) = compose_file::finish(&self.state_dir) {
            tracing::warn!(error = %e, "cannot remove the saved compose file");
        }
        result
    }

    /// Puts the saved compose files back and applies them; after a
    /// database move, its new version goes first and the previous one
    /// starts on its data before the rest.
    async fn put_back_previous(&mut self, deploy: &Path, record: Option<&Record>) {
        if let Some(record) = record {
            self.undo_move(record).await;
        }
        let back = match compose_file::put_back(deploy, &self.state_dir) {
            Ok(()) => {
                if let Some(record) = record {
                    self.restart_previous(record).await;
                }
                self.host.apply_compose().await
            }
            Err(e) => Err(HostError(e.to_string())),
        };
        if let Err(e) = back {
            self.reporter.note(format!(
                "warning: the previous compose file did not start either: {e}"
            ));
        }
    }

    /// A database move a restart of the updater interrupted: finished when
    /// the stack ran on the new version already, undone otherwise.
    async fn recover_move(&mut self, record: Record, deploy: &Path) -> Result<(), String> {
        if !record.confirmed && !compose_file::pending(&self.state_dir) {
            database::drop_record(&self.state_dir);
            return Ok(());
        }
        let result = if record.confirmed {
            self.finish_move(&record, None);
            Ok(())
        } else {
            let reason = "the updater restarted while it moved the database".to_owned();
            self.reporter.note(format!(
                "warning: {reason}; the previous compose file is back"
            ));
            self.put_back_previous(deploy, Some(&record)).await;
            self.finish_move(&record, Some(reason.clone()));
            Err(reason)
        };
        if let Err(e) = compose_file::finish(&self.state_dir) {
            tracing::warn!(error = %e, "cannot remove the saved compose file");
        }
        result
    }

    /// The ID of the last update when it put this release in place at the
    /// web interface's request and the compose file was not looked at
    /// since.
    fn compose_due(&self) -> Option<String> {
        let run = self.reporter.status.update.as_ref()?;
        let due = run.state == UpdateState::Succeeded
            && run.to == monitorflow_common::VERSION
            && run.requested_by != COMMAND_LINE;
        let checked =
            std::fs::read_to_string(self.state_dir.join(COMPOSE_CHECKED_FILE)).unwrap_or_default();
        (due && checked != run.id).then(|| run.id.clone())
    }

    /// Reports the retention `.env` sets, keeping the last failure.
    pub fn read_retention(&mut self) {
        let error = self
            .reporter
            .status
            .retention
            .take()
            .and_then(|retention| retention.error);
        match self.env.retention() {
            Ok((metrics, logs)) => {
                self.reporter.status.retention = Some(Retention {
                    metrics,
                    logs,
                    applying: false,
                    error,
                });
            }
            Err(e) => tracing::warn!(error = %e, "cannot read the retention in .env"),
        }
    }

    /// Applies a change from the web interface (ADR-0069): the new values
    /// in `.env`, then the stores recreated with them. A failure puts
    /// `.env` and the stores back and is reported.
    pub async fn set_retention(&mut self, request: &RetentionRequest) {
        tracing::info!(id = %request.id, by = %request.requested_by, "retention change requested");
        if let Some(retention) = &mut self.reporter.status.retention {
            retention.applying = true;
            retention.error = None;
        }
        self.reporter.write();
        let result = self.apply_retention(request).await;
        if let Err(error) = &result {
            tracing::error!(%error, "retention change failed");
        }
        self.read_retention();
        if let Some(retention) = &mut self.reporter.status.retention {
            retention.error = result.err();
        }
        self.reporter.write();
    }

    async fn apply_retention(&self, request: &RetentionRequest) -> Result<(), String> {
        let before = self.env.text().map_err(|e| e.to_string())?;
        let mut text = before.clone();
        for (key, days) in [
            (env_file::UI_METRICS_RETENTION, request.metrics_days),
            (env_file::UI_LOGS_RETENTION, request.logs_days),
        ] {
            if let Some(days) = days {
                text = env_file::with_line(&text, key, &format!("{days}d"));
            }
        }
        self.env.write(&text).map_err(|e| e.to_string())?;
        let Err(error) = self.host.recreate_stores().await else {
            return Ok(());
        };
        self.env.write(&before).map_err(|e| e.to_string())?;
        if let Err(e) = self.host.recreate_stores().await {
            tracing::error!(error = %e, "cannot restart the stores with the old retention");
        }
        Err(error.to_string())
    }

    /// The running server, for the status.
    pub async fn running(&self) -> Option<Running> {
        let version = self.host.server_version().await.ok()?;
        let pins = self.env.pins().unwrap_or_default();
        Some(Running {
            version: version.to_string(),
            server_image: pins.server,
            web_image: pins.web,
            updater_image: pins.updater,
            database: self.host.database_version().await.ok(),
        })
    }

    /// Updates to `target`, as `request` asks, and returns how it ended.
    pub async fn update(&mut self, request: &Request, target: &Version) -> UpdateState {
        self.reporter.begin(request);
        let fail = |e: &dyn std::fmt::Display| Some(e.to_string());

        let running = match self.host.server_version().await {
            Ok(version) => version,
            Err(e) => {
                let error = format!("cannot ask the running server its version: {e}");
                return self.reporter.finish(UpdateState::Failed, Some(error));
            }
        };
        // The running server answers for itself, and the request comes
        // from it: the image `.env` pins, which it cannot change, has the
        // last word, so a server that says it is older cannot have an
        // older release installed.
        let current = match self.host.image_version().await {
            Ok(pinned) if pinned > running => pinned,
            _ => running,
        };
        self.reporter.run().from = Some(current.to_string());
        match release::check_upgrade(&current, target, false) {
            Ok(true) => {}
            Ok(false) => {
                let error = format!("{target} is already running");
                return self.reporter.finish(UpdateState::Failed, Some(error));
            }
            Err(e) => return self.reporter.finish(UpdateState::Failed, fail(&e)),
        }
        let candidate = match self.source.candidate(target).await {
            Ok(candidate) => candidate,
            Err(e) => return self.reporter.finish(UpdateState::Failed, fail(&e)),
        };
        self.reporter.step(format!(
            "release {target} verified: server {}, web {}, updater {}",
            candidate.images.server, candidate.images.web, candidate.images.updater
        ));

        self.reporter.state(UpdateState::Downloading);
        let staged = self.stage_agent_release(&candidate).await;
        let images = &candidate.images;
        for image in [&images.server, &images.web, &images.updater]
            .into_iter()
            .chain(&images.mirror)
        {
            if let Err(e) = self.host.pull(image).await {
                return self.reporter.finish(UpdateState::Failed, fail(&e));
            }
        }
        self.reporter.step("images pulled");

        self.reporter.state(UpdateState::BackingUp);
        let migration_before = match self.host.latest_migration().await {
            Ok(version) => version,
            Err(e) => return self.reporter.finish(UpdateState::Failed, fail(&e)),
        };
        let name = match self
            .backup(
                BackupKind::Update,
                request.id.clone(),
                &request.requested_by,
            )
            .await
        {
            Ok(name) => name,
            Err(e) => {
                let error = format!("backup failed: {e}");
                return self.reporter.finish(UpdateState::Failed, Some(error));
            }
        };
        self.reporter.run().backup = Some(name.clone());
        self.reporter
            .step(format!("database and server data saved to {name}"));

        let previous = match self.env.pins() {
            Ok(pins) => pins,
            Err(e) => return self.reporter.finish(UpdateState::Failed, fail(&e)),
        };
        // A rollback writes them back: refused now rather than then.
        if let Err(e) = previous.check() {
            let error = format!("{}: {e}", self.env.path().display());
            return self.reporter.finish(UpdateState::Failed, Some(error));
        }
        let mut pending = Pending {
            to: target.to_string(),
            previous,
            migration_before,
            phase: Phase::Switching,
        };
        if let Err(e) = self.save_pending(&pending) {
            return self.reporter.finish(UpdateState::Failed, Some(e));
        }
        self.reporter.state(UpdateState::Updating);
        if let Err(e) = self.env.set_pins(&Pins::from(&candidate.images)) {
            self.clear_pending();
            let error = format!("cannot write {}: {e}", self.env.path().display());
            return self.reporter.finish(UpdateState::Failed, Some(error));
        }
        self.reporter
            .step("new images pinned; migrating the database");
        if let Err(e) = self.host.migrate().await {
            return self
                .rollback(
                    &pending,
                    format!("the new version did not migrate the database: {e}"),
                )
                .await;
        }
        self.reporter.step("recreating server and web");
        if let Err(e) = self.host.recreate().await {
            return self
                .rollback(&pending, format!("the new version did not start: {e}"))
                .await;
        }

        self.reporter.state(UpdateState::Checking);
        match self.host.server_version().await {
            Ok(version) if version == *target => {}
            Ok(version) => {
                let reason = format!("the server reports {version}, not {target}");
                return self.rollback(&pending, reason).await;
            }
            Err(e) => {
                let reason = format!("cannot ask the new server its version: {e}");
                return self.rollback(&pending, reason).await;
            }
        }
        self.reporter.step(format!("server {target} is healthy"));
        pending.phase = Phase::Confirmed;
        if let Err(e) = self.save_pending(&pending) {
            tracing::warn!(error = %e, "cannot record the confirmed update");
        }
        self.complete(&pending, staged).await
    }

    /// Writes the whole release into the update volume, for the server's
    /// agent cache: the agent executables for self-updates, the installer
    /// files and the MSI for installs from the server (ADR-0054). Not
    /// fatal: the release can still be imported by hand.
    async fn stage_agent_release(&mut self, candidate: &Candidate) -> bool {
        let dir = self.release_dir(&candidate.release.version);
        let _ = std::fs::remove_dir_all(&dir);
        let written = std::fs::create_dir_all(&dir).and_then(|()| {
            std::fs::write(dir.join(release::SUMS), &candidate.sums)?;
            std::fs::write(dir.join(release::SIGNATURE), &candidate.signature)?;
            std::fs::write(dir.join(release::VERSION_FILE), &candidate.version_file)
        });
        let result = match written {
            Err(e) => Err(e.to_string()),
            Ok(()) => self
                .source
                .release_files(candidate, &dir)
                .await
                .map_err(|e| e.to_string()),
        };
        match result {
            Ok(names) if names.iter().any(|n| crate::source::is_agent(n)) => {
                self.reporter
                    .step(format!("agent release downloaded: {}", names.join(", ")));
                true
            }
            Ok(_) => {
                self.reporter
                    .step("warning: the release has no agent executables");
                false
            }
            Err(e) => {
                self.reporter
                    .step(format!("warning: agent release not downloaded: {e}"));
                false
            }
        }
    }

    fn release_dir(&self, version: &impl std::fmt::Display) -> PathBuf {
        self.update_dir.join(RELEASE_DIR).join(version.to_string())
    }

    /// After the new server is confirmed: the agent cache, then the
    /// updater itself.
    async fn complete(&mut self, pending: &Pending, staged: bool) -> UpdateState {
        self.reporter.state(UpdateState::CachingAgents);
        let dir = self.release_dir(&pending.to);
        if staged {
            let server_dir = self.server_update_dir.join(RELEASE_DIR).join(&pending.to);
            match self.host.import_agent_release(&server_dir).await {
                Ok(()) => self
                    .reporter
                    .step(format!("agent release {} cached for agents", pending.to)),
                Err(e) => self
                    .reporter
                    .step(format!("warning: agent release not cached: {e}")),
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        self.clear_pending();
        let state = self.reporter.finish(UpdateState::Succeeded, None);
        let new = self.env.pins().unwrap_or_default();
        if new.updater != pending.previous.updater {
            self.reporter
                .step("replacing the updater with the new release's");
            if let Err(e) = self.host.replace_updater().await {
                self.reporter
                    .step(format!("warning: the updater was not replaced: {e}"));
            }
        }
        state
    }

    async fn rollback(&mut self, pending: &Pending, reason: String) -> UpdateState {
        self.reporter.step(reason.clone());
        self.reporter.state(UpdateState::RollingBack);
        match self.env.set_pins(&pending.previous) {
            Ok(()) => self.reporter.step("previous images pinned again"),
            Err(e) => self.reporter.step(format!(
                "cannot restore the previous images in {}: {e}",
                self.env.path().display()
            )),
        }
        match self.host.recreate().await {
            Ok(()) => self.reporter.step("previous version restarted"),
            Err(e) => self
                .reporter
                .step(format!("the previous version did not start: {e}")),
        }
        let migrated = match self.host.latest_migration().await {
            Ok(after) => after != pending.migration_before,
            Err(e) => {
                self.reporter
                    .step(format!("cannot tell whether migrations ran: {e}"));
                true
            }
        };
        self.reporter.run().migrated = migrated;
        if migrated {
            let backup = self.reporter.run().backup.clone().unwrap_or_default();
            self.reporter.step(format!(
                "the new version migrated the database, which the previous one cannot use: \
                 restore {backup} with deploy/restore.sh"
            ));
        }
        let _ = std::fs::remove_dir_all(self.release_dir(&pending.to));
        self.clear_pending();
        self.reporter.finish(UpdateState::RolledBack, Some(reason))
    }

    /// Finishes an update interrupted by a restart of the updater: rolled
    /// back unless the new server was already confirmed.
    pub async fn recover(&mut self) -> Option<UpdateState> {
        let bytes = read_small(&self.state_dir.join(PENDING_FILE), MAX_STATE_FILE).ok()??;
        let Ok(pending) = serde_json::from_slice::<Pending>(&bytes) else {
            self.clear_pending();
            return None;
        };
        // The record names a directory to remove and the lines to write
        // in `.env`: one this updater cannot have written is not acted on.
        if let Err(error) = pending.check() {
            tracing::error!(%error, "the record of the interrupted update is refused");
            self.clear_pending();
            return None;
        }
        if self.reporter.status.update.is_none() {
            self.reporter.begin(&Request {
                id: "recovered".into(),
                version: pending.to.clone(),
                requested_by: String::new(),
                requested_at: Timestamp::now(),
            });
        }
        Some(match pending.phase {
            Phase::Switching => {
                let reason = "the updater restarted before the new version was confirmed".into();
                self.rollback(&pending, reason).await
            }
            Phase::Confirmed => {
                let staged = self
                    .release_dir(&pending.to)
                    .join(release::VERSION_FILE)
                    .exists();
                self.complete(&pending, staged).await
            }
        })
    }

    fn save_pending(&self, pending: &Pending) -> Result<(), String> {
        let bytes = serde_json::to_vec(pending).expect("serializes");
        write_atomic(&self.state_dir, PENDING_FILE, &bytes, 0o600)
            .map_err(|e| format!("cannot record the update: {e}"))
    }

    fn clear_pending(&self) {
        let _ = std::fs::remove_file(self.state_dir.join(PENDING_FILE));
    }
}
