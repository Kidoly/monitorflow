//! Read-side queries for the API: campaigns with their customer, windows,
//! per-wave counts and per-server status (ADR-0033).

use monitorflow_common::time::Timestamp;
use sqlx::PgPool;
use uuid::Uuid;

use super::model::{CampaignState, PinnedMirror, Window};
use super::store::{CampaignRow, RunSettings, WindowRow, COLUMNS, WINDOW_COLUMNS};
use crate::commands::State as CommandState;

/// What `GET /api/campaigns` filters on.
#[derive(Debug, Clone)]
pub struct ListFilter {
    /// Customers the user reads, as from `Scope::bind`.
    pub customers: (bool, Vec<Uuid>),
    pub customer_id: Option<Uuid>,
    pub state: Option<CampaignState>,
    /// `(created_at, id)` of the last campaign of the previous page.
    pub before: Option<(Timestamp, Uuid)>,
    pub limit: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Listed {
    #[sqlx(flatten)]
    pub campaign: CampaignRow,
    pub customer_name: String,
}

/// Servers of one wave by status.
#[derive(Debug, Clone, Default, PartialEq, Eq, sqlx::FromRow)]
pub struct WaveCounts {
    pub campaign_id: Uuid,
    pub wave: i32,
    pub total: i64,
    pub pending: i64,
    pub in_progress: i64,
    pub succeeded: i64,
    pub failed: i64,
    pub cancelled: i64,
    /// Of `failed`, those whose command expired before it started.
    pub expired: i64,
    /// Set aside, never reached, waiting for another window (ADR-0200).
    pub set_aside: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct WaveRow {
    pub position: i32,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
}

/// One server of a campaign and its current command.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct TargetRow {
    pub wave: i32,
    pub server_id: Uuid,
    pub peer_id: String,
    pub hostname: String,
    pub site_id: Uuid,
    pub command_id: Option<Uuid>,
    pub command_state: Option<CommandState>,
    pub exit_code: Option<i32>,
    /// The target's error, else its command's.
    pub error: Option<String>,
    pub finished_at: Option<Timestamp>,
    pub sources_command_id: Option<Uuid>,
    pub restore_command_id: Option<Uuid>,
    pub restore_state: Option<CommandState>,
    pub snapshot_command_id: Option<Uuid>,
    /// The command is a major upgrade (ADR-0182).
    pub major_upgrade: bool,
    /// The agent's phase of this server's major upgrade.
    pub upgrade_phase: Option<String>,
    /// Its Proxmox snapshot before the upgrade: `taking`, `taken`,
    /// `limited` or `failed`.
    pub vm_snapshot_state: Option<String>,
    pub upgraded_at: Option<Timestamp>,
    /// `waiting` or `given_up` once set aside, never reached (ADR-0200).
    pub aside_state: Option<String>,
}

impl TargetRow {
    /// `pending`, the command's state, or `skipped`; `failed` when the
    /// sources could not be restored after the update. A major upgrade
    /// whose command succeeded (the upgrade started) is `upgrading` until
    /// it is found done, or `failed` with why (ADR-0182). A server set
    /// aside, never reached, is `set_aside` until a command reaches it
    /// (ADR-0200).
    pub fn status(&self) -> &'static str {
        let waiting = self.aside_state.as_deref() == Some("waiting");
        if waiting && matches!(self.command_state, None | Some(CommandState::Queued)) {
            return "set_aside";
        }
        let restore_failed = self
            .restore_state
            .is_some_and(|s| s.is_final() && s != CommandState::Succeeded);
        let upgrade = self.major_upgrade && self.command_state == Some(CommandState::Succeeded);
        match (self.command_state, &self.error) {
            (Some(_), Some(_)) if upgrade => CommandState::Failed.as_str(),
            (Some(_), None) if upgrade && self.upgraded_at.is_none() => "upgrading",
            (Some(_), _) if restore_failed => CommandState::Failed.as_str(),
            (Some(state), _) => state.as_str(),
            (None, Some(_)) => "skipped",
            (None, None) => "pending",
        }
    }
}

pub async fn list(pool: &PgPool, filter: &ListFilter) -> Result<Vec<Listed>, sqlx::Error> {
    let (before_at, before_id) = filter.before.unzip();
    // SQL-safe: interpolates only the constant COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT c.*, cu.name AS customer_name
         FROM (SELECT {COLUMNS} FROM campaigns) c JOIN customers cu ON cu.id = c.customer_id
         WHERE ($1 OR c.customer_id = ANY($2))
           AND ($3::uuid IS NULL OR c.customer_id = $3)
           AND ($4::text IS NULL OR c.state = $4)
           AND ($5::timestamptz IS NULL OR (c.created_at, c.id) < ($5, $6))
         ORDER BY c.created_at DESC, c.id DESC
         LIMIT $7"
    )))
    .bind(filter.customers.0)
    .bind(&filter.customers.1)
    .bind(filter.customer_id)
    .bind(filter.state)
    .bind(before_at)
    .bind(before_id)
    .bind(filter.limit)
    .fetch_all(pool)
    .await
}

pub async fn get(pool: &PgPool, id: Uuid) -> Result<Option<Listed>, sqlx::Error> {
    // SQL-safe: interpolates only the constant COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT c.*, cu.name AS customer_name
         FROM (SELECT {COLUMNS} FROM campaigns WHERE id = $1) c
         JOIN customers cu ON cu.id = c.customer_id"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Windows of `campaigns`, each campaign's in the order given.
pub async fn windows(
    pool: &PgPool,
    campaigns: &[Uuid],
) -> Result<Vec<(Uuid, Window)>, sqlx::Error> {
    // SQL-safe: interpolates only the constant WINDOW_COLUMNS.
    let rows: Vec<WindowWithCampaign> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT campaign_id, {WINDOW_COLUMNS}
         FROM campaign_windows WHERE campaign_id = ANY($1) ORDER BY campaign_id, position"
    )))
    .bind(campaigns)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|w| Some((w.campaign_id, w.window.window()?)))
        .collect())
}

#[derive(sqlx::FromRow)]
struct WindowWithCampaign {
    campaign_id: Uuid,
    #[sqlx(flatten)]
    window: WindowRow,
}

/// Counts per wave of `campaigns`. `failed` counts failed and expired
/// commands, skipped servers and updates whose sources could not be
/// restored, as [`TargetRow::status`].
pub async fn counts(pool: &PgPool, campaigns: &[Uuid]) -> Result<Vec<WaveCounts>, sqlx::Error> {
    // SQL-safe: interpolates only the constant COUNTS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{COUNTS} FROM campaign_targets t {COUNTS_JOINS}
         WHERE t.campaign_id = ANY($1)
         GROUP BY t.campaign_id, t.wave
         ORDER BY t.campaign_id, t.wave"
    )))
    .bind(campaigns)
    .fetch_all(pool)
    .await
}

/// The columns of [`WaveCounts`] over targets `t`, with [`COUNTS_JOINS`].
const COUNTS: &str = "SELECT t.campaign_id, t.wave, count(*) AS total,
     count(*) FILTER (WHERE t.command_id IS NULL AND t.error IS NULL) AS pending,
     count(*) FILTER (WHERE c.state IN ('queued', 'sent', 'running')
                      OR (c.kind = 'major_upgrade' AND c.state = 'succeeded'
                          AND t.error IS NULL AND t.upgraded_at IS NULL)) AS in_progress,
     count(*) FILTER (WHERE c.state = 'succeeded' AND NOT r.failed
                      AND (c.kind <> 'major_upgrade' OR t.upgraded_at IS NOT NULL)) AS succeeded,
     count(*) FILTER (WHERE (t.command_id IS NULL AND t.error IS NOT NULL)
                      OR c.state IN ('failed', 'expired')
                      OR (c.state = 'succeeded' AND r.failed)
                      OR (c.kind = 'major_upgrade' AND c.state = 'succeeded'
                          AND t.error IS NOT NULL AND t.upgraded_at IS NULL)) AS failed,
     count(*) FILTER (WHERE c.state = 'cancelled') AS cancelled,
     count(*) FILTER (WHERE c.state = 'expired') AS expired,
     count(*) FILTER (WHERE t.aside_state = 'waiting') AS set_aside";

const COUNTS_JOINS: &str = "LEFT JOIN commands c ON c.id = t.command_id
     CROSS JOIN LATERAL (
         SELECT COALESCE(bool_or(state IN ('failed', 'expired', 'cancelled')), false) AS failed
         FROM commands WHERE id = t.restore_command_id
     ) r";

/// When the first batch of each of `campaigns`' current run was queued;
/// campaigns that queued none are left out.
pub async fn first_batches(
    pool: &PgPool,
    campaigns: &[Uuid],
) -> Result<Vec<(Uuid, Timestamp)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT campaign_id, min(started_at) FROM campaign_waves
         WHERE campaign_id = ANY($1) AND started_at IS NOT NULL
         GROUP BY campaign_id",
    )
    .bind(campaigns)
    .fetch_all(pool)
    .await
}

pub async fn waves(pool: &PgPool, campaign: Uuid) -> Result<Vec<WaveRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT position, started_at, finished_at FROM campaign_waves
         WHERE campaign_id = $1 ORDER BY position",
    )
    .bind(campaign)
    .fetch_all(pool)
    .await
}

/// The campaign's servers by wave and hostname.
pub async fn targets(pool: &PgPool, campaign: Uuid) -> Result<Vec<TargetRow>, sqlx::Error> {
    // SQL-safe: interpolates only the constant TARGETS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{TARGETS} FROM campaign_targets t {TARGETS_JOINS}
         WHERE t.campaign_id = $1
         ORDER BY t.wave, s.hostname, s.peer_id"
    )))
    .bind(campaign)
    .fetch_all(pool)
    .await
}

/// The columns of [`TargetRow`] over targets `t`, with [`TARGETS_JOINS`].
const TARGETS: &str = "SELECT t.wave, t.server_id, s.peer_id, s.hostname, s.site_id, t.command_id,
     c.state AS command_state, c.exit_code,
     COALESCE(t.error, c.error,
              CASE WHEN r.state IN ('failed', 'expired', 'cancelled')
                   THEN 'restoring sources ' || r.state
                        || COALESCE(': ' || r.error, '') END) AS error,
     c.finished_at, t.sources_command_id, t.restore_command_id,
     r.state AS restore_state, t.snapshot_command_id,
     COALESCE(c.kind = 'major_upgrade', false) AS major_upgrade,
     (SELECT m.report -> 'progress' ->> 'phase' FROM server_major_upgrades m
      WHERE m.server_id = t.server_id
        AND m.report -> 'progress' ->> 'command_id' = t.command_id::text) AS upgrade_phase,
     t.vm_snapshot_state, t.upgraded_at, t.aside_state";

const TARGETS_JOINS: &str = "JOIN servers s ON s.id = t.server_id
     LEFT JOIN commands c ON c.id = t.command_id
     LEFT JOIN commands r ON r.id = t.restore_command_id";

/// A past run of a campaign (ADR-0173).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RunRow {
    pub number: i32,
    pub state: CampaignState,
    pub error: Option<String>,
    pub started_at: Option<Timestamp>,
    pub finished_at: Timestamp,
    pub settings: sqlx::types::Json<RunSettings>,
}

/// The past runs of `campaign`, newest first.
pub async fn runs(pool: &PgPool, campaign: Uuid) -> Result<Vec<RunRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT number, state, error, started_at, finished_at, settings
         FROM campaign_runs WHERE campaign_id = $1 ORDER BY number DESC",
    )
    .bind(campaign)
    .fetch_all(pool)
    .await
}

/// How many past runs each of `campaigns` has.
pub async fn run_counts(
    pool: &PgPool,
    campaigns: &[Uuid],
) -> Result<Vec<(Uuid, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT campaign_id, count(*) FROM campaign_runs
         WHERE campaign_id = ANY($1) GROUP BY campaign_id",
    )
    .bind(campaigns)
    .fetch_all(pool)
    .await
}

/// The batches, counts and servers of the past run `run` of `campaign`,
/// as [`waves`], [`counts`] and [`targets`] read the current one.
pub async fn run_detail(
    pool: &PgPool,
    campaign: Uuid,
    run: i32,
) -> Result<(Vec<WaveRow>, Vec<WaveCounts>, Vec<TargetRow>), sqlx::Error> {
    let waves = sqlx::query_as(
        "SELECT position, started_at, finished_at FROM campaign_run_waves
         WHERE campaign_id = $1 AND run = $2 ORDER BY position",
    )
    .bind(campaign)
    .bind(run)
    .fetch_all(pool)
    .await?;
    // SQL-safe: interpolates only the constant COUNTS and TARGETS.
    let counts = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{COUNTS} FROM campaign_run_targets t {COUNTS_JOINS}
         WHERE t.campaign_id = $1 AND t.run = $2
         GROUP BY t.campaign_id, t.wave ORDER BY t.wave"
    )))
    .bind(campaign)
    .bind(run)
    .fetch_all(pool)
    .await?;
    // SQL-safe: interpolates only the constant TARGETS.
    let targets = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{TARGETS} FROM campaign_run_targets t {TARGETS_JOINS}
         WHERE t.campaign_id = $1 AND t.run = $2
         ORDER BY t.wave, s.hostname, s.peer_id"
    )))
    .bind(campaign)
    .bind(run)
    .fetch_all(pool)
    .await?;
    Ok((waves, counts, targets))
}

/// Pinned snapshots of `campaigns`, each campaign's by mirror name.
pub async fn pins(
    pool: &PgPool,
    campaigns: &[Uuid],
) -> Result<Vec<(Uuid, PinnedMirror)>, sqlx::Error> {
    let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT campaign_id, mirror_name, snapshot_name FROM campaign_snapshots
         WHERE campaign_id = ANY($1)
         ORDER BY campaign_id, mirror_name",
    )
    .bind(campaigns)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, snapshot)| (id, PinnedMirror { name, snapshot }))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_status_prefers_the_command() {
        let mut row = TargetRow {
            wave: 0,
            server_id: Uuid::nil(),
            peer_id: "agent-1".into(),
            hostname: "web-1".into(),
            site_id: Uuid::nil(),
            command_id: None,
            command_state: None,
            exit_code: None,
            error: None,
            finished_at: None,
            sources_command_id: None,
            restore_command_id: None,
            restore_state: None,
            snapshot_command_id: None,
            major_upgrade: false,
            upgrade_phase: None,
            vm_snapshot_state: None,
            upgraded_at: None,
            aside_state: None,
        };
        assert_eq!(row.status(), "pending");
        // Set aside, never reached: until a command reaches it (ADR-0200).
        row.aside_state = Some("waiting".into());
        assert_eq!(row.status(), "set_aside");
        row.command_state = Some(CommandState::Queued);
        assert_eq!(row.status(), "set_aside");
        row.command_state = Some(CommandState::Sent);
        assert_eq!(row.status(), "sent");
        row.command_state = None;
        row.aside_state = Some("given_up".into());
        assert_eq!(row.status(), "pending");
        row.aside_state = None;
        row.error = Some("server revoked".into());
        assert_eq!(row.status(), "skipped");
        row.command_state = Some(CommandState::Failed);
        assert_eq!(row.status(), "failed");
        row.command_state = Some(CommandState::Succeeded);
        row.restore_state = Some(CommandState::Running);
        assert_eq!(row.status(), "succeeded");
        row.restore_state = Some(CommandState::Expired);
        assert_eq!(row.status(), "failed");
    }

    #[test]
    fn a_major_upgrade_is_upgrading_until_done() {
        let mut row = TargetRow {
            wave: 0,
            server_id: Uuid::nil(),
            peer_id: "agent-1".into(),
            hostname: "web-1".into(),
            site_id: Uuid::nil(),
            command_id: Some(Uuid::nil()),
            command_state: Some(CommandState::Succeeded),
            exit_code: Some(0),
            error: None,
            finished_at: None,
            sources_command_id: None,
            restore_command_id: None,
            restore_state: None,
            snapshot_command_id: None,
            major_upgrade: true,
            upgrade_phase: Some("rebooting".into()),
            vm_snapshot_state: None,
            upgraded_at: None,
            aside_state: None,
        };
        assert_eq!(row.status(), "upgrading");
        row.upgraded_at = Some(Timestamp::now());
        assert_eq!(row.status(), "succeeded");
        row.upgraded_at = None;
        row.error = Some("checks not back: cpu".into());
        assert_eq!(row.status(), "failed");
    }
}
