//! Servers a campaign's commands never reached (ADR-0200): with
//! `retry_offline`, a server whose every command of the run expired before
//! it was delivered is set aside rather than counted as failed. Its batch
//! goes on without it, and it gets a new command at each window that
//! opens until the run ends; once one more window than the first did not
//! reach it either, it is given up, shown as not received, and the
//! campaign ends without counting it against its threshold.

use sqlx::PgConnection;
use uuid::Uuid;

use super::store::CampaignRow;

/// What the last attempt of one set-aside or fresh server came to.
#[derive(Debug, sqlx::FromRow)]
struct Attempt {
    server_id: Uuid,
    /// Set aside, waiting for another window.
    waiting: bool,
    /// Set aside once already, in some window.
    aside: bool,
    /// The attempt was queued in the window it was set aside in, and the
    /// campaign has windows.
    same_window: bool,
    /// Some command of the attempt was delivered.
    reached: bool,
    /// Every command of the attempt expired before it was delivered.
    unreached: bool,
}

/// What [`judge`] does with a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Leave it as it is.
    Keep,
    /// A set-aside server reached at last: an ordinary target again.
    Reached,
    /// Offline for its first window: set aside, its commands cleared so it
    /// gets new ones at the next window.
    SetAside,
    /// Still offline in the window it was set aside in: tried again there.
    Again,
    /// Offline for one more window: given up.
    GiveUp,
}

/// What to do with a server whose last attempt came to `reached` or
/// `unreached` (neither: still under way). `same_window`: that attempt was
/// queued in the window it was set aside in; without windows, one more try
/// is the one more window.
pub(super) fn judge(
    waiting: bool,
    aside: bool,
    reached: bool,
    unreached: bool,
    same_window: bool,
) -> Verdict {
    match (waiting, reached, unreached) {
        (true, true, _) => Verdict::Reached,
        (false, _, true) if !aside => Verdict::SetAside,
        (true, _, true) if same_window => Verdict::Again,
        (true, _, true) => Verdict::GiveUp,
        _ => Verdict::Keep,
    }
}

/// Sets aside, tries again, gives up or takes back the servers of
/// `campaign` as [`judge`] says. A server that failed otherwise, whose
/// package sources are being put back, or that was given up, is left as
/// it is.
pub(super) async fn set_aside(
    conn: &mut PgConnection,
    campaign: &CampaignRow,
) -> Result<(), sqlx::Error> {
    let attempts: Vec<Attempt> = sqlx::query_as(
        "SELECT t.server_id, COALESCE(t.aside_state = 'waiting', false) AS waiting,
             t.aside_window IS NOT NULL AS aside,
             COALESCE(t.aside_window <> 'infinity'
                      AND campaign_window_end(t.campaign_id, a.issued_at) = t.aside_window, false)
                 AS same_window,
             a.reached, a.unreached
         FROM campaign_targets t
         CROSS JOIN LATERAL (
             SELECT COALESCE(bool_or(c.sent_at IS NOT NULL), false) AS reached,
                    COALESCE(bool_and(c.state = 'expired' AND c.sent_at IS NULL), false) AS unreached,
                    min(c.issued_at) AS issued_at
             FROM commands c
             WHERE c.id IN (t.command_id, t.sources_command_id, t.snapshot_command_id)
         ) a
         WHERE t.campaign_id = $1 AND t.error IS NULL AND t.restore_command_id IS NULL
           AND a.issued_at IS NOT NULL
           AND (t.aside_state IS NULL OR t.aside_state = 'waiting')",
    )
    .bind(campaign.id)
    .fetch_all(&mut *conn)
    .await?;
    let mut by_verdict: [(Verdict, Vec<Uuid>); 4] = [
        (Verdict::Reached, Vec::new()),
        (Verdict::SetAside, Vec::new()),
        (Verdict::Again, Vec::new()),
        (Verdict::GiveUp, Vec::new()),
    ];
    for a in attempts {
        let verdict = judge(a.waiting, a.aside, a.reached, a.unreached, a.same_window);
        if let Some(entry) = by_verdict.iter_mut().find(|(v, _)| *v == verdict) {
            entry.1.push(a.server_id);
        }
    }
    for (verdict, servers) in by_verdict {
        if servers.is_empty() {
            continue;
        }
        let update = match verdict {
            Verdict::Reached => "UPDATE campaign_targets SET aside_state = NULL
                 WHERE campaign_id = $1 AND server_id = ANY($2)",
            // The window its first command was queued in (each SET reads
            // the row as it was), or none without windows.
            Verdict::SetAside => "UPDATE campaign_targets t
                 SET aside_state = 'waiting',
                     aside_window = COALESCE(
                         (SELECT campaign_window_end(t.campaign_id, min(c.issued_at)) FROM commands c
                          WHERE c.id IN (t.command_id, t.sources_command_id, t.snapshot_command_id)),
                         'infinity'),
                     command_id = NULL, sources_command_id = NULL, snapshot_command_id = NULL
                 WHERE t.campaign_id = $1 AND t.server_id = ANY($2)",
            Verdict::Again => "UPDATE campaign_targets
                 SET command_id = NULL, sources_command_id = NULL, snapshot_command_id = NULL
                 WHERE campaign_id = $1 AND server_id = ANY($2)",
            Verdict::GiveUp => "UPDATE campaign_targets SET aside_state = 'given_up'
                 WHERE campaign_id = $1 AND server_id = ANY($2)",
            Verdict::Keep => continue,
        };
        sqlx::query(update)
            .bind(campaign.id)
            .bind(&servers)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// The batches up to `current` with servers set aside waiting for a new
/// command, to queue again.
pub(super) async fn waiting_waves(
    conn: &mut PgConnection,
    campaign: Uuid,
    current: i32,
) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT wave FROM campaign_targets
         WHERE campaign_id = $1 AND aside_state = 'waiting' AND wave <= $2
           AND command_id IS NULL AND sources_command_id IS NULL AND snapshot_command_id IS NULL
           AND error IS NULL
         ORDER BY wave",
    )
    .bind(campaign)
    .bind(current)
    .fetch_all(conn)
    .await
}

/// Whether the run must wait for servers set aside: one still waiting, or
/// one reached at last whose command has not ended.
pub(super) async fn pending(conn: &mut PgConnection, campaign: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM campaign_targets t LEFT JOIN commands c ON c.id = t.command_id
             WHERE t.campaign_id = $1
               AND (t.aside_state = 'waiting'
                    OR (t.aside_window IS NOT NULL AND t.aside_state IS NULL
                        AND (t.command_id IS NULL OR c.state IN ('queued', 'sent', 'running')))))",
    )
    .bind(campaign)
    .fetch_one(conn)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_never_reached_is_set_aside_then_tried_until_one_more_window() {
        // Its first window: set aside.
        assert_eq!(judge(false, false, false, true, false), Verdict::SetAside);
        // Still in that window (a command shorter than it): again.
        assert_eq!(judge(true, true, false, true, true), Verdict::Again);
        // The next window did not reach it either, or there are no windows: given up.
        assert_eq!(judge(true, true, false, true, false), Verdict::GiveUp);
        // Reached at last: an ordinary server again.
        assert_eq!(judge(true, true, true, false, false), Verdict::Reached);
        // Under way, a failure of a server it reached, or once reached: as it is.
        assert_eq!(judge(true, true, false, false, false), Verdict::Keep);
        assert_eq!(judge(false, false, true, false, false), Verdict::Keep);
        assert_eq!(judge(false, true, false, true, false), Verdict::Keep);
    }
}
