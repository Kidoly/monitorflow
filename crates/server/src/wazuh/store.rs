//! Wazuh's agents and their servers in the database (ADR-0247).

use std::collections::{BTreeMap, HashMap};

use monitorflow_common::time::Timestamp;
use serde_json::{json, Value};
use sqlx::PgConnection;
use uuid::Uuid;

use super::client;
use super::matching::{self, Link, State};
use super::security::{parse_time, Alerts, Vulnerabilities};

/// Why an incident about Wazuh resolved without a measurement, in the
/// `reason` of its event.
pub const NOT_WATCHED: &str = "no_longer_watched";

/// The metrics written about a server; the first one is from the server
/// API, the others from the indexer.
pub const METRICS: [&str; 3] = [
    "monitorflow_wazuh_agent_connected",
    "monitorflow_wazuh_alerts",
    "monitorflow_wazuh_vulnerabilities",
];

/// Writes the agents Wazuh lists and deletes the others. An ID reused by
/// another machine begins anew.
pub async fn write_agents(
    db: &mut PgConnection,
    agents: &[client::Agent],
) -> Result<(), sqlx::Error> {
    let rows: Vec<Value> = agents
        .iter()
        .map(|a| {
            let addresses: Vec<String> = [&a.ip, &a.register_ip]
                .into_iter()
                .flatten()
                .filter_map(|ip| matching::telling(ip))
                .map(|ip| ip.to_string())
                .collect();
            json!({
                "agent_id": a.id,
                "name": client::one_line(&a.name, 300),
                "addresses": addresses,
                "status": client::one_line(&a.status, 40),
                "version": a.version.as_deref()
                    .map(|v| client::one_line(v.trim_start_matches("Wazuh ").trim_start_matches('v'), 40)),
                "platform": a.os.platform.as_deref().map(|p| client::one_line(p, 100)),
                "groups": a.group.iter().take(50).map(|g| client::one_line(g, 200)).collect::<Vec<_>>(),
                "last_keep_alive": a.last_keep_alive.as_deref().and_then(parse_time),
            })
        })
        .collect();
    sqlx::query(
        "WITH listed AS (
             SELECT DISTINCT ON (x.agent_id) x.*
             FROM jsonb_to_recordset($1) AS x(agent_id text, name text, addresses jsonb,
                 status text, version text, platform text, groups jsonb, last_keep_alive timestamptz)
         ), gone AS (
             DELETE FROM wazuh_agents WHERE agent_id NOT IN (SELECT agent_id FROM listed)
         )
         INSERT INTO wazuh_agents AS a (agent_id, name, addresses, status, version, platform,
             groups, last_keep_alive, seen_active, lost_since)
         SELECT agent_id, name, ARRAY(SELECT jsonb_array_elements_text(addresses)), status,
                version, platform, ARRAY(SELECT jsonb_array_elements_text(groups)),
                last_keep_alive, status = 'active',
                CASE WHEN status <> 'active' THEN now() END
         FROM listed
         ON CONFLICT (agent_id) DO UPDATE SET name = EXCLUDED.name,
             addresses = EXCLUDED.addresses, status = EXCLUDED.status,
             version = EXCLUDED.version, platform = EXCLUDED.platform, groups = EXCLUDED.groups,
             last_keep_alive = EXCLUDED.last_keep_alive,
             seen_active = EXCLUDED.seen_active OR (a.seen_active AND a.name = EXCLUDED.name),
             lost_since = CASE WHEN EXCLUDED.status <> 'active'
                               THEN coalesce(a.lost_since, now()) END",
    )
    .bind(Value::Array(rows))
    .execute(db)
    .await?;
    Ok(())
}

/// Writes the vulnerability counts of every agent; an agent without any
/// has none.
pub async fn write_vulnerabilities(
    db: &mut PgConnection,
    counts: &BTreeMap<String, Vulnerabilities>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE wazuh_agents a SET
             vulnerabilities_critical = coalesce(($1 -> a.agent_id ->> 'critical')::bigint, 0),
             vulnerabilities_high = coalesce(($1 -> a.agent_id ->> 'high')::bigint, 0),
             vulnerabilities_medium = coalesce(($1 -> a.agent_id ->> 'medium')::bigint, 0),
             vulnerabilities_low = coalesce(($1 -> a.agent_id ->> 'low')::bigint, 0)",
    )
    .bind(json!(counts))
    .execute(&mut *db)
    .await?;
    sqlx::query("UPDATE wazuh_connections SET vulnerabilities_at = CASE WHEN $1 THEN now() END")
        .bind(!counts.is_empty())
        .execute(db)
        .await?;
    Ok(())
}

/// Writes the alert counts of every agent.
pub async fn write_alerts(
    db: &mut PgConnection,
    counts: &BTreeMap<String, Alerts>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE wazuh_agents a SET
             alerts_critical = coalesce(($1 -> a.agent_id ->> 'critical')::bigint, 0),
             alerts_high = coalesce(($1 -> a.agent_id ->> 'high')::bigint, 0)",
    )
    .bind(json!(counts))
    .execute(db)
    .await?;
    Ok(())
}

/// Every stored link.
async fn stored(db: &mut PgConnection) -> Result<HashMap<Uuid, Link>, sqlx::Error> {
    type Row = (Uuid, String, Option<String>, Option<String>, Option<String>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT server_id, state, agent_id, agent_name, matched_by FROM wazuh_links",
    )
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(server, state, agent_id, agent_name, by)| {
            let matched_by = ["name", "address", "person"]
                .into_iter()
                .find(|known| by.as_deref() == Some(known));
            let link = Link {
                state: State::parse(&state)?,
                agent_id,
                agent_name,
                matched_by,
            };
            Some((server, link))
        })
        .collect())
}

/// Matches agents and servers again and writes what changed. Incidents
/// about the agent of a server that no longer has one are resolved. The
/// caller holds the connection's row, so two passes never cross.
pub async fn rematch(db: &mut PgConnection) -> Result<(), sqlx::Error> {
    let rows: Vec<(Uuid, String, Uuid, Vec<String>)> = sqlx::query_as(
        "SELECT s.id, s.hostname, si.customer_id,
                ARRAY(SELECT unnest(regexp_split_to_array(i.fields->>'addresses', '[,;[:space:]]+'))
                      FROM server_inventory_items i
                      WHERE i.server_id = s.id AND i.kind = 'nic'
                        AND i.fields->>'addresses' IS NOT NULL)
         FROM servers s JOIN sites si ON si.id = s.site_id
         WHERE s.kind = 'agent' AND s.revoked_at IS NULL
         ORDER BY s.id",
    )
    .fetch_all(&mut *db)
    .await?;
    let several = rows.iter().any(|r| r.2 != rows[0].2);
    let servers: Vec<matching::Server> = rows
        .into_iter()
        .map(|(id, name, _, addresses)| matching::Server {
            id,
            name,
            addresses: addresses
                .iter()
                .filter_map(|a| matching::telling(a))
                .collect(),
        })
        .collect();
    let agents: Vec<(String, String, Vec<String>)> =
        sqlx::query_as("SELECT agent_id, name, addresses FROM wazuh_agents ORDER BY agent_id")
            .fetch_all(&mut *db)
            .await?;
    let agents: Vec<matching::Agent> = agents
        .into_iter()
        .map(|(id, name, addresses)| matching::Agent {
            id,
            name,
            addresses: addresses
                .iter()
                .filter_map(|a| matching::telling(a))
                .collect(),
        })
        .collect();
    let before = stored(&mut *db).await?;
    let after = matching::links(&servers, &agents, &before, several);

    // Freed first: an agent is on one server at a time.
    let changed: Vec<Uuid> = before
        .iter()
        .filter(|(id, link)| after.get(id) != Some(link))
        .map(|(id, _)| *id)
        .collect();
    sqlx::query("DELETE FROM wazuh_links WHERE server_id = ANY($1)")
        .bind(&changed)
        .execute(&mut *db)
        .await?;
    for (server, link) in &after {
        if before.get(server) != Some(link) {
            insert_link(&mut *db, *server, link).await?;
        }
    }
    let ended: Vec<Uuid> = before
        .iter()
        .filter(|(id, link)| {
            let has = |l: &Link| l.state.holds() && l.agent_id.is_some();
            has(link) && !after.get(id).is_some_and(has)
        })
        .map(|(id, _)| *id)
        .collect();
    end_incidents(db, Some(&ended), &METRICS).await
}

/// Writes the link of a server that has none.
pub async fn insert_link(
    db: &mut PgConnection,
    server: Uuid,
    link: &Link,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO wazuh_links (server_id, state, agent_id, agent_name, matched_by)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(server)
    .bind(link.state.as_str())
    .bind(&link.agent_id)
    .bind(&link.agent_name)
    .bind(link.matched_by)
    .execute(db)
    .await?;
    Ok(())
}

/// Resolves the open incidents on `metrics` of `servers`, or of every one:
/// nothing measures them any more. Their alert states go too, as when a
/// person resolves one (ADR-0225).
pub async fn end_incidents(
    db: &mut PgConnection,
    servers: Option<&[Uuid]>,
    metrics: &[&str],
) -> Result<(), sqlx::Error> {
    if servers.is_some_and(<[Uuid]>::is_empty) {
        return Ok(());
    }
    sqlx::query(
        "WITH closed AS (
             UPDATE incidents SET state = 'resolved', resolved_at = GREATEST(now(), opened_at)
             WHERE state = 'open' AND metric = ANY($3)
               AND ($1::uuid[] IS NULL OR server_id = ANY($1))
             RETURNING id, resolved_at
         ), states AS (
             DELETE FROM alert_states
             WHERE metric = ANY($3)
               AND ($1::uuid[] IS NULL OR server_id = ANY($1))
         )
         INSERT INTO incident_events (incident_id, occurred_at, kind, details)
         SELECT id, resolved_at, 'resolved', jsonb_build_object('reason', $2::text) FROM closed",
    )
    .bind(servers)
    .bind(NOT_WATCHED)
    .bind(metrics)
    .execute(db)
    .await?;
    Ok(())
}

/// A server with its agent, for the series about it.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Matched {
    pub peer_id: String,
    pub site: String,
    pub status: String,
    pub seen_active: bool,
    #[sqlx(flatten)]
    pub vulnerabilities: Vulnerabilities,
    #[sqlx(flatten)]
    pub alerts: Alerts,
}

/// Every server whose agent is known for sure.
pub async fn matched(db: &mut PgConnection) -> Result<Vec<Matched>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.peer_id, si.name AS site, a.status, a.seen_active,
                a.vulnerabilities_critical, a.vulnerabilities_high, a.vulnerabilities_medium,
                a.vulnerabilities_low, a.alerts_critical, a.alerts_high
         FROM wazuh_links l
         JOIN wazuh_agents a ON a.agent_id = l.agent_id
         JOIN servers s ON s.id = l.server_id AND s.revoked_at IS NULL
         JOIN sites si ON si.id = s.site_id
         WHERE l.state IN ('auto', 'manual')",
    )
    .fetch_all(db)
    .await
}

/// Agents connected, and those lost since `since`. The manager's own
/// agent, always connected, does not count.
pub async fn fleet(db: &mut PgConnection, since: Timestamp) -> Result<(i64, i64), sqlx::Error> {
    sqlx::query_as(
        "SELECT count(*) FILTER (WHERE status = 'active'),
                count(*) FILTER (WHERE status <> 'active' AND seen_active AND lost_since >= $1)
         FROM wazuh_agents WHERE agent_id <> '000'",
    )
    .bind(since)
    .fetch_one(db)
    .await
}
