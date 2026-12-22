//! Syncs and snapshots of one mirror (ADR-0030). [`Mirrors::begin`] takes
//! the mirror's lock and records a running run; [`Job::execute`] runs the
//! tools, stores their output as it goes and ends the run. A failing tool
//! fails the run, never the caller. Deleting the mirror stops its job at
//! the tool it is running (ADR-0075).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use monitorflow_common::mirror::demand::{OnDemand, Source};
use monitorflow_common::mirror::evict::Outcome;
use monitorflow_common::mirror::repo::fetch::Login;
use monitorflow_common::time::Timestamp;
use sqlx::PgPool;
use tokio::sync::Notify;
use uuid::Uuid;

use super::keyring::{self, Keyring};
use super::layout::{self, Layout};
use super::model::{self, Family, Invalid, Mirror, Mode, Run, RunKind, Trigger};
use super::runner::{keep_tail, Invocation, Runner, OUTPUT_TAIL};
use super::store::{self, MirrorLock, StoreError};
use super::{apt, dnf, ondemand, signing};
use crate::repositories::model::Credentials;
use crate::repositories::store::{self as repositories, MirrorLogins};

/// How often a running tool looks for its mirror being deleted.
const WATCH: Duration = Duration::from_secs(5);
/// Error of a run stopped by deleting its mirror.
pub const STOPPED: &str = "stopped: this mirror is being removed";

/// What a job does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobKind {
    /// Update from upstream, then snapshot if the mirror has
    /// `auto_snapshot`.
    Sync,
    /// Snapshot what the last sync fetched, named after the time unless
    /// named here.
    Snapshot(Option<String>),
}

#[derive(Debug, thiserror::Error)]
pub enum JobError {
    #[error("this mirror is busy with another sync or snapshot, or old snapshots are being removed; try again in a few minutes")]
    Busy,
    #[error("the mirror has no successful sync to snapshot")]
    NotSynced,
    #[error("this mirror is being removed")]
    Going,
    #[error(transparent)]
    Invalid(#[from] Invalid),
    #[error("database query failed: {0}")]
    Database(#[from] sqlx::Error),
}

/// Runs mirror jobs; clones are cheap.
#[derive(Clone)]
pub struct Mirrors {
    pool: PgPool,
    runner: Arc<dyn Runner>,
    layout: Layout,
    ondemand: OnDemand,
    /// Told when a download made the on-demand store grow.
    grew: Arc<Notify>,
    /// The outcome of the last eviction, for the Mirrors page.
    last_eviction: Arc<Mutex<Option<Outcome>>>,
}

/// A job holding its mirror's lock, ready to execute.
pub struct Job {
    mirrors: Mirrors,
    mirror: Mirror,
    kind: JobKind,
    lock: MirrorLock,
    run: Run,
    log: String,
}

impl Mirrors {
    pub fn new(pool: PgPool, runner: Arc<dyn Runner>, layout: Layout) -> Self {
        let grew = Arc::new(Notify::new());
        let told = grew.clone();
        let ondemand = OnDemand::with_logins(
            layout.store(),
            Source::Origin(ondemand::client()),
            Some(Box::new(move |_| told.notify_one())),
            Some(Arc::new(MirrorLogins(pool.clone()))),
        );
        Self {
            pool,
            runner,
            layout,
            ondemand,
            grew,
            last_eviction: Arc::new(Mutex::new(None)),
        }
    }

    /// Ends when a download has made the on-demand store grow since the
    /// last call.
    pub async fn grew(&self) {
        self.grew.notified().await
    }

    /// The outcome of the last eviction pass, `None` before the first.
    pub fn last_eviction(&self) -> Option<Outcome> {
        *self
            .last_eviction
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn set_last_eviction(&self, outcome: Outcome) {
        *self
            .last_eviction
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(outcome);
    }

    /// Fetches the packages of on-demand snapshots, for the listener and
    /// prefetching alike, which share their downloads (ADR-0142).
    pub fn ondemand(&self) -> &OnDemand {
        &self.ondemand
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Runs `gpg` for the source configuration commands (ADR-0035).
    pub fn runner(&self) -> &dyn Runner {
        self.runner.as_ref()
    }

    /// Locks `mirror` and records a running run, or says why not.
    pub async fn begin(
        &self,
        mirror: &Mirror,
        kind: JobKind,
        trigger: Trigger,
        requested_by: Option<&str>,
    ) -> Result<Job, JobError> {
        if let JobKind::Snapshot(Some(name)) = &kind {
            model::validate_snapshot_name(name)?;
        }
        let mut lock = MirrorLock::try_acquire(&self.pool, mirror.id)
            .await?
            .ok_or(JobError::Busy)?;
        // After the lock: a deletion from now on is seen by `Job::step`.
        match store::is_going(&self.pool, mirror.id).await {
            Ok(false) => {}
            going => {
                lock.release().await;
                going?;
                return Err(JobError::Going);
            }
        }
        if matches!(kind, JobKind::Snapshot(_)) {
            let synced: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM mirror_runs
                                WHERE mirror_id = $1 AND kind = 'sync' AND state = 'succeeded')",
            )
            .bind(mirror.id)
            .fetch_one(&self.pool)
            .await?;
            if !synced {
                lock.release().await;
                return Err(JobError::NotSynced);
            }
        }
        let run_kind = match kind {
            JobKind::Sync => RunKind::Sync,
            JobKind::Snapshot(_) => RunKind::Snapshot,
        };
        let run = lock.start_run(run_kind, trigger, requested_by).await?;
        tracing::info!(mirror = %mirror.name, run = %run.id, kind = ?run_kind, ?trigger, "mirror job started");
        Ok(Job {
            mirrors: self.clone(),
            mirror: mirror.clone(),
            kind,
            lock,
            run,
            log: String::new(),
        })
    }
}

/// Ends when the mirror `id` is being deleted. Dropping the tool's future
/// then kills it, here or in the sidecar. A database that does not answer
/// says nothing, so the job goes on.
async fn deletion(pool: &PgPool, id: Uuid) {
    loop {
        if store::is_going(pool, id).await.unwrap_or(false) {
            return;
        }
        tokio::time::sleep(WATCH).await;
    }
}

/// A failed step, with the message stored as the run's error.
struct Failed(String);

impl<E: std::fmt::Display> From<E> for Failed {
    fn from(error: E) -> Self {
        Self(error.to_string())
    }
}

impl Job {
    pub fn run(&self) -> &Run {
        &self.run
    }

    /// Runs the job to its end and returns the finished run. Errors are
    /// recorded in the run, and logged when even that fails.
    pub async fn execute(mut self) -> Run {
        let result = match self.kind.clone() {
            JobKind::Sync => match self.sync().await {
                Ok(()) if self.mirror.auto_snapshot => self.snapshot(None).await.map(Some),
                Ok(()) => Ok(None),
                Err(e) => Err(e),
            },
            JobKind::Snapshot(name) => self.snapshot(name).await.map(Some),
        };
        let (error, snapshot) = match result {
            Ok(snapshot) => (None, snapshot),
            Err(Failed(error)) => (Some(error), None),
        };
        if self.mirror.mode == Mode::OnDemand && snapshot.is_some() {
            // Pending updates the new snapshot lists, without holding the
            // job (ADR-0142).
            let (mirrors, mirror) = (self.mirrors.clone(), self.mirror.clone());
            tokio::spawn(async move {
                super::prefetch::after_sync(&mirrors, &mirror).await;
            });
        }
        let output = keep_tail(&self.log, OUTPUT_TAIL);
        let pool = self.mirrors.pool.clone();
        let finished =
            store::finish_run(&pool, self.run.id, &output, error.as_deref(), snapshot).await;
        self.lock.release().await;
        match &error {
            None => {
                tracing::info!(mirror = %self.mirror.name, run = %self.run.id, "mirror job succeeded")
            }
            Some(error) => {
                tracing::warn!(mirror = %self.mirror.name, run = %self.run.id, %error, "mirror job failed")
            }
        }
        match finished {
            Ok(run) => run,
            Err(e) => {
                tracing::error!(error = %e, run = %self.run.id, "cannot record the end of a mirror job");
                self.run
            }
        }
    }

    /// Runs one command, appending it and its output to the log.
    async fn step(&mut self, invocation: Invocation) -> Result<String, Failed> {
        self.log.push_str(&format!("$ {invocation}\n"));
        let result = tokio::select! {
            result = self.mirrors.runner.run(&invocation) => result,
            () = deletion(&self.mirrors.pool, self.mirror.id) => {
                self.log.push_str(&format!("{STOPPED}\n"));
                return Err(Failed(STOPPED.to_owned()));
            }
        };
        let output = match &result {
            Ok(output) => Some(output),
            Err(error) => error.output(),
        };
        if let Some(output) = output {
            self.log.push_str(&output.combined());
        }
        let checked = result.and_then(|output| output.check(&invocation));
        if let Err(error) = &checked {
            self.log.push_str(&format!("{error}\n"));
        }
        let shown = keep_tail(&self.log, OUTPUT_TAIL);
        if let Err(error) = store::set_output(&self.mirrors.pool, self.run.id, &shown).await {
            tracing::warn!(%error, run = %self.run.id, "cannot store mirror job output");
        }
        Ok(checked?.stdout)
    }

    async fn blocking<T: Send + 'static>(
        f: impl FnOnce() -> std::io::Result<T> + Send + 'static,
    ) -> Result<T, Failed> {
        Ok(tokio::task::spawn_blocking(f).await??)
    }

    async fn sync(&mut self) -> Result<(), Failed> {
        let layout = self.mirrors.layout.clone();
        let prepared = layout.clone();
        Self::blocking(move || prepared.prepare()).await?;
        let keyring = keyring::prepare(&self.mirrors.pool, &layout, &self.mirror).await?;
        let login = repositories::mirror_login(&self.mirrors.pool, &self.mirror.name).await?;
        if self.mirror.mode == Mode::OnDemand {
            let login = login.map(Credentials::into_login);
            return self.sync_on_demand(&layout, &keyring, login).await;
        }
        if login.is_some() {
            return Err(Failed(
                "a mirror in full mode cannot use a login, which aptly and reposync would keep in \
                 their own files: switch it to on demand (ADR-0238)"
                    .into(),
            ));
        }
        match self.mirror.family {
            Family::Apt => {
                let existing = self.step(apt::list(&layout)).await?;
                let existing: Vec<&str> = existing.lines().map(str::trim).collect();
                for component in self.mirror.components.clone() {
                    if !existing.contains(&apt::mirror_name(&self.mirror, &component).as_str()) {
                        self.step(apt::create(
                            &layout,
                            &self.mirror,
                            &component,
                            &keyring.path,
                        ))
                        .await?;
                    }
                    self.step(apt::update(
                        &layout,
                        &self.mirror,
                        &component,
                        &keyring.path,
                    ))
                    .await?;
                }
            }
            Family::Dnf => {
                let work = layout.dnf_work(&self.mirror);
                Self::blocking(move || std::fs::create_dir_all(work)).await?;
                self.step(dnf::reposync(&layout, &self.mirror)).await?;
                self.step(dnf::createrepo(&layout, &self.mirror)).await?;
            }
        }
        Ok(())
    }

    /// Downloads the indexes only (ADR-0142), the upstream's `Release`
    /// verified with gpg before anything it lists is read.
    async fn sync_on_demand(
        &mut self,
        layout: &Layout,
        keyring: &Keyring,
        login: Option<Login>,
    ) -> Result<(), Failed> {
        self.log
            .push_str(&format!("# indexes of {}\n", self.mirror.upstream_url));
        let mut staging = ondemand::Staging::start(layout, &self.mirror, login).await?;
        match self.mirror.family {
            Family::Apt => {
                let (release, signature) = staging.apt_roots().await?;
                let status = self
                    .step(signing::verify_upstream(
                        &keyring.path,
                        &signature,
                        &release,
                    ))
                    .await?;
                if !signing::verified(&status) {
                    return Err(Failed(format!(
                        "the upstream's Release is not signed by a valid key of {} (an expired or revoked key is refused)",
                        keyring.describe()
                    )));
                }
                staging.apt_indexes().await?;
            }
            Family::Dnf => staging.dnf().await?,
        }
        let stats = staging.finish().await?;
        self.log.push_str(&format!(
            "{} index files downloaded ({} bytes), {} already stored, {} packages listed\n",
            stats.downloaded, stats.bytes, stats.reused, stats.packages
        ));
        Ok(())
    }

    /// Creates, publishes and records one snapshot, then moves `current`.
    async fn snapshot(&mut self, name: Option<String>) -> Result<Uuid, Failed> {
        let name = name.unwrap_or_else(|| model::snapshot_name_at(Timestamp::now()));
        let snapshot = store::insert_snapshot(&mut self.lock, &name, self.mirror.mode)
            .await
            .map_err(|e| match e {
                StoreError::Duplicate(_) => Failed(format!("snapshot `{name}` already exists")),
                other => Failed::from(other),
            })?;
        self.log.push_str(&format!("# snapshot {name}\n"));
        match self.build_snapshot(&name).await {
            Ok(size) => {
                store::publish_snapshot(&self.mirrors.pool, snapshot.id, size).await?;
                Ok(snapshot.id)
            }
            Err(Failed(error)) => {
                store::fail_snapshot(&self.mirrors.pool, snapshot.id, &error).await?;
                Err(Failed(error))
            }
        }
    }

    /// The published snapshot's size, if it could be counted.
    async fn build_snapshot(&mut self, name: &str) -> Result<Option<i64>, Failed> {
        let layout = self.mirrors.layout.clone();
        let keys = self.step(signing::list_secret_keys()).await?;
        let key = signing::the_key(&keys)?;
        let dir = layout.mirror_dir(&self.mirror);
        let published = dir.join(name);
        match (self.mirror.mode, self.mirror.family) {
            (Mode::OnDemand, family) => {
                let building = dir.join(format!(".creating-{name}"));
                let (l, m, b) = (layout.clone(), self.mirror.clone(), building.clone());
                Self::blocking(move || ondemand::stage_snapshot(&l, &m, &b)).await?;
                let signed = ondemand::signed_file(&self.mirror, &building);
                match family {
                    Family::Apt => {
                        self.step(signing::clearsign(&signed, &key)).await?;
                        self.step(signing::detach_sign(&signed, &key)).await?;
                    }
                    Family::Dnf => {
                        self.step(dnf::sign_repomd(&building, &key)).await?;
                    }
                }
                let target = published.clone();
                Self::blocking(move || std::fs::rename(building, target)).await?;
            }
            (Mode::Full, Family::Apt) => {
                for cleanup in apt::cleanup(&layout, &self.mirror, name) {
                    // Absent objects are the normal case; only the log
                    // shows these.
                    let _ = self.step(cleanup).await;
                }
                for component in self.mirror.components.clone() {
                    self.step(apt::snapshot(&layout, &self.mirror, &component, name))
                        .await?;
                }
                self.step(apt::publish(&layout, &self.mirror, name, &key))
                    .await?;
            }
            (Mode::Full, Family::Dnf) => {
                let work = layout.dnf_work(&self.mirror);
                let building = dir.join(format!(".creating-{name}"));
                let target = building.clone();
                Self::blocking(move || {
                    std::fs::create_dir_all(target.parent().expect("has a parent"))?;
                    layout::remove_tree(&target)?;
                    layout::link_tree(&work, &target, &["repodata"])
                })
                .await?;
                self.step(dnf::sign_repomd(&building, &key)).await?;
                let target = published.clone();
                Self::blocking(move || std::fs::rename(building, target)).await?;
            }
        }
        let current_dir = dir.clone();
        let snapshot = name.to_owned();
        Self::blocking(move || layout::swap_current(&current_dir, &snapshot)).await?;
        let size = tokio::task::spawn_blocking(move || layout::tree_size(&published))
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|s| i64::try_from(s).ok());
        Ok(size)
    }
}

/// Audits a sync or snapshot requested by `actor` (`(kind, id)` as in the
/// audit log) as `mirror.sync` or `mirror.snapshot`. Scheduled runs are
/// not audited; their rows are the record.
pub async fn audit_request(
    pool: &PgPool,
    actor: (&str, &str),
    mirror: &Mirror,
    run: &Run,
) -> Result<(), sqlx::Error> {
    let action = match run.kind {
        RunKind::Sync => "mirror.sync",
        RunKind::Snapshot => "mirror.snapshot",
    };
    crate::api::audit::record(
        pool,
        crate::api::audit::Event {
            actor_kind: actor.0,
            actor_id: actor.1,
            action,
            target: Some(("mirror", &mirror.id.to_string())),
            details: serde_json::json!({ "name": mirror.name, "run_id": run.id }),
        },
    )
    .await
}
