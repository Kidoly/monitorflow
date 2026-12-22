//! The central server installing new releases by itself, every day at a time
//! a global administrator chose (ADR-0246). At that time it asks the release
//! source for the latest release of the server's channel, verified as "Check
//! for updates" does, and asks the updater for it as "Update to" does.
//!
//! Every central server runs this, but only the one that shares a volume
//! with an updater does anything: the leader may be one without.

use std::future::Future;
use std::time::Duration;

use jiff::tz::TimeZone;
use jiff::{SignedDuration, ToSpan};
use monitorflow_common::release::Version;
use monitorflow_common::server_update as update;
use monitorflow_common::server_update::channel::fetch_channel;
use monitorflow_common::time::{time_zone, Time, Timestamp};
use sqlx::PgPool;
use tokio::time::sleep;

use crate::api::server_update::{read_state, request_update, Requester, ServerUpdateSettings};
use crate::api::ApiError;
use crate::notify::on_call::local_instant;
use crate::release_check::{self, running_version};
use crate::{edition, server_history};

/// Who asked, in the history, the updater's status and the audit log.
pub const REQUESTED_BY: &str = "automatic-update";
/// Time between two looks at the clock.
pub const POLL: Duration = Duration::from_secs(60);
/// How long after the chosen time an update may still start: a server that
/// was off, or could not reach the source, does not update at midday.
const WINDOW: SignedDuration = SignedDuration::from_hours(1);
/// Time before trying again within [`WINDOW`].
const RETRY: Duration = Duration::from_secs(5 * 60);

/// The one row of `server_auto_update`.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Schedule {
    pub enabled: bool,
    pub start_time: Time,
    pub time_zone: String,
    pub updated_at: Timestamp,
    pub last_run_at: Option<Timestamp>,
}

impl Schedule {
    /// The chosen time on the days around `now`, in order. A time that
    /// daylight saving skips is moved after the gap.
    fn starts(&self, now: Timestamp) -> Vec<Timestamp> {
        let zone = time_zone(&self.time_zone).unwrap_or(TimeZone::UTC);
        let today = now.in_zone(&zone).date();
        (-1..=2)
            .filter_map(|day| {
                let date = today.checked_add(day.days()).ok()?;
                Some(local_instant(
                    &zone,
                    date.to_datetime(self.start_time.into()),
                ))
            })
            .collect()
    }

    /// The next time it looks for a release; `None` while off.
    pub fn next_at(&self, now: Timestamp) -> Option<Timestamp> {
        self.enabled
            .then(|| self.starts(now).into_iter().find(|start| *start > now))
            .flatten()
    }

    /// The start of today's window when it is open and not done with.
    fn due(&self, now: Timestamp) -> Option<Timestamp> {
        if !self.enabled {
            return None;
        }
        self.starts(now).into_iter().find(|start| {
            *start <= now
                && now < start.saturating_add(WINDOW)
                && self.updated_at <= *start
                && self.last_run_at.is_none_or(|last| last < *start)
        })
    }
}

pub async fn load(pool: &PgPool) -> Result<Schedule, sqlx::Error> {
    sqlx::query_as(
        "SELECT enabled, start_time, time_zone, updated_at, last_run_at FROM server_auto_update",
    )
    .fetch_one(pool)
    .await
}

/// Saves the choice within the caller's transaction.
pub async fn save(
    db: impl sqlx::PgExecutor<'_>,
    enabled: bool,
    start_time: Time,
    time_zone: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE server_auto_update
         SET enabled = $1, start_time = $2, time_zone = $3, updated_at = now()",
    )
    .bind(enabled)
    .bind(start_time)
    .bind(time_zone)
    .execute(db)
    .await?;
    Ok(())
}

/// Closes the window that started at `start`; false when it already was, or
/// when the setting changed meanwhile.
async fn close(pool: &PgPool, start: Timestamp, now: Timestamp) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE server_auto_update SET last_run_at = $2
         WHERE enabled AND updated_at <= $1 AND (last_run_at IS NULL OR last_run_at < $1)",
    )
    .bind(start)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// What one look did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Off, or not the time.
    Idle,
    /// The updater was asked for this version.
    Requested(Version),
    /// Nothing newer to install.
    UpToDate,
    /// This version was already undone once: a person decides.
    RolledBackBefore(Version),
    /// Could not do it now; worth trying again within the window.
    Retry(String),
}

/// One look at the clock and, when it is time, at the release source.
pub async fn tick(
    pool: &PgPool,
    settings: &ServerUpdateSettings,
    running: &Version,
    now: Timestamp,
) -> Result<Outcome, ApiError> {
    if settings.dir.is_none() {
        return Ok(Outcome::Idle);
    }
    let Some(start) = load(pool).await?.due(now) else {
        return Ok(Outcome::Idle);
    };
    let channel = edition::update_channel(pool).await?;
    let candidate =
        match fetch_channel(&settings.client, &settings.source, &settings.keys, channel).await {
            Ok(candidate) => candidate,
            Err(error) => return Ok(Outcome::Retry(error.to_string())),
        };
    let version = candidate.release.version;
    let notes = update::release_notes_url(&settings.source, &version);
    release_check::record(pool, &version, notes.as_deref(), running).await?;
    if version <= *running {
        close(pool, start, now).await?;
        return Ok(Outcome::UpToDate);
    }
    // The updater's last run may not be in the history yet.
    let (status, _) = read_state(settings.dir.clone()).await?;
    if let Some(run) = status.and_then(|s| s.update) {
        server_history::record(pool, &run).await?;
    }
    if server_history::rolled_back(pool, &version.to_string()).await? {
        close(pool, start, now).await?;
        return Ok(Outcome::RolledBackBefore(version));
    }
    if let Err(error) = settings.ready_to_update().await {
        return match error {
            ApiError::Conflict(why) => Ok(Outcome::Retry(why)),
            error => Err(error),
        };
    }
    // Closed first: a request that fails halfway is not sent twice.
    if !close(pool, start, now).await? {
        return Ok(Outcome::Idle);
    }
    request_update(pool, settings, running, &version, Requester::Automatic).await?;
    Ok(Outcome::Requested(version))
}

/// Looks every [`POLL`] until `stop` resolves.
pub async fn run(pool: PgPool, settings: ServerUpdateSettings, stop: impl Future<Output = ()>) {
    tokio::pin!(stop);
    let running = running_version();
    let mut wait = POLL;
    loop {
        tokio::select! {
            _ = &mut stop => return,
            _ = sleep(wait) => {}
        }
        wait = POLL;
        match tick(&pool, &settings, &running, Timestamp::now()).await {
            Ok(Outcome::Idle | Outcome::Requested(_)) => {}
            Ok(Outcome::UpToDate) => tracing::info!("automatic server update: nothing newer"),
            Ok(Outcome::RolledBackBefore(version)) => tracing::warn!(
                %version,
                "automatic server update skipped: this version was rolled back before"
            ),
            Ok(Outcome::Retry(reason)) => {
                tracing::warn!(%reason, "automatic server update could not start; trying again");
                wait = RETRY;
            }
            Err(error) => {
                tracing::error!(?error, "automatic server update failed");
                wait = RETRY;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn schedule(time: &str, zone: &str) -> Schedule {
        Schedule {
            enabled: true,
            start_time: jiff::civil::Time::strptime("%H:%M", time).unwrap().into(),
            time_zone: zone.into(),
            updated_at: at("2026-01-01T00:00:00Z"),
            last_run_at: None,
        }
    }

    #[test]
    fn it_is_due_for_an_hour_from_the_local_time() {
        let s = schedule("03:00", "Europe/Paris");
        let start = at("2026-12-10T02:00:00Z");
        assert_eq!(s.due(at("2026-12-10T01:59:59Z")), None);
        assert_eq!(s.due(start), Some(start));
        assert_eq!(s.due(at("2026-12-10T02:59:59Z")), Some(start));
        assert_eq!(s.due(at("2026-12-10T03:00:00Z")), None);
        // Summer time: the same local hour.
        assert_eq!(
            s.due(at("2026-07-10T01:30:00Z")),
            Some(at("2026-07-10T01:00:00Z"))
        );
    }

    #[test]
    fn a_window_may_cross_midnight() {
        let s = schedule("23:30", "UTC");
        assert_eq!(
            s.due(at("2026-12-10T00:10:00Z")),
            Some(at("2026-12-09T23:30:00Z"))
        );
    }

    #[test]
    fn once_a_day_and_never_right_after_a_change() {
        let now = at("2026-12-10T03:10:00Z");
        let mut s = schedule("03:00", "UTC");
        s.last_run_at = Some(at("2026-12-09T03:01:00Z"));
        assert!(s.due(now).is_some());
        s.last_run_at = Some(at("2026-12-10T03:01:00Z"));
        assert_eq!(s.due(now), None);
        s.last_run_at = None;
        s.updated_at = at("2026-12-10T03:05:00Z");
        assert_eq!(s.due(now), None, "chosen at 03:05: from tomorrow");
        s.updated_at = at("2026-01-01T00:00:00Z");
        s.enabled = false;
        assert_eq!((s.due(now), s.next_at(now)), (None, None));
    }

    #[test]
    fn the_next_time_is_today_or_tomorrow() {
        let s = schedule("03:00", "UTC");
        assert_eq!(
            s.next_at(at("2026-12-10T02:00:00Z")),
            Some(at("2026-12-10T03:00:00Z"))
        );
        assert_eq!(
            s.next_at(at("2026-12-10T03:00:00Z")),
            Some(at("2026-12-11T03:00:00Z"))
        );
        // 02:30 does not exist in Paris on 28 March 2027: 03:30 then.
        assert_eq!(
            schedule("02:30", "Europe/Paris").next_at(at("2027-03-28T00:00:00Z")),
            Some(at("2027-03-28T01:30:00Z"))
        );
    }
}
