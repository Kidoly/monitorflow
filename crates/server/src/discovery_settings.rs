//! How often agents look at what runs on their machine, and "Scan now"
//! (ADR-0232). The interval is per site; a scan is per server, in
//! `discovery_scans` until the agent answers it or it expires.
//!
//! [`Push`] sends each connected agent that takes them a
//! `DiscoverySettings` envelope when what it should follow differs from
//! what its connection last got: one task per instance, polling every
//! [`POLL_EVERY`] like sensor configurations (ADR-0016), and woken when a
//! stream opens here or the API changes something.

use std::collections::HashMap;
use std::time::Duration;

use monitorflow_common::proto::v1::envelope::Payload;
use monitorflow_common::proto::v1::{DiscoverySettings, Hello};
use monitorflow_common::tls::PeerRole;
use sqlx::{PgPool, Postgres, Transaction};
use tokio::sync::mpsc;
use tokio::time::{interval, sleep, timeout, MissedTickBehavior};
use uuid::Uuid;

use crate::grpc::Registry;

/// Seconds between two looks of a site's agents, before anyone sets it.
pub const DEFAULT_INTERVAL_S: i32 = 300;
/// Fewest seconds a site may set.
pub const MIN_INTERVAL_S: i32 = 60;
/// Most seconds a site may set.
pub const MAX_INTERVAL_S: i32 = 86_400;
/// A scan not answered within this is no longer sent.
pub const SCAN_EXPIRES: Duration = Duration::from_secs(600);
/// Time between two polls of the settings of connected agents.
pub const POLL_EVERY: Duration = Duration::from_secs(10);
/// Least time between two polls, so a wave of reconnections costs a poll
/// a second, not one per stream.
const POLL_GAP: Duration = Duration::from_secs(1);
/// Time allowed to queue settings on a stream; the next poll tries again.
const SEND_TIMEOUT: Duration = Duration::from_secs(1);

/// Whether `seconds` is an interval a site may set.
pub fn valid_interval(seconds: i64) -> bool {
    (i64::from(MIN_INTERVAL_S)..=i64::from(MAX_INTERVAL_S)).contains(&seconds)
}

/// Records whether the agent of `hello` applies discovery settings, in
/// the transaction of its Hello.
pub async fn record_hello(
    tx: &mut Transaction<'_, Postgres>,
    hello: &Hello,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE servers SET discovery_settings = $2
         WHERE peer_id = $1 AND discovery_settings <> $2",
    )
    .bind(&hello.agent_id)
    .bind(hello.discovery_settings)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Marks the scan `scan_id` of the agent `peer_id` answered. Anything but
/// the scan the server sent last is ignored.
pub async fn answered(pool: &PgPool, peer_id: &str, scan_id: &str) -> Result<bool, sqlx::Error> {
    let Ok(scan_id) = Uuid::parse_str(scan_id) else {
        return Ok(false);
    };
    let marked = sqlx::query(
        "UPDATE discovery_scans d SET answered_at = now()
         FROM servers s
         WHERE s.id = d.server_id AND s.peer_id = $1 AND d.scan_id = $2
           AND d.answered_at IS NULL",
    )
    .bind(peer_id)
    .bind(scan_id)
    .execute(pool)
    .await?;
    Ok(marked.rows_affected() > 0)
}

/// What one agent should follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Wanted {
    interval_s: i32,
    scan: Option<Uuid>,
}

impl Wanted {
    fn to_proto(self) -> DiscoverySettings {
        DiscoverySettings {
            interval_seconds: u32::try_from(self.interval_s).unwrap_or_default(),
            scan_id: self.scan.map(|id| id.to_string()).unwrap_or_default(),
        }
    }
}

/// Whether a connection that last got `sent` must get `wanted`. A scan
/// that went away alone is not worth an envelope: the agent answered it.
fn must_send(sent: Option<Wanted>, wanted: Wanted) -> bool {
    match sent {
        None => true,
        Some(sent) => {
            sent.interval_s != wanted.interval_s
                || (wanted.scan.is_some() && sent.scan != wanted.scan)
        }
    }
}

/// What the agents `ids` that take settings should follow.
async fn wanted(pool: &PgPool, ids: &[String]) -> Result<Vec<(String, Wanted)>, sqlx::Error> {
    let rows: Vec<(String, i32, Option<Uuid>)> = sqlx::query_as(
        "SELECT s.peer_id, si.discovery_interval_s, d.scan_id
         FROM servers s
         JOIN sites si ON si.id = s.site_id
         LEFT JOIN discovery_scans d ON d.server_id = s.id AND d.answered_at IS NULL
              AND d.requested_at > now() - make_interval(secs => $2)
         WHERE s.peer_id = ANY($1) AND s.discovery_settings AND s.revoked_at IS NULL",
    )
    .bind(ids)
    .bind(SCAN_EXPIRES.as_secs_f64())
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, interval_s, scan)| (id, Wanted { interval_s, scan }))
        .collect())
}

/// Wakes the task that sends discovery settings. Clones share it.
#[derive(Debug, Clone)]
pub struct Push {
    wake: mpsc::Sender<()>,
}

impl Push {
    /// Starts the task, which runs until every handle is dropped.
    pub fn spawn(pool: PgPool, registry: Registry) -> Self {
        let (wake, woken) = mpsc::channel(1);
        let task = Task {
            pool,
            registry,
            woken,
            sent: HashMap::new(),
        };
        tokio::spawn(task.run());
        Self { wake }
    }

    /// Polls soon instead of at the next tick: a stream opened here, or
    /// the API changed an interval or asked for a scan.
    pub fn wake(&self) {
        // Full: a wake is pending already, and covers this one.
        let _ = self.wake.try_send(());
    }
}

struct Task {
    pool: PgPool,
    registry: Registry,
    woken: mpsc::Receiver<()>,
    /// What each connection here last got, by agent ID.
    sent: HashMap<String, (u64, Wanted)>,
}

impl Task {
    async fn run(mut self) {
        let mut tick = interval(POLL_EVERY);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                woken = self.woken.recv() => if woken.is_none() {
                    return;
                },
            }
            self.poll().await;
            sleep(POLL_GAP).await;
        }
    }

    async fn poll(&mut self) {
        let connected: HashMap<String, u64> = self
            .registry
            .connected()
            .into_iter()
            .filter(|p| p.role == PeerRole::Agent)
            .map(|p| (p.id, p.connection))
            .collect();
        self.sent
            .retain(|id, (connection, _)| connected.get(id) == Some(connection));
        if connected.is_empty() {
            return;
        }
        let ids: Vec<String> = connected.keys().cloned().collect();
        let rows = match wanted(&self.pool, &ids).await {
            Ok(rows) => rows,
            Err(error) => {
                tracing::warn!(%error, "could not read the discovery settings; will retry");
                return;
            }
        };
        for (id, wanted) in rows {
            let Some(&connection) = connected.get(&id) else {
                continue;
            };
            let sent = self.sent.get(&id).map(|&(_, sent)| sent);
            if !must_send(sent, wanted) {
                if sent != Some(wanted) {
                    self.sent.insert(id, (connection, wanted));
                }
                continue;
            }
            let envelope = self
                .registry
                .envelope(Payload::DiscoverySettings(wanted.to_proto()));
            let sending = self.registry.send(PeerRole::Agent, &id, envelope);
            match timeout(SEND_TIMEOUT, sending).await {
                Ok(Ok(())) => {
                    tracing::debug!(
                        agent_id = id,
                        interval_s = wanted.interval_s,
                        scan = wanted.scan.is_some(),
                        "sent discovery settings"
                    );
                    self.sent.insert(id, (connection, wanted));
                }
                Ok(Err(error)) => {
                    tracing::debug!(agent_id = id, %error, "discovery settings not sent")
                }
                Err(_) => tracing::debug!(
                    agent_id = id,
                    "outbound queue full; discovery settings not sent"
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S1: Uuid = Uuid::from_u128(1);
    const S2: Uuid = Uuid::from_u128(2);

    fn wanted(interval_s: i32, scan: Option<Uuid>) -> Wanted {
        Wanted { interval_s, scan }
    }

    #[test]
    fn intervals_are_one_minute_to_a_day() {
        assert!(valid_interval(60));
        assert!(valid_interval(300));
        assert!(valid_interval(86_400));
        for seconds in [-1, 0, 59, 86_401] {
            assert!(!valid_interval(seconds), "{seconds}");
        }
        assert!(valid_interval(i64::from(DEFAULT_INTERVAL_S)));
    }

    #[test]
    fn sends_a_change_and_a_new_scan_only() {
        assert!(must_send(None, wanted(300, None)));
        assert!(!must_send(Some(wanted(300, None)), wanted(300, None)));
        assert!(must_send(Some(wanted(300, None)), wanted(60, None)));
        assert!(must_send(Some(wanted(300, None)), wanted(300, Some(S1))));
        assert!(must_send(
            Some(wanted(300, Some(S1))),
            wanted(300, Some(S2))
        ));
        assert!(!must_send(
            Some(wanted(300, Some(S1))),
            wanted(300, Some(S1))
        ));
        // Answered or expired: the agent has nothing more to do.
        assert!(!must_send(Some(wanted(300, Some(S1))), wanted(300, None)));
    }

    #[test]
    fn settings_say_the_scan_as_text() {
        let proto = wanted(120, Some(S1)).to_proto();
        assert_eq!(proto.interval_seconds, 120);
        assert_eq!(proto.scan_id, "00000000-0000-0000-0000-000000000001");
        assert_eq!(wanted(300, None).to_proto().scan_id, "");
    }
}
