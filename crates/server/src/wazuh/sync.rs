//! Reading Wazuh every two minutes, on the leader (ADR-0247): its agents,
//! the servers they are on, and counts of alerts and vulnerabilities,
//! written as series about each server through the path of any other
//! sample, so that thresholds, incidents and dashboards need nothing of
//! their own.

use std::collections::HashSet;
use std::future::Future;
use std::time::Duration;

use jiff::SignedDuration;
use monitorflow_common::proto::v1::{Sample, SampleBatch};
use monitorflow_common::time::Timestamp;
use monitorflow_common::tls::PeerRole;
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool};
use tokio::time::{interval, Instant, MissedTickBehavior};

use super::client::generation;
use super::store::{self, Matched};
use super::{record, security, Connection, Endpoint, Indexer, ServerApi, Side, WazuhError};
use crate::alerting::Alerts;
use crate::grpc::Registry;
use crate::ingest::{self, Identity, Ingest};

/// Time between two passes.
pub const POLL: Duration = Duration::from_secs(120);
/// How soon a changed connection is read.
const LOOK: Duration = Duration::from_secs(10);
/// Vulnerabilities change with packages and feeds, not by the minute.
const VULNERABILITIES_EVERY: SignedDuration = SignedDuration::from_mins(10);
/// Older counts are written no more.
const VULNERABILITIES_KEPT: SignedDuration = SignedDuration::from_mins(30);
/// How long a failure lasts before the channels hear of it.
const TELL_AFTER_MINUTES: i32 = 15;
/// Agents lost within this are lost together.
const TOGETHER: SignedDuration = SignedDuration::from_hours(1);
/// Fewer lost agents are never an outage.
const OUTAGE_LEAST: i64 = 5;

/// What the lost agents say of Wazuh itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outage {
    None,
    /// Most agents were just lost: this many.
    Started(i64),
    Lasts,
    Ended,
}

/// Whether most agents are lost at once, which is Wazuh or its network
/// rather than each of them. `before`: how many an outage that already
/// lasts began with. `lost`: those lost together, or since it began.
pub fn outage(before: Option<i64>, active: i64, lost: i64) -> Outage {
    let most = lost * 2 >= active + lost;
    match before {
        None if lost >= OUTAGE_LEAST && most => Outage::Started(lost),
        None => Outage::None,
        // Half are back.
        Some(began) if lost * 2 <= began && !most => Outage::Ended,
        Some(_) => Outage::Lasts,
    }
}

/// What a pass knows beyond each agent.
#[derive(Debug, Clone, Copy, Default)]
pub struct Known {
    /// Alert counts are of this pass.
    pub alerts: bool,
    /// Vulnerability counts are recent.
    pub vulnerabilities: bool,
    /// Most agents were lost at once: which of them stopped on its own is
    /// not known.
    pub outage: bool,
}

/// The samples about one server. `online`: whether MonitorFlow hears from
/// the server itself; a server that is down has its own incident.
pub fn samples(matched: &Matched, online: bool, known: Known) -> Vec<(&'static str, &str, f64)> {
    let mut samples = Vec::new();
    let connected = matched.status == "active";
    // Never seen connected: on the coverage page, not an alert.
    if online && matched.seen_active && (connected || !known.outage) {
        samples.push(("wazuh_agent_connected", "", f64::from(u8::from(connected))));
    }
    if known.alerts {
        let a = &matched.alerts;
        samples.push(("wazuh_alerts", "critical", a.critical as f64));
        samples.push(("wazuh_alerts", "high", a.high as f64));
    }
    if known.vulnerabilities {
        let v = &matched.vulnerabilities;
        samples.push(("wazuh_vulnerabilities", "critical", v.critical as f64));
        samples.push(("wazuh_vulnerabilities", "high", v.high as f64));
        samples.push(("wazuh_vulnerabilities", "medium", v.medium as f64));
        samples.push(("wazuh_vulnerabilities", "low", v.low as f64));
    }
    samples
}

/// The clients of the connection as it was last read, with their token.
struct Clients {
    api: ServerApi,
    indexer: Option<(Endpoint, Indexer)>,
}

pub struct Syncer {
    pool: PgPool,
    registry: Registry,
    ingest: Ingest,
    alerts: Option<Alerts>,
    clients: Option<Clients>,
}

impl Syncer {
    pub fn new(pool: PgPool, registry: Registry, ingest: Ingest, alerts: Option<Alerts>) -> Self {
        Self {
            pool,
            registry,
            ingest,
            alerts,
            clients: None,
        }
    }

    /// Reads Wazuh every `poll`, and soon after the connection changed,
    /// until `stop` resolves.
    pub async fn run(mut self, poll: Duration, stop: impl Future<Output = ()>) {
        tokio::pin!(stop);
        let mut tick = interval(LOOK.min(poll));
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut last: Option<(Timestamp, Instant)> = None;
        loop {
            tokio::select! {
                _ = &mut stop => return,
                _ = tick.tick() => {}
            }
            let outcome = async {
                let Some(connection) = super::load(&self.pool).await?.filter(|c| c.enabled) else {
                    self.clients = None;
                    last = None;
                    return Ok(());
                };
                let changed = connection.updated_at;
                if last.is_some_and(|(at, when)| at == changed && when.elapsed() < poll) {
                    return Ok(());
                }
                last = Some((changed, Instant::now()));
                self.read(&connection).await
            }
            .await;
            if let Err::<(), sqlx::Error>(error) = outcome {
                tracing::warn!(%error, "could not store what Wazuh answered; will retry");
            }
        }
    }

    /// One pass, if there is an enabled connection.
    pub async fn pass(&mut self) -> Result<(), sqlx::Error> {
        match super::load(&self.pool).await?.filter(|c| c.enabled) {
            Some(connection) => self.read(&connection).await,
            None => Ok(()),
        }
    }

    async fn read(&mut self, connection: &Connection) -> Result<(), sqlx::Error> {
        let listed = match self.connect(connection) {
            Ok(clients) => {
                async {
                    let version = clients.api.version().await?;
                    Ok((version, clients.api.agents().await?))
                }
                .await
            }
            Err(error) => Err(error),
        };
        let mut known = Known::default();
        let (version, agents) = match listed {
            Ok(listed) => listed,
            Err(error) => {
                tracing::warn!(%error, "could not read Wazuh");
                let mut tx = self.pool.begin().await?;
                let id = connection.id;
                record(&mut *tx, id, connection.updated_at, Side::Api, Err(&error)).await?;
                tell_failures(&mut tx).await?;
                return tx.commit().await;
            }
        };
        // The indexer is asked before the transaction: it can be slow.
        let now = Timestamp::now();
        let due = connection
            .vulnerabilities_at
            .is_none_or(|at| (now - at) >= VULNERABILITIES_EVERY);
        let counted = self.count(connection, &version, due).await;

        let mut tx = self.pool.begin().await?;
        // Changed or removed meanwhile: this answer is of another one.
        let current = super::lock(&mut *tx).await?;
        let Some(current) = current.filter(|c| c.enabled && c.updated_at == connection.updated_at)
        else {
            return Ok(());
        };
        store::write_agents(&mut tx, &agents).await?;
        store::rematch(&mut tx).await?;
        sqlx::query("UPDATE wazuh_connections SET version = $1")
            .bind(&version)
            .execute(&mut *tx)
            .await?;
        record(&mut *tx, current.id, current.updated_at, Side::Api, Ok(())).await?;
        if let Some(counted) = &counted {
            let outcome = match counted {
                Err(error) => {
                    tracing::warn!(%error, "could not read the Wazuh indexer");
                    Err(error)
                }
                Ok((alerts, vulnerabilities)) => {
                    store::write_alerts(&mut tx, alerts).await?;
                    if let Some(vulnerabilities) = vulnerabilities {
                        store::write_vulnerabilities(&mut tx, vulnerabilities).await?;
                    }
                    known.alerts = true;
                    Ok(())
                }
            };
            record(
                &mut *tx,
                current.id,
                current.updated_at,
                Side::Indexer,
                outcome,
            )
            .await?;
        }
        known.outage = judge_outage(&mut tx, &current, now).await?;
        tell_failures(&mut tx).await?;
        let counted_at: Option<Timestamp> =
            sqlx::query_scalar("SELECT vulnerabilities_at FROM wazuh_connections")
                .fetch_one(&mut *tx)
                .await?;
        known.vulnerabilities = counted_at.is_some_and(|at| (now - at) < VULNERABILITIES_KEPT);
        let matched = store::matched(&mut tx).await?;
        tx.commit().await?;
        self.write(&matched, known);
        Ok(())
    }

    /// The clients of `connection`, kept with their token while its
    /// settings are the same.
    fn connect(&mut self, connection: &Connection) -> Result<&Clients, WazuhError> {
        let api = connection.api.endpoint()?;
        if self
            .clients
            .as_ref()
            .is_none_or(|c| *c.api.endpoint() != api)
        {
            self.clients = None;
        }
        let clients = match self.clients.take() {
            Some(clients) => clients,
            None => Clients {
                api: ServerApi::new(api)?,
                indexer: None,
            },
        };
        Ok(self.clients.insert(clients))
    }

    /// Alerts, and vulnerabilities when `due`; `None` without an indexer.
    async fn count(
        &mut self,
        connection: &Connection,
        version: &str,
        due: bool,
    ) -> Option<Result<Counted, WazuhError>> {
        let service = connection.indexer.as_ref()?;
        let clients = self.clients.as_mut()?;
        Some(
            async {
                let endpoint = service.endpoint()?;
                if clients.indexer.as_ref().is_none_or(|(e, _)| *e != endpoint) {
                    clients.indexer = Some((endpoint.clone(), Indexer::new(endpoint)?));
                }
                let (Some((_, indexer)), Some(generation)) =
                    (&clients.indexer, generation(version))
                else {
                    return Ok(Counted::default());
                };
                let alerts = security::count_alerts(indexer, generation).await?;
                let vulnerabilities = match due {
                    true => Some(security::count_vulnerabilities(indexer, generation).await?),
                    false => None,
                };
                Ok((alerts, vulnerabilities))
            }
            .await,
        )
    }

    fn write(&self, matched: &[Matched], known: Known) {
        let online: HashSet<String> = self
            .registry
            .live_all()
            .into_iter()
            .filter(|p| p.role == PeerRole::Agent)
            .map(|p| p.id)
            .collect();
        let now = Timestamp::now().as_millisecond();
        for server in matched {
            let samples = samples(server, online.contains(&server.peer_id), known)
                .into_iter()
                .map(|(sensor, instance, value)| Sample {
                    sensor: sensor.into(),
                    instance: instance.into(),
                    timestamp_unix_ms: now,
                    value,
                    labels: Default::default(),
                })
                .collect();
            let identity = Identity {
                peer: server.peer_id.clone(),
                site: server.site.clone(),
            };
            let checked = ingest::check_batch(&identity, SampleBatch { samples }, now);
            if let Some(alerts) = &self.alerts {
                alerts.submit(&checked.series);
            }
            self.ingest.samples(checked);
        }
    }
}

type Counted = (
    std::collections::BTreeMap<String, security::Alerts>,
    Option<std::collections::BTreeMap<String, security::Vulnerabilities>>,
);

/// Keeps whether most agents are lost at once; says so once when it
/// begins. Returns whether it lasts.
async fn judge_outage(
    db: &mut PgConnection,
    connection: &Connection,
    now: Timestamp,
) -> Result<bool, sqlx::Error> {
    let since = connection
        .outage_since
        .unwrap_or(now)
        .saturating_sub(TOGETHER);
    let (active, lost) = store::fleet(&mut *db, since).await?;
    match outage(connection.outage_agents.map(i64::from), active, lost) {
        Outage::None => Ok(false),
        Outage::Lasts => Ok(true),
        Outage::Started(agents) => {
            sqlx::query(
                "UPDATE wazuh_connections SET outage_since = now(), outage_agents = $1::integer",
            )
            .bind(agents)
            .execute(&mut *db)
            .await?;
            tracing::warn!(agents, "most Wazuh agents were lost at once");
            tell(db, json!({ "problem": "agents_lost", "agents": agents })).await?;
            Ok(true)
        }
        Outage::Ended => {
            sqlx::query("UPDATE wazuh_connections SET outage_since = NULL, outage_agents = NULL")
                .execute(db)
                .await?;
            Ok(false)
        }
    }
}

/// Queues one notification for each service that has failed long enough,
/// once per failure.
async fn tell_failures(db: &mut PgConnection) -> Result<(), sqlx::Error> {
    for (side, problem) in [("api", "unreachable"), ("indexer", "indexer")] {
        // SQL-safe: interpolates only the constant column names above.
        let failed: Option<(Timestamp, Option<String>)> =
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "UPDATE wazuh_connections SET {side}_told = true
                 WHERE NOT {side}_told AND {side}_failing_since <= now() - make_interval(mins => $1)
                 RETURNING {side}_failing_since, {side}_error"
            )))
            .bind(TELL_AFTER_MINUTES)
            .fetch_optional(&mut *db)
            .await?;
        if let Some((since, error)) = failed {
            tell(
                db,
                json!({ "problem": problem, "since": since, "error": error }),
            )
            .await?;
        }
    }
    Ok(())
}

/// Queues `wazuh.failing`, for the channels that hear about everything.
async fn tell(db: &mut PgConnection, wazuh: Value) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO notification_outbox (event, details) VALUES ('wazuh.failing', $1)")
        .bind(json!({ "occurred_at": Timestamp::now(), "wazuh": wazuh }))
        .execute(db)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matched(status: &str, seen_active: bool) -> Matched {
        Matched {
            peer_id: "web-01".into(),
            site: "paris".into(),
            status: status.into(),
            seen_active,
            vulnerabilities: security::Vulnerabilities {
                critical: 2,
                ..Default::default()
            },
            alerts: security::Alerts {
                critical: 0,
                high: 3,
            },
        }
    }

    fn connected(status: &str, seen: bool, online: bool, outage: bool) -> Option<f64> {
        let known = Known {
            outage,
            ..Known::default()
        };
        let matched = matched(status, seen);
        let samples = samples(&matched, online, known);
        samples.first().map(|s| s.2)
    }

    #[test]
    fn a_lost_agent_counts_only_on_a_server_that_runs() {
        assert_eq!(connected("active", true, true, false), Some(1.0));
        assert_eq!(connected("disconnected", true, true, false), Some(0.0));
        // The server is down, the agent was never there, Wazuh is out.
        assert_eq!(connected("disconnected", true, false, false), None);
        assert_eq!(connected("never_connected", false, true, false), None);
        assert_eq!(connected("disconnected", true, true, true), None);
        // Those that are back say so at once.
        assert_eq!(connected("active", true, true, true), Some(1.0));
    }

    #[test]
    fn what_was_not_counted_is_not_written() {
        let known = Known {
            alerts: true,
            ..Known::default()
        };
        let agent = matched("active", true);
        assert_eq!(
            samples(&agent, false, known),
            [
                ("wazuh_alerts", "critical", 0.0),
                ("wazuh_alerts", "high", 3.0)
            ]
        );
        let known = Known {
            vulnerabilities: true,
            ..Known::default()
        };
        assert_eq!(samples(&agent, false, known).len(), 4);
    }

    #[test]
    fn most_agents_lost_at_once_is_one_problem() {
        assert_eq!(outage(None, 100, 4), Outage::None);
        // A small fleet that loses four of five has four problems.
        assert_eq!(outage(None, 1, 4), Outage::None);
        assert_eq!(outage(None, 100, 20), Outage::None);
        assert_eq!(outage(None, 20, 20), Outage::Started(20));
        assert_eq!(outage(Some(20), 25, 15), Outage::Lasts);
        assert_eq!(outage(Some(20), 10, 10), Outage::Lasts);
        assert_eq!(outage(Some(20), 30, 10), Outage::Ended);
        assert_eq!(outage(Some(20), 40, 0), Outage::Ended);
    }
}
