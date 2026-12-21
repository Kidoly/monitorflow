//! Tags put on servers by rules (ADR-0240).
//!
//! A rule matches a server when every condition it sets holds; a tag is on
//! every server one of its rules matches, among its customer's servers for
//! a customer's tag. [`evaluate`] works this out for some tags, some
//! servers or everything in one statement and writes the difference to
//! `server_tags.by_rule`; [`run`] calls it on the leading central server
//! for the servers that changed, and for the whole fleet every hour.

use std::collections::HashMap;
use std::future::Future;
use std::time::Duration;

use monitorflow_common::time::Timestamp;
use sqlx::{PgConnection, PgExecutor, PgPool};
use tokio::time::{interval, MissedTickBehavior};
use uuid::Uuid;

/// How often the servers that changed are looked at.
pub const POLL: Duration = Duration::from_secs(60);
/// How often the whole fleet is, for anything the times of
/// [`changed_since`] miss.
pub const FULL_EVERY: Duration = Duration::from_secs(3600);

/// The systems a rule may name: `linux` is any Linux family.
pub const SYSTEMS: [&str; 5] = ["linux", "debian", "rhel", "windows", "device"];
/// Most rules of one tag.
pub const MAX_RULES: usize = 20;
/// Longest pattern of a rule.
pub const MAX_PATTERN: usize = 256;

/// Whether the rule `r` matches the server `c`, a row of `servers`, in
/// SQL. Patterns take `*` and `?` and ignore case; a service matches with
/// or without its `.service` suffix, a Windows service by its name or its
/// display name (ADR-0231).
pub const RULE_MATCHES: &str = "
    c.revoked_at IS NULL
    AND (r.system IS NULL OR c.os_family = r.system
         OR (r.system = 'linux' AND c.os_family IN ('debian', 'rhel', 'linux')))
    AND (r.version IS NULL OR c.os_version ILIKE tag_pattern(r.version))
    AND (r.site_id IS NULL OR c.site_id = r.site_id)
    AND (r.hostname IS NULL OR c.hostname ILIKE tag_pattern(r.hostname))
    AND (r.software IS NULL
         OR EXISTS (SELECT 1 FROM server_packages p
                    WHERE p.server_id = c.id AND p.name ILIKE tag_pattern(r.software))
         OR EXISTS (SELECT 1 FROM server_third_party_packages p
                    WHERE p.server_id = c.id
                      AND (p.package_id ILIKE tag_pattern(r.software)
                           OR p.name ILIKE tag_pattern(r.software)))
         OR EXISTS (SELECT 1 FROM server_inventory_items i
                    WHERE i.server_id = c.id AND i.kind = 'software'
                      AND i.key ILIKE tag_pattern(r.software)))
    AND (r.service IS NULL
         OR EXISTS (SELECT 1 FROM server_inventory_items i
                    WHERE i.server_id = c.id AND i.kind = 'service'
                      AND (i.key ILIKE tag_pattern(r.service)
                           OR i.key ILIKE (tag_pattern(r.service) || '.service')))
         OR EXISTS (SELECT 1 FROM server_discovery d,
                         jsonb_array_elements_text(d.report -> 'services') AS u(name)
                    WHERE d.server_id = c.id
                      AND (u.name ILIKE tag_pattern(r.service)
                           OR u.name ILIKE (tag_pattern(r.service) || '.service')))
         OR EXISTS (SELECT 1 FROM server_discovery d,
                         jsonb_to_recordset(d.report -> 'windows_services')
                             AS w(name text, display_name text)
                    WHERE d.server_id = c.id
                      AND (w.name ILIKE tag_pattern(r.service)
                           OR w.display_name ILIKE tag_pattern(r.service))))";

/// What follows the tag `id` and so keeps it (ADR-0240), by kind and
/// name: removing the tag is refused while any does.
pub async fn followers(db: impl PgExecutor<'_>, id: Uuid) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT 'automation rule \"' || name || '\"' FROM automation_rules WHERE tag_id = $1
         UNION ALL
         SELECT 'campaign \"' || name || '\"' FROM campaigns WHERE tag_id = $1
         UNION ALL
         SELECT 'notification channel \"' || coalesce(nullif(settings ->> 'name', ''), kind)
                || '\"' FROM notification_channels WHERE tag_id = $1
         UNION ALL
         SELECT frequency || ' report schedule' FROM report_schedules WHERE tag_id = $1
         UNION ALL
         SELECT 'silence \"' || reason || '\"' FROM silences
         WHERE tag_id = $1 AND ended_at IS NULL AND ends_at > now()
         ORDER BY 1",
    )
    .bind(id)
    .fetch_all(db)
    .await
}

/// The rank of each of a server's tags, `(id, priority, name)`, for the
/// layer of their checks and thresholds (ADR-0240): 0 for the weakest. A
/// higher rank is applied later and wins, so of two tags that set the same
/// value, the higher priority wins, then the first name in alphabetical
/// order, without case.
pub fn ranks<'a>(tags: impl IntoIterator<Item = (Uuid, i16, &'a str)>) -> HashMap<Uuid, u32> {
    let mut tags: Vec<(Uuid, i16, String)> = tags
        .into_iter()
        .map(|(id, priority, name)| (id, priority, name.to_lowercase()))
        .collect();
    tags.sort_by(|a, b| (a.1, &b.2, b.0).cmp(&(b.1, &a.2, a.0)));
    tags.dedup_by_key(|t| t.0);
    tags.into_iter()
        .zip(0..)
        .map(|(t, rank)| (t.0, rank))
        .collect()
}

/// What [`evaluate`] looks at.
#[derive(Debug, Clone, Copy)]
pub enum Scope<'a> {
    /// Every tag on every server.
    Everything,
    /// These tags, on every server.
    Tags(&'a [Uuid]),
    /// Every tag, on these servers.
    Servers(&'a [Uuid]),
}

/// How many placements by rule [`evaluate`] added and took away.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Changed {
    pub added: u64,
    pub removed: u64,
}

impl Changed {
    pub fn any(&self) -> bool {
        self.added > 0 || self.removed > 0
    }
}

/// Works out which servers the rules of `scope` put tags on and writes the
/// difference: `by_rule` set where a rule matches, cleared where none does
/// any more, the row gone when nothing else keeps it. Safe to run twice at
/// once: both write the same answer.
pub async fn evaluate(db: &mut PgConnection, scope: Scope<'_>) -> Result<Changed, sqlx::Error> {
    let (tags, servers): (Option<&[Uuid]>, Option<&[Uuid]>) = match scope {
        Scope::Everything => (None, None),
        Scope::Tags(tags) => (Some(tags), None),
        Scope::Servers(servers) => (None, Some(servers)),
    };
    // SQL-safe: interpolates only the constant RULE_MATCHES.
    let (added, removed): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "WITH matched AS (
             SELECT DISTINCT c.id AS server_id, r.tag_id
             FROM tag_rules r
             JOIN tags t ON t.id = r.tag_id
             JOIN servers c ON $2::uuid[] IS NULL OR c.id = ANY($2)
             JOIN sites si ON si.id = c.site_id
             WHERE ($1::uuid[] IS NULL OR r.tag_id = ANY($1))
               AND (t.customer_id IS NULL OR t.customer_id = si.customer_id)
               AND {RULE_MATCHES}
         ),
         stale AS (
             SELECT st.server_id, st.tag_id, st.by_hand FROM server_tags st
             WHERE st.by_rule
               AND ($1::uuid[] IS NULL OR st.tag_id = ANY($1))
               AND ($2::uuid[] IS NULL OR st.server_id = ANY($2))
               AND NOT EXISTS (SELECT 1 FROM matched m
                               WHERE m.server_id = st.server_id AND m.tag_id = st.tag_id)
         ),
         added AS (
             INSERT INTO server_tags (server_id, tag_id, by_rule)
             SELECT server_id, tag_id, true FROM matched
             ON CONFLICT (server_id, tag_id) DO UPDATE SET by_rule = true
                 WHERE NOT server_tags.by_rule
             RETURNING 1
         ),
         gone AS (
             DELETE FROM server_tags st USING stale
             WHERE st.server_id = stale.server_id AND st.tag_id = stale.tag_id
               AND NOT stale.by_hand
             RETURNING 1
         ),
         kept AS (
             UPDATE server_tags st SET by_rule = false FROM stale
             WHERE st.server_id = stale.server_id AND st.tag_id = stale.tag_id
               AND stale.by_hand
             RETURNING 1
         )
         SELECT (SELECT count(*) FROM added),
                (SELECT count(*) FROM gone) + (SELECT count(*) FROM kept)"
    )))
    .bind(tags)
    .bind(servers)
    .fetch_one(&mut *db)
    .await?;
    Ok(Changed {
        added: u64::try_from(added).unwrap_or(0),
        removed: u64::try_from(removed).unwrap_or(0),
    })
}

/// The servers that arrived, whose name, system, version or site changed,
/// or whose packages, inventory or discovery changed after `since`. Not
/// `last_seen_at`: it moves every minute for every connected agent.
pub async fn changed_since(
    db: &mut PgConnection,
    since: Timestamp,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT s.id FROM servers s
         LEFT JOIN server_inventories i ON i.server_id = s.id
         LEFT JOIN server_discovery d ON d.server_id = s.id
         WHERE s.revoked_at IS NULL
           AND GREATEST(s.created_at, s.facts_changed_at, s.packages_reported_at,
                        i.changed_at, d.reported_at) > $1",
    )
    .bind(since)
    .fetch_all(&mut *db)
    .await
}

/// One pass: the servers that changed since `since`, or everything
/// without it. Returns the database's time when the pass started, for the
/// next one, so the clocks of central servers never matter.
async fn pass(pool: &PgPool, since: Option<Timestamp>) -> Result<Timestamp, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let started: Timestamp = sqlx::query_scalar("SELECT now()")
        .fetch_one(&mut *tx)
        .await?;
    let changed = match since {
        None => evaluate(&mut tx, Scope::Everything).await?,
        Some(since) => {
            let servers = changed_since(&mut tx, since).await?;
            if servers.is_empty() {
                return Ok(started);
            }
            evaluate(&mut tx, Scope::Servers(&servers)).await?
        }
    };
    tx.commit().await?;
    if changed.any() {
        tracing::info!(
            added = changed.added,
            removed = changed.removed,
            "tags put on and taken off servers by their rules"
        );
    }
    Ok(started)
}

/// Keeps tags by rule up to date until `until`: the whole fleet first and
/// every [`FULL_EVERY`], the servers that changed every [`POLL`].
pub async fn run(pool: PgPool, until: impl Future<Output = ()>) {
    tokio::pin!(until);
    let mut tick = interval(POLL);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let full_every = u32::try_from(FULL_EVERY.as_secs() / POLL.as_secs()).unwrap_or(60);
    let mut since: Option<Timestamp> = None;
    let mut passes = 0u32;
    loop {
        tokio::select! {
            () = &mut until => return,
            _ = tick.tick() => {}
        }
        let full = passes.is_multiple_of(full_every);
        match pass(&pool, if full { None } else { since }).await {
            Ok(started) => {
                since = Some(started);
                passes = passes.wrapping_add(1);
            }
            Err(error) => {
                tracing::warn!(%error, "could not apply the rules of tags; will retry")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_higher_priority_then_the_first_name_ranks_higher() {
        let id = Uuid::from_u128;
        let ranks = ranks([
            (id(1), 50, "web"),
            (id(2), 70, "databases"),
            (id(3), 50, "Linux"),
            (id(4), 0, "all"),
            (id(1), 50, "web"),
        ]);
        assert_eq!(ranks.len(), 4);
        // all (0) < web (50) < Linux (50, first by name) < databases (70).
        assert_eq!(
            [ranks[&id(4)], ranks[&id(1)], ranks[&id(3)], ranks[&id(2)]],
            [0, 1, 2, 3]
        );
    }
}
