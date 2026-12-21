//! PostgreSQL access for mirrors, snapshots and runs, and the per-mirror
//! advisory lock that keeps one job per mirror at a time across processes
//! (ADR-0030).

use serde_json::json;
use sqlx::pool::PoolConnection;
use sqlx::{PgExecutor, PgPool, Postgres};
use uuid::Uuid;

use monitorflow_common::openpgp::PublicKey;

use super::keyring;
use super::model::{Invalid, Mirror, MirrorSpec, Mode, Run, RunKind, Snapshot, Trigger};
use crate::api::audit::{self, Event};

const UNIQUE_VIOLATION: &str = "23505";

/// Error of a run interrupted by the death of the process that held it.
pub const INTERRUPTED: &str = "interrupted: the process running it stopped";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Invalid(#[from] Invalid),
    #[error("a {0} with this name already exists")]
    Duplicate(&'static str),
    #[error("database query failed: {0}")]
    Database(#[from] sqlx::Error),
}

pub(super) const MIRROR_COLUMNS: &str = "id, name, family, upstream_url, distribution, components,
     architectures, sync_interval_s, auto_snapshot, mode, created_at, deleting_at, delete_error";
const SNAPSHOT_COLUMNS: &str =
    "id, mirror_id, name, state, size_bytes, error, created_at, published_at, mode";
const RUN_COLUMNS: &str = "id, mirror_id, kind, trigger, requested_by, state, snapshot_id,
     output, error, started_at, finished_at";

fn is_unique_violation(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(e) if e.code().as_deref() == Some(UNIQUE_VIOLATION))
}

/// Validates and inserts `spec`, audited as `mirror.create` by `actor`
/// (`(kind, id)` as in the audit log).
pub async fn create(
    pool: &PgPool,
    spec: &MirrorSpec,
    actor: (&str, &str),
) -> Result<Mirror, StoreError> {
    let mut tx = pool.begin().await?;
    let mirror = create_in(&mut tx, spec, &[], actor).await?;
    tx.commit().await?;
    Ok(mirror)
}

/// [`create`] with the upstream keys the mirror alone trusts (ADR-0238),
/// in the caller's transaction; none for the shared keyring.
pub async fn create_in(
    tx: &mut sqlx::PgConnection,
    spec: &MirrorSpec,
    keys: &[PublicKey],
    actor: (&str, &str),
) -> Result<Mirror, StoreError> {
    spec.validate()?;
    if keys.len() > keyring::MAX_KEYS {
        return Err(Invalid(format!("at most {} upstream keys", keyring::MAX_KEYS)).into());
    }
    // SQL-safe: interpolates only the constant MIRROR_COLUMNS.
    let mirror: Mirror = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO mirrors (name, family, upstream_url, distribution, components,
                              architectures, sync_interval_s, auto_snapshot, mode)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING {MIRROR_COLUMNS}"
    )))
    .bind(&spec.name)
    .bind(spec.family)
    .bind(&spec.upstream_url)
    .bind(&spec.distribution)
    .bind(&spec.components)
    .bind(&spec.architectures)
    .bind(spec.sync_interval_s)
    .bind(spec.auto_snapshot)
    .bind(spec.mode)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        if is_unique_violation(&e) {
            StoreError::Duplicate("mirror")
        } else {
            e.into()
        }
    })?;
    let mut details = json!({
        "name": mirror.name,
        "family": mirror.family,
        "upstream_url": mirror.upstream_url,
        "mode": mirror.mode,
    });
    if !keys.is_empty() {
        let fingerprints: Vec<&str> = keys.iter().map(|k| k.fingerprint.as_str()).collect();
        details["upstream_keys"] = json!(fingerprints);
    }
    audit::record(
        &mut *tx,
        Event {
            actor_kind: actor.0,
            actor_id: actor.1,
            action: "mirror.create",
            target: Some(("mirror", &mirror.id.to_string())),
            details,
        },
    )
    .await?;
    keyring::insert(&mut *tx, mirror.id, keys).await?;
    Ok(mirror)
}

/// Sets the mode of `mirror`'s next sync (ADR-0142), audited as
/// `mirror.mode` when it changes.
pub async fn set_mode(
    pool: &PgPool,
    mirror: &Mirror,
    mode: Mode,
    actor: (&str, &str),
) -> Result<Mirror, sqlx::Error> {
    let mut tx = pool.begin().await?;
    // SQL-safe: interpolates only the constant MIRROR_COLUMNS.
    let updated: Mirror = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE mirrors SET mode = $2 WHERE id = $1 RETURNING {MIRROR_COLUMNS}"
    )))
    .bind(mirror.id)
    .bind(mode)
    .fetch_one(&mut *tx)
    .await?;
    if mirror.mode != mode {
        audit::record(
            &mut *tx,
            Event {
                actor_kind: actor.0,
                actor_id: actor.1,
                action: "mirror.mode",
                target: Some(("mirror", &mirror.id.to_string())),
                details: json!({ "name": mirror.name, "from": mirror.mode, "to": mode }),
            },
        )
        .await?;
    }
    tx.commit().await?;
    Ok(updated)
}

/// Every mirror, by name.
pub async fn list(db: impl PgExecutor<'_>) -> Result<Vec<Mirror>, sqlx::Error> {
    // SQL-safe: interpolates only the constant MIRROR_COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {MIRROR_COLUMNS} FROM mirrors ORDER BY name"
    )))
    .fetch_all(db)
    .await
}

pub async fn get(db: impl PgExecutor<'_>, id: Uuid) -> Result<Option<Mirror>, sqlx::Error> {
    // SQL-safe: interpolates only the constant MIRROR_COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {MIRROR_COLUMNS} FROM mirrors WHERE id = $1"
    )))
    .bind(id)
    .fetch_optional(db)
    .await
}

/// The mirror `name`, unless it is being deleted: nothing new may use it.
pub async fn by_name(db: impl PgExecutor<'_>, name: &str) -> Result<Option<Mirror>, sqlx::Error> {
    // SQL-safe: interpolates only the constant MIRROR_COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {MIRROR_COLUMNS} FROM mirrors WHERE name = $1 AND deleting_at IS NULL"
    )))
    .bind(name)
    .fetch_optional(db)
    .await
}

/// Mirrors being deleted, by name (ADR-0075).
pub async fn deleting(db: impl PgExecutor<'_>) -> Result<Vec<Mirror>, sqlx::Error> {
    // SQL-safe: interpolates only the constant MIRROR_COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {MIRROR_COLUMNS} FROM mirrors WHERE deleting_at IS NOT NULL ORDER BY name"
    )))
    .fetch_all(db)
    .await
}

/// Whether the mirror `id` is being deleted or is gone.
pub async fn is_going(db: impl PgExecutor<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    let kept: Option<bool> =
        sqlx::query_scalar("SELECT deleting_at IS NULL FROM mirrors WHERE id = $1")
            .bind(id)
            .fetch_optional(db)
            .await?;
    Ok(kept != Some(true))
}

/// Mirrors with an interval whose last sync run started at least that long
/// ago, or never ran, and that have nothing running.
pub async fn due(db: impl PgExecutor<'_>) -> Result<Vec<Mirror>, sqlx::Error> {
    // SQL-safe: interpolates only the constant MIRROR_COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {MIRROR_COLUMNS} FROM mirrors m
         WHERE sync_interval_s IS NOT NULL AND deleting_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM mirror_runs r
                           WHERE r.mirror_id = m.id AND r.state = 'running')
           AND COALESCE((SELECT max(started_at) FROM mirror_runs r
                         WHERE r.mirror_id = m.id AND r.kind = 'sync'), '-infinity')
               <= now() - make_interval(secs => sync_interval_s)
         ORDER BY name"
    )))
    .fetch_all(db)
    .await
}

/// The mirror's snapshots still on disk, newest first.
pub async fn snapshots(
    db: impl PgExecutor<'_>,
    mirror_id: Uuid,
    limit: i64,
) -> Result<Vec<Snapshot>, sqlx::Error> {
    // SQL-safe: interpolates only the constant SNAPSHOT_COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {SNAPSHOT_COLUMNS} FROM mirror_snapshots
         WHERE mirror_id = $1 AND state <> 'pruned'
         ORDER BY created_at DESC, name DESC LIMIT $2"
    )))
    .bind(mirror_id)
    .bind(limit)
    .fetch_all(db)
    .await
}

/// The newest published snapshot: what `current` points at.
pub async fn latest_published(
    db: impl PgExecutor<'_>,
    mirror_id: Uuid,
) -> Result<Option<Snapshot>, sqlx::Error> {
    // SQL-safe: interpolates only the constant SNAPSHOT_COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {SNAPSHOT_COLUMNS} FROM mirror_snapshots
         WHERE mirror_id = $1 AND state = 'published'
         ORDER BY published_at DESC LIMIT 1"
    )))
    .bind(mirror_id)
    .fetch_optional(db)
    .await
}

/// The mirror's runs, newest first.
pub async fn runs(
    db: impl PgExecutor<'_>,
    mirror_id: Uuid,
    limit: i64,
) -> Result<Vec<Run>, sqlx::Error> {
    // SQL-safe: interpolates only the constant RUN_COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLUMNS} FROM mirror_runs WHERE mirror_id = $1
         ORDER BY started_at DESC LIMIT $2"
    )))
    .bind(mirror_id)
    .bind(limit)
    .fetch_all(db)
    .await
}

pub async fn run(db: impl PgExecutor<'_>, id: Uuid) -> Result<Option<Run>, sqlx::Error> {
    // SQL-safe: interpolates only the constant RUN_COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLUMNS} FROM mirror_runs WHERE id = $1"
    )))
    .bind(id)
    .fetch_optional(db)
    .await
}

/// Proof that this process runs the only job of one mirror. Held on a
/// dedicated connection that is closed, not returned to the pool, when the
/// lock goes away: closing the session releases the advisory lock even if
/// the job panics.
pub struct MirrorLock {
    conn: PoolConnection<Postgres>,
    mirror_id: Uuid,
}

impl std::fmt::Debug for MirrorLock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MirrorLock")
            .field("mirror_id", &self.mirror_id)
            .finish()
    }
}

/// The advisory lock key of a mirror, from its ID.
const LOCK_KEY: &str = "hashtextextended('monitorflow.mirror:' || $1::text, 0)";
/// The advisory lock every job shares and retention holds alone, as
/// `aptly db cleanup` deletes what a running `aptly mirror update` has
/// downloaded but not recorded yet (ADR-0074).
const ALL_MIRRORS_KEY: &str = "hashtextextended('monitorflow.mirrors', 0)";

impl MirrorLock {
    /// The lock of `mirror_id`, or `None` while another session holds it
    /// or retention runs or waits to run.
    pub async fn try_acquire(pool: &PgPool, mirror_id: Uuid) -> Result<Option<Self>, sqlx::Error> {
        let mut conn = pool.acquire().await?;
        conn.close_on_drop();
        // SQL-safe: interpolates only the constants ALL_MIRRORS_KEY and LOCK_KEY.
        let locked: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT pg_try_advisory_lock_shared({ALL_MIRRORS_KEY}) AND pg_try_advisory_lock({LOCK_KEY})"
        )))
        .bind(mirror_id)
        .fetch_one(&mut *conn)
        .await?;
        Ok(locked.then_some(Self { conn, mirror_id }))
    }

    pub fn mirror_id(&self) -> Uuid {
        self.mirror_id
    }

    /// Marks the mirror's stale `running` runs failed: their process lost
    /// the lock, so it is gone. Then inserts a new running run.
    pub async fn start_run(
        &mut self,
        kind: RunKind,
        trigger: Trigger,
        requested_by: Option<&str>,
    ) -> Result<Run, sqlx::Error> {
        sqlx::query(
            "UPDATE mirror_runs SET state = 'failed', error = $2, finished_at = now()
             WHERE mirror_id = $1 AND state = 'running'",
        )
        .bind(self.mirror_id)
        .bind(INTERRUPTED)
        .execute(&mut *self.conn)
        .await?;
        sqlx::query(
            "UPDATE mirror_snapshots SET state = 'failed', error = $2
             WHERE mirror_id = $1 AND state = 'creating'",
        )
        .bind(self.mirror_id)
        .bind(INTERRUPTED)
        .execute(&mut *self.conn)
        .await?;
        // SQL-safe: interpolates only the constant RUN_COLUMNS.
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "INSERT INTO mirror_runs (mirror_id, kind, trigger, requested_by)
             VALUES ($1, $2, $3, $4) RETURNING {RUN_COLUMNS}"
        )))
        .bind(self.mirror_id)
        .bind(kind)
        .bind(trigger)
        .bind(requested_by)
        .fetch_one(&mut *self.conn)
        .await
    }

    /// Unlocks and closes the connection.
    pub async fn release(mut self) {
        // SQL-safe: interpolates only the constants LOCK_KEY and ALL_MIRRORS_KEY.
        let unlocked = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT pg_advisory_unlock({LOCK_KEY}), pg_advisory_unlock_shared({ALL_MIRRORS_KEY})"
        )))
        .bind(self.mirror_id)
        .execute(&mut *self.conn)
        .await;
        if let Err(error) = unlocked {
            // Closing the connection below releases it anyway.
            tracing::warn!(%error, mirror_id = %self.mirror_id, "cannot release the mirror lock");
        }
        let _ = self.conn.close().await;
    }
}

/// Proof that no mirror job runs, and that none starts until this is
/// dropped. Closed like a [`MirrorLock`].
pub struct RetentionLock {
    conn: PoolConnection<Postgres>,
}

impl RetentionLock {
    /// Waits for the running jobs to end. Postgres queues new shared
    /// requests behind this one, so jobs started meanwhile get `None` from
    /// [`MirrorLock::try_acquire`] and the wait is bounded by the jobs
    /// running now.
    pub async fn acquire(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let mut conn = pool.acquire().await?;
        conn.close_on_drop();
        // SQL-safe: interpolates only the constant ALL_MIRRORS_KEY.
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT pg_advisory_lock({ALL_MIRRORS_KEY})"
        )))
        .execute(&mut *conn)
        .await?;
        Ok(Self { conn })
    }

    /// Unlocks and closes the connection. Closing alone would leave the
    /// lock to the backend until it exits, after `close` returns, so a job
    /// started right after a pass could still find it held.
    pub async fn release(mut self) {
        // SQL-safe: interpolates only the constant ALL_MIRRORS_KEY.
        let unlocked = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT pg_advisory_unlock({ALL_MIRRORS_KEY})"
        )))
        .execute(&mut *self.conn)
        .await;
        if let Err(error) = unlocked {
            // Closing the connection below releases it anyway.
            tracing::warn!(%error, "cannot release the retention lock");
        }
        let _ = self.conn.close().await;
    }
}

/// Replaces the stored output of a running run, so it shows progress.
pub async fn set_output(
    db: impl PgExecutor<'_>,
    run_id: Uuid,
    output: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE mirror_runs SET output = $2 WHERE id = $1 AND state = 'running'")
        .bind(run_id)
        .bind(output)
        .execute(db)
        .await?;
    Ok(())
}

/// Ends a run: succeeded without `error`, failed with it.
pub async fn finish_run(
    db: impl PgExecutor<'_>,
    run_id: Uuid,
    output: &str,
    error: Option<&str>,
    snapshot_id: Option<Uuid>,
) -> Result<Run, sqlx::Error> {
    // SQL-safe: interpolates only the constant RUN_COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE mirror_runs
         SET state = CASE WHEN $3::text IS NULL THEN 'succeeded' ELSE 'failed' END,
             output = $2, error = $3, snapshot_id = COALESCE($4, snapshot_id),
             finished_at = now()
         WHERE id = $1 RETURNING {RUN_COLUMNS}"
    )))
    .bind(run_id)
    .bind(output)
    .bind(error)
    .bind(snapshot_id)
    .fetch_one(db)
    .await
}

/// Inserts a snapshot in state `creating`, built in `mode`, or takes over
/// a failed or removed one of the same name. Needs the mirror's lock.
pub async fn insert_snapshot(
    lock: &mut MirrorLock,
    name: &str,
    mode: Mode,
) -> Result<Snapshot, StoreError> {
    super::model::validate_snapshot_name(name)?;
    // SQL-safe: interpolates only the constant SNAPSHOT_COLUMNS.
    let row: Option<Snapshot> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO mirror_snapshots (mirror_id, name, mode) VALUES ($1, $2, $3)
         ON CONFLICT (mirror_id, name) DO UPDATE
             SET state = 'creating', error = NULL, size_bytes = NULL, created_at = now(),
                 mode = $3
             WHERE mirror_snapshots.state IN ('failed', 'pruned')
         RETURNING {SNAPSHOT_COLUMNS}"
    )))
    .bind(lock.mirror_id)
    .bind(name)
    .bind(mode)
    .fetch_optional(&mut *lock.conn)
    .await?;
    row.ok_or(StoreError::Duplicate("snapshot"))
}

pub async fn publish_snapshot(
    db: impl PgExecutor<'_>,
    id: Uuid,
    size_bytes: Option<i64>,
) -> Result<Snapshot, sqlx::Error> {
    // SQL-safe: interpolates only the constant SNAPSHOT_COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE mirror_snapshots SET state = 'published', size_bytes = $2, published_at = now()
         WHERE id = $1 RETURNING {SNAPSHOT_COLUMNS}"
    )))
    .bind(id)
    .bind(size_bytes)
    .fetch_one(db)
    .await
}

pub async fn fail_snapshot(
    db: impl PgExecutor<'_>,
    id: Uuid,
    error: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE mirror_snapshots SET state = 'failed', error = $2 WHERE id = $1")
        .bind(id)
        .bind(error)
        .execute(db)
        .await?;
    Ok(())
}
