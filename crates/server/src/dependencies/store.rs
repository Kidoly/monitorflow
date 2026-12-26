//! Dependencies and the facts about their parents, from PostgreSQL
//! (ADR-0152).
//!
//! A parent is down while:
//! - an agent's or relay's offline incident is open (ADR-0072);
//! - a server or device has a critical incident open from a ping check;
//! - a check has a critical incident open.
//!
//! It is in doubt while an agent or relay whose offline alerts are on has
//! no stream, or while the critical condition of such a check holds but
//! has not lasted its duration yet (`alert_states`).
//!
//! [`link_facts`] reads the parents of links apart, by stricter rules
//! (ADR-0249).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use jiff::SignedDuration;
use monitorflow_common::time::Timestamp;
use monitorflow_common::tls::PeerRole;
use sqlx::PgExecutor;
use uuid::Uuid;

use super::holds::{Down, LinkFacts};
use super::{
    says_stopped, CheckRef, Edge, Facts, Holds, Link, LinkReason, Node, LINK_DOUBT, RECENT,
};
use crate::alerting::offline::OFFLINE_METRIC;
use crate::notify::silence::check_covers;
use crate::sensor_config::builtin_defaults;

/// Who has a stream now. Without the registry, an agent or relay counts
/// as without one when nothing was recorded from it for
/// [`SILENT_AFTER`].
#[derive(Debug, Clone, Copy)]
pub enum Streams<'a> {
    Live(&'a HashSet<(PeerRole, String)>),
    LastSeen,
}

/// Without the registry: `last_seen_at` is recorded to within a minute and
/// heartbeats come every 30 seconds.
pub const SILENT_AFTER: SignedDuration = SignedDuration::from_mins(2);

impl Streams<'_> {
    fn silent(&self, role: PeerRole, peer_id: &str, last_seen: Timestamp, now: Timestamp) -> bool {
        match self {
            Self::Live(online) => !online.contains(&(role, peer_id.to_owned())),
            Self::LastSeen => now - last_seen >= SILENT_AFTER,
        }
    }
}

fn check_node(server: Uuid, name: Option<String>, instance: String) -> Node {
    match name {
        Some(name) => Node::Check(server, name, instance),
        None => Node::Server(server),
    }
}

/// Every dependency between servers and relays that are not removed, and
/// the automatic ones: a server behind its relay, a check behind the relay
/// that runs it.
pub async fn edges(db: &mut sqlx::PgConnection) -> Result<Vec<Edge>, sqlx::Error> {
    type Line = (
        Uuid,
        Uuid,
        Option<String>,
        String,
        Option<Uuid>,
        Option<Uuid>,
        Option<String>,
        String,
        Option<String>,
        Timestamp,
    );
    let lines: Vec<Line> = sqlx::query_as(
        "SELECT d.id, d.server_id, d.check_name, d.check_instance, d.parent_server_id,
                d.parent_relay_id, d.parent_check_name, d.parent_check_instance,
                d.reason, d.created_at
         FROM dependencies d
         JOIN servers s ON s.id = d.server_id
         LEFT JOIN servers p ON p.id = d.parent_server_id
         LEFT JOIN relays r ON r.id = d.parent_relay_id
         WHERE s.revoked_at IS NULL
           AND (d.parent_server_id IS NULL OR p.revoked_at IS NULL)
           AND (d.parent_relay_id IS NULL OR r.revoked_at IS NULL)",
    )
    .fetch_all(&mut *db)
    .await?;
    let mut edges: Vec<Edge> = lines
        .into_iter()
        .filter_map(
            |(
                id,
                server,
                check,
                instance,
                parent_server,
                parent_relay,
                parent_check,
                parent_instance,
                reason,
                since,
            )| {
                let parent = match (parent_server, parent_relay) {
                    (Some(p), _) => check_node(p, parent_check, parent_instance),
                    (None, Some(r)) => Node::Relay(r),
                    (None, None) => return None,
                };
                Some(Edge {
                    id: Some(id),
                    child: check_node(server, check, instance),
                    parent,
                    link: reason
                        .and_then(|r| LinkReason::parse(&r))
                        .map(|reason| Link { reason, since }),
                })
            },
        )
        .collect();
    let behind_relays: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT s.id, s.relay_id FROM servers s JOIN relays r ON r.id = s.relay_id
         WHERE s.revoked_at IS NULL AND r.revoked_at IS NULL",
    )
    .fetch_all(&mut *db)
    .await?;
    edges.extend(
        behind_relays
            .into_iter()
            .map(|(server, relay)| Edge::automatic(Node::Server(server), Node::Relay(relay))),
    );
    let run_by_relays: Vec<(Uuid, String, String, Uuid)> = sqlx::query_as(
        "SELECT c.server_id, c.name, c.instance, c.probe_relay_id
         FROM sensor_configs c
         JOIN servers s ON s.id = c.server_id
         JOIN relays r ON r.id = c.probe_relay_id
         WHERE c.probe = 'relay' AND c.enabled AND s.revoked_at IS NULL AND r.revoked_at IS NULL",
    )
    .fetch_all(&mut *db)
    .await?;
    edges.extend(
        run_by_relays
            .into_iter()
            .map(|(server, name, instance, relay)| {
                Edge::automatic(Node::Check(server, name, instance), Node::Relay(relay))
            }),
    );
    Ok(edges)
}

/// Every check name the central server knows.
pub async fn check_names(db: impl PgExecutor<'_>) -> Result<Vec<String>, sqlx::Error> {
    let mut names: Vec<String> = sqlx::query_scalar("SELECT DISTINCT name FROM sensor_configs")
        .fetch_all(db)
        .await?;
    names.extend(builtin_defaults(0).into_iter().map(|spec| spec.name));
    names.sort();
    names.dedup();
    Ok(names)
}

/// What is known now of the parents of `edges`.
pub async fn facts(
    db: &mut sqlx::PgConnection,
    edges: &[Edge],
    streams: Streams<'_>,
    now: Timestamp,
) -> Result<Facts, sqlx::Error> {
    let names = Arc::new(check_names(&mut *db).await?);
    let parents: HashSet<&Node> = edges
        .iter()
        .filter(|e| e.link.is_none())
        .map(|e| &e.parent)
        .collect();
    let relays: Vec<Uuid> = parents
        .iter()
        .filter_map(|n| match n {
            Node::Relay(id) => Some(*id),
            _ => None,
        })
        .collect();
    let mut servers: Vec<Uuid> = parents.iter().filter_map(|n| n.server()).collect();
    servers.sort();
    servers.dedup();
    let mut facts = Facts {
        names: names.clone(),
        links: link_facts(&mut *db, edges, &names, now).await?,
        ..Facts::default()
    };
    if relays.is_empty() && servers.is_empty() {
        return Ok(facts);
    }

    // Which checks of each parent server are ping checks.
    let pings: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT server_id, name, instance FROM sensor_configs
         WHERE server_id = ANY($1) AND kind = 'ping' AND enabled",
    )
    .bind(&servers)
    .fetch_all(&mut *db)
    .await?;
    let mut ping_checks: HashMap<Uuid, Vec<CheckRef>> = HashMap::new();
    for (server, name, instance) in pings {
        ping_checks
            .entry(server)
            .or_default()
            .push(CheckRef { name, instance });
    }
    let check_parents: Vec<(Uuid, CheckRef, &Node)> = parents
        .iter()
        .filter_map(|n| Some((n.server()?, n.check_ref()?, *n)))
        .collect();
    // The nodes a series of `server` makes down or in doubt.
    let nodes_of = |server: Uuid, metric: &str, instance: &str| -> Vec<Node> {
        if metric == OFFLINE_METRIC {
            return vec![Node::Server(server)];
        }
        let mut nodes = Vec::new();
        if ping_checks
            .get(&server)
            .into_iter()
            .flatten()
            .any(|c| check_covers(c, &names, metric, instance))
        {
            nodes.push(Node::Server(server));
        }
        nodes.extend(
            check_parents
                .iter()
                .filter(|(s, c, _)| *s == server && check_covers(c, &names, metric, instance))
                .map(|(.., n)| (*n).clone()),
        );
        nodes
    };

    type Incident = (
        Uuid,
        Option<Uuid>,
        Option<Uuid>,
        String,
        String,
        Timestamp,
        Option<Timestamp>,
    );
    let incidents: Vec<Incident> = sqlx::query_as(
        "SELECT id, server_id, relay_id, metric, instance, opened_at, resolved_at
         FROM incidents
         WHERE (state = 'open' OR resolved_at > $3)
           AND (relay_id = ANY($1) OR server_id = ANY($2))
           AND (metric = 'offline' OR severity = 'critical')
           AND hidden_by IS NULL
         ORDER BY opened_at",
    )
    .bind(&relays)
    .bind(&servers)
    .bind(now - RECENT)
    .fetch_all(&mut *db)
    .await?;
    for (id, server, relay, metric, instance, opened, resolved) in incidents {
        let nodes = match (server, relay) {
            (_, Some(relay)) => vec![Node::Relay(relay)],
            (Some(server), None) => nodes_of(server, &metric, &instance),
            (None, None) => Vec::new(),
        };
        for node in nodes {
            match resolved {
                None => {
                    facts.down.entry(node).or_insert(Down {
                        incident: id,
                        since: opened,
                    });
                }
                Some(at) => {
                    let last = facts.recovered.entry(node).or_insert(at);
                    *last = (*last).max(at);
                }
            }
        }
    }
    let down: HashSet<Node> = facts.down.keys().cloned().collect();
    facts.recovered.retain(|node, _| !down.contains(node));

    // Agents and relays without a stream, whose offline incident may come.
    let peers: Vec<(bool, Uuid, String, Timestamp)> = sqlx::query_as(
        "SELECT false, s.id, s.peer_id, COALESCE(s.last_seen_at, s.created_at)
         FROM servers s JOIN sites si ON si.id = s.site_id
         WHERE s.id = ANY($2) AND s.kind = 'agent' AND NOT s.awaiting_agent
           AND s.revoked_at IS NULL AND si.offline_alerts AND s.offline_alerts
         UNION ALL
         SELECT true, r.id, r.peer_id, COALESCE(r.last_seen_at, r.created_at)
         FROM relays r JOIN sites si ON si.id = r.site_id
         WHERE r.id = ANY($1) AND r.revoked_at IS NULL AND si.offline_alerts AND r.offline_alerts",
    )
    .bind(&relays)
    .bind(&servers)
    .fetch_all(&mut *db)
    .await?;
    for (relay, id, peer_id, last_seen) in peers {
        let (role, node) = if relay {
            (PeerRole::Relay, Node::Relay(id))
        } else {
            (PeerRole::Agent, Node::Server(id))
        };
        if !down.contains(&node) && streams.silent(role, &peer_id, last_seen, now) {
            facts.doubt.insert(node);
        }
    }

    // Critical conditions that have not lasted their duration yet.
    let pending: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT server_id, metric, instance FROM alert_states
         WHERE server_id = ANY($1) AND critical_since IS NOT NULL
           AND severity IS DISTINCT FROM 'critical'",
    )
    .bind(&servers)
    .fetch_all(&mut *db)
    .await?;
    for (server, metric, instance) in pending {
        for node in nodes_of(server, &metric, &instance) {
            if !down.contains(&node) {
                facts.doubt.insert(node);
            }
        }
    }
    Ok(facts)
}

/// What is known now of the parents of the links among `edges` (ADR-0249).
/// A parent is down with a critical incident that says what it watches is
/// stopped, and in doubt while that condition has not lasted its duration
/// yet, for [`LINK_DOUBT`] at most. Neither when a silence of chosen checks
/// covered it from the start: nobody was told of it, so it speaks for
/// nothing.
async fn link_facts(
    db: &mut sqlx::PgConnection,
    edges: &[Edge],
    names: &[String],
    now: Timestamp,
) -> Result<LinkFacts, sqlx::Error> {
    let mut facts = LinkFacts::default();
    // The ends of links, by server.
    let mut parents: HashMap<Uuid, Vec<(CheckRef, &Node)>> = HashMap::new();
    let mut children: HashMap<Uuid, Vec<(CheckRef, &Node)>> = HashMap::new();
    for edge in edges.iter().filter(|e| e.link.is_some()) {
        for (node, ends) in [(&edge.parent, &mut parents), (&edge.child, &mut children)] {
            if let (Some(server), Some(check)) = (node.server(), node.check_ref()) {
                let ends = ends.entry(server).or_default();
                if !ends.iter().any(|(_, n)| *n == node) {
                    ends.push((check, node));
                }
            }
        }
    }
    if parents.is_empty() {
        return Ok(facts);
    }
    let servers: Vec<Uuid> = parents.keys().copied().collect();
    let stopped = |server: Uuid, metric: &str, instance: &str| -> Vec<Node> {
        parents
            .get(&server)
            .into_iter()
            .flatten()
            .filter(|(check, _)| says_stopped(check, metric, instance))
            .map(|(_, node)| (*node).clone())
            .collect()
    };

    let incidents: Vec<(Uuid, Uuid, String, String, Timestamp, Option<Timestamp>)> =
        sqlx::query_as(
            "SELECT i.id, i.server_id, i.metric, i.instance, i.opened_at, i.resolved_at
             FROM incidents i
             JOIN servers s ON s.id = i.server_id
             JOIN sites si ON si.id = s.site_id
             WHERE (i.state = 'open' OR i.resolved_at > $2)
               AND i.server_id = ANY($1) AND i.severity = 'critical' AND i.kind = 'value'
               AND i.hidden_by IS NULL
               AND (i.metric LIKE '%\\_active' OR i.metric LIKE '%\\_up')
               AND NOT EXISTS (
                   SELECT 1 FROM covering_silences(s.id, NULL, si.id, si.customer_id,
                                                   i.metric, i.instance) x
                   WHERE x.checks IS NOT NULL AND x.starts_at <= i.opened_at)
             ORDER BY i.opened_at, i.id",
        )
        .bind(&servers)
        .bind(now - RECENT)
        .fetch_all(&mut *db)
        .await?;
    for (incident, server, metric, instance, since, resolved) in incidents {
        for node in stopped(server, &metric, &instance) {
            match resolved {
                // The latest one: an older one says less of what fails now.
                None => {
                    facts.down.insert(node, Down { incident, since });
                }
                Some(at) => {
                    let last = facts.recovered.entry(node).or_insert(at);
                    *last = (*last).max(at);
                }
            }
        }
    }
    let down = &facts.down;
    facts.recovered.retain(|node, _| !down.contains_key(node));

    let states: Vec<(Uuid, String, String, bool)> = sqlx::query_as(
        "SELECT a.server_id, a.metric, a.instance,
                coalesce(a.kind = 'value' AND a.critical_since > $2
                         AND a.severity IS DISTINCT FROM 'critical'
                         AND NOT EXISTS (
                             SELECT 1 FROM covering_silences(s.id, NULL, si.id, si.customer_id,
                                                             a.metric, a.instance) x
                             WHERE x.checks IS NOT NULL AND x.starts_at <= a.critical_since),
                         false)
         FROM alert_states a
         JOIN servers s ON s.id = a.server_id
         JOIN sites si ON si.id = s.site_id
         WHERE a.server_id = ANY($1)",
    )
    .bind(&servers)
    .bind(now - LINK_DOUBT)
    .fetch_all(&mut *db)
    .await?;
    for (server, metric, instance, pending) in states {
        if pending {
            for node in stopped(server, &metric, &instance) {
                if !facts.down.contains_key(&node) {
                    facts.doubt.insert(node);
                }
            }
        }
        for (check, node) in children.get(&server).into_iter().flatten() {
            if check_covers(check, names, &metric, &instance) {
                facts.failing.insert((*node).clone());
            }
        }
    }
    Ok(facts)
}

/// The holds now.
pub async fn holds(
    db: &mut sqlx::PgConnection,
    streams: Streams<'_>,
) -> Result<Holds, sqlx::Error> {
    let now = Timestamp::now();
    let edges = edges(&mut *db).await?;
    let facts = facts(&mut *db, &edges, streams, now).await?;
    Ok(Holds::new(&edges, facts, now))
}
