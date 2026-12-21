//! `AgentService::Stream`: identity checks, `Hello`, then the per-connection
//! loop that tracks liveness and sequence numbers and hands samples to
//! ingest (ADR-0013) and to the threshold engine (ADR-0017). Agents get their sensor configuration right after
//! `Hello` (ADR-0016), and their commands from the dispatcher (ADR-0031).
//!
//! Envelope payloads are never logged: command payloads and results will
//! carry sensitive data.

use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use monitorflow_common::proto::v1::agent_service_server::AgentService;
use monitorflow_common::proto::v1::envelope::Payload;
use monitorflow_common::proto::v1::{
    Envelope, Hello, InventoryReport, InventoryRequest, LogBatch, SampleBatch, SensorConfigAck,
};
use monitorflow_common::release::Version;
use monitorflow_common::time::Timestamp;
use monitorflow_common::tls::{self, PeerIdentity, PeerRole};
use monitorflow_common::via::Via;
use monitorflow_common::{MIN_PEER_VERSION, PROTOCOL_VERSION};
use tokio::sync::{mpsc, oneshot, OwnedSemaphorePermit, Semaphore};
use tokio::time::{sleep, timeout, Instant};
use tokio_stream::Stream;
use tonic::{Request, Response, Status, Streaming};

use super::inventory::{AcceptedHello, Inventory, InventoryError, NoInventory};
use super::policy::RelayPolicy;
use super::registry::{CloseReason, Counters, PeerInfo, Registry};
use super::seen::SeenWriter;
use super::StreamSettings;
use crate::alerting::Alerts;
use crate::commands::Commands;
use crate::ingest::{self, Identity, Ingest, LogRecord};
use crate::probes::Probes;
use crate::relay_commands::RelayCommands;
use crate::remote::RemoteHub;
use crate::renew::PresentedCert;
use crate::sensor_config::{Resolved, SensorConfigs};
use crate::server_inventory::Outcome;

/// Least time between two warnings about invalid samples on one stream.
const INVALID_SAMPLE_LOG_INTERVAL: Duration = Duration::from_secs(60);
/// Longest error text from an agent written to the log.
const MAX_LOGGED_ERROR: usize = 256;

/// Why a stream was refused before registration.
#[derive(Debug, thiserror::Error)]
pub enum HandshakeError {
    #[error("role server may not open an agent stream")]
    ServerRole,
    #[error("no Hello within {0:?}")]
    HelloTimeout(Duration),
    #[error("stream closed before Hello")]
    ClosedBeforeHello,
    #[error("the first envelope must be Hello")]
    NotHello,
    #[error("stream failed before Hello: {0}")]
    Transport(Box<Status>),
    #[error("invalid protocol_version `{0}`, expected MAJOR.MINOR")]
    BadVersion(String),
    #[error("protocol version {peer} is not compatible with server version {server}")]
    VersionMismatch { peer: String, server: &'static str },
    #[error(
        "version {peer} is older than {minimum}, the oldest this server supports; reinstall it"
    )]
    TooOld { peer: String, minimum: &'static str },
    #[error("invalid agent_id: {0}")]
    BadAgentId(String),
    #[error("{peer} may not speak for agent {agent_id}")]
    NotAllowed {
        peer: PeerIdentity,
        agent_id: String,
    },
    #[error("invalid Hello: {0}")]
    BadHello(String),
    #[error(transparent)]
    Inventory(#[from] InventoryError),
    #[error("sensor configuration database error: {0}")]
    SensorConfig(#[source] sqlx::Error),
}

impl From<HandshakeError> for Status {
    fn from(error: HandshakeError) -> Self {
        let message = error.to_string();
        match error {
            HandshakeError::ServerRole | HandshakeError::NotAllowed { .. } => {
                Status::permission_denied(message)
            }
            HandshakeError::HelloTimeout(_) => Status::deadline_exceeded(message),
            HandshakeError::VersionMismatch { .. } | HandshakeError::TooOld { .. } => {
                Status::failed_precondition(message)
            }
            HandshakeError::Transport(status) => *status,
            HandshakeError::ClosedBeforeHello
            | HandshakeError::NotHello
            | HandshakeError::BadVersion(_)
            | HandshakeError::BadAgentId(_)
            | HandshakeError::BadHello(_) => Status::invalid_argument(message),
            HandshakeError::Inventory(InventoryError::Db(_)) => {
                Status::unavailable("inventory unavailable; retry later")
            }
            // Agents retry UNAVAILABLE, so they connect once approved.
            HandshakeError::Inventory(InventoryError::AwaitingApproval) => {
                Status::unavailable(message)
            }
            HandshakeError::SensorConfig(_) => {
                Status::unavailable("sensor configuration unavailable; retry later")
            }
            HandshakeError::Inventory(_) => Status::permission_denied(message),
        }
    }
}

/// Major component of a `MAJOR.MINOR` version.
fn major(version: &str) -> Option<u64> {
    let (major, minor) = version.split_once('.')?;
    minor.parse::<u64>().ok()?;
    major.parse().ok()
}

/// Accepts any minor of our major: the server must accept agents one minor
/// behind, and newer minors only add fields we ignore.
fn check_version(peer: &str) -> Result<(), HandshakeError> {
    let server = major(PROTOCOL_VERSION).expect("PROTOCOL_VERSION is MAJOR.MINOR");
    match major(peer) {
        None => Err(HandshakeError::BadVersion(peer.to_owned())),
        Some(m) if m != server => Err(HandshakeError::VersionMismatch {
            peer: peer.to_owned(),
            server: PROTOCOL_VERSION,
        }),
        Some(_) => Ok(()),
    }
}

/// Refuses releases older than [`MIN_PEER_VERSION`] (ADR-0055). Builds that
/// report no version, or something else, are accepted: development builds.
fn check_release(peer: &str) -> Result<(), HandshakeError> {
    let minimum: Version = MIN_PEER_VERSION
        .parse()
        .expect("MIN_PEER_VERSION is a version");
    match Version::from_str(peer) {
        Ok(version) if version < minimum => Err(HandshakeError::TooOld {
            peer: peer.to_owned(),
            minimum: MIN_PEER_VERSION,
        }),
        _ => Ok(()),
    }
}

/// Values stored in the `servers` row (ADR-0008); the schema accepts these
/// `os_family` values only; `windows` since ADR-0047, `linux` since
/// ADR-0063.
const OS_FAMILIES: [&str; 4] = ["debian", "rhel", "windows", "linux"];
const MAX_HOSTNAME: usize = 253;
const MAX_VERSION: usize = 128;

/// Checks the fields of a Hello that go into the peer's row: its version
/// for a relay (`relays.relay_version`), and for an agent those of its
/// `servers` row too.
fn check_hello(role: PeerRole, hello: &Hello) -> Result<(), HandshakeError> {
    match role {
        PeerRole::Agent => check_agent_hello(hello),
        _ => check_versions(hello),
    }
}

/// Versions a peer reports, which pages show: bounded, and the release
/// on one line (the OS's name is whatever the host says).
fn check_versions(hello: &Hello) -> Result<(), HandshakeError> {
    if hello.os_version.len() > MAX_VERSION
        || hello.agent_version.len() > MAX_VERSION
        || hello.agent_version.chars().any(char::is_control)
    {
        return Err(HandshakeError::BadHello(format!(
            "os_version and agent_version must be at most {MAX_VERSION} bytes, agent_version on one line"
        )));
    }
    Ok(())
}

/// Checks the fields of an agent's Hello that go into its `servers` row.
fn check_agent_hello(hello: &Hello) -> Result<(), HandshakeError> {
    let bad = |why: String| Err(HandshakeError::BadHello(why));
    if !OS_FAMILIES.contains(&hello.os_family.as_str()) {
        return bad(format!(
            "os_family `{}` must be one of {}",
            hello.os_family.escape_debug(),
            OS_FAMILIES.join(", ")
        ));
    }
    if hello.hostname.is_empty() || hello.hostname.len() > MAX_HOSTNAME {
        return bad(format!("hostname must be 1 to {MAX_HOSTNAME} bytes"));
    }
    // It reaches alert emails and the event text; a newline would let the
    // host write lines of its own there. Unicode names are fine.
    if hello.hostname.chars().any(char::is_control) {
        return bad("hostname must not contain control characters".into());
    }
    check_versions(hello)
}

/// The `AgentService` implementation of the central server.
#[derive(Clone)]
pub struct AgentStreamService {
    registry: Registry,
    policy: Arc<dyn RelayPolicy>,
    inventory: Arc<dyn Inventory>,
    ingest: Ingest,
    sensor_configs: Option<SensorConfigs>,
    alerts: Option<Alerts>,
    probes: Option<Probes>,
    commands: Option<Commands>,
    relay_commands: Option<RelayCommands>,
    remote: Option<RemoteHub>,
    discovery_settings: Option<crate::discovery_settings::Push>,
    settings: StreamSettings,
    /// Started by the first stream, which runs on the runtime.
    seen: Arc<OnceLock<SeenWriter>>,
}

impl AgentStreamService {
    /// A service that records nothing in the inventory; the server adds a
    /// [`DbInventory`](super::DbInventory) with [`Self::with_inventory`].
    pub fn new(registry: Registry, policy: Arc<dyn RelayPolicy>, settings: StreamSettings) -> Self {
        Self {
            registry,
            policy,
            inventory: Arc::new(NoInventory),
            ingest: Ingest::default(),
            sensor_configs: None,
            alerts: None,
            probes: None,
            commands: None,
            relay_commands: None,
            remote: None,
            discovery_settings: None,
            settings,
            seen: Arc::default(),
        }
    }

    /// Sends relays their own commands and records results (ADR-0055).
    pub fn with_relay_commands(mut self, commands: RelayCommands) -> Self {
        self.relay_commands = Some(commands);
        self
    }

    /// Sends agents their commands and records results (ADR-0031);
    /// without it results are counted and discarded.
    pub fn with_commands(mut self, commands: Commands) -> Self {
        self.commands = Some(commands);
        self
    }

    /// Sends agents their sensor configuration after Hello and records
    /// their acknowledgements; without it agents get none.
    pub fn with_sensor_configs(mut self, sensor_configs: SensorConfigs) -> Self {
        self.sensor_configs = Some(sensor_configs);
        self
    }

    /// Sends samples and stream events to these queues; without it they
    /// are counted and discarded.
    pub fn with_ingest(mut self, ingest: Ingest) -> Self {
        self.ingest = ingest;
        self
    }

    /// Evaluates valid samples against thresholds (ADR-0017); without it
    /// no incident opens.
    pub fn with_alerts(mut self, alerts: Alerts) -> Self {
        self.alerts = Some(alerts);
        self
    }

    /// Carries the frames of agents' remote sessions (ADR-0190).
    pub fn with_remote(mut self, remote: RemoteHub) -> Self {
        self.remote = Some(remote);
        self
    }

    /// Sends agents their discovery settings soon after Hello (ADR-0232);
    /// without it they are sent at the task's next poll, if one runs.
    pub fn with_discovery_settings(mut self, push: crate::discovery_settings::Push) -> Self {
        self.discovery_settings = Some(push);
        self
    }

    /// Takes relays' probe results and acknowledgements (ADR-0148).
    pub fn with_probes(mut self, probes: Probes) -> Self {
        self.probes = Some(probes);
        self
    }

    pub fn with_inventory(mut self, inventory: Arc<dyn Inventory>) -> Self {
        self.inventory = inventory;
        self.seen = Arc::default();
        self
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// Waits for `Hello`, checks it against the peer's certificate and
    /// records it in the inventory.
    ///
    /// `via` is the path a relay sent (ADR-0028): the Hello is then about
    /// its origin, attached to the last relay of the path.
    async fn handshake(
        &self,
        peer: &PeerIdentity,
        via: Option<Via>,
        inbound: &mut Streaming<Envelope>,
    ) -> Result<Accepted, HandshakeError> {
        if peer.role() == PeerRole::Server {
            return Err(HandshakeError::ServerRole);
        }
        let first = match timeout(self.settings.hello_timeout, inbound.message()).await {
            Err(_) => return Err(HandshakeError::HelloTimeout(self.settings.hello_timeout)),
            Ok(Err(status)) => return Err(HandshakeError::Transport(Box::new(status))),
            Ok(Ok(None)) => return Err(HandshakeError::ClosedBeforeHello),
            Ok(Ok(Some(first))) => first,
        };
        let Some(Payload::Hello(hello)) = first.payload else {
            return Err(HandshakeError::NotHello);
        };
        check_version(&hello.protocol_version)?;
        check_release(&hello.agent_version)?;
        tls::validate_id(&hello.agent_id).map_err(HandshakeError::BadAgentId)?;
        let not_allowed = || HandshakeError::NotAllowed {
            peer: peer.clone(),
            agent_id: hello.agent_id.clone(),
        };
        let (role, relay_path) = match (peer.role(), via) {
            // Forwarded by relays: the server checks the whole path.
            (PeerRole::Relay, Some(via)) => {
                let origin = via.origin_peer();
                if origin.id() != hello.agent_id {
                    return Err(not_allowed());
                }
                let relays: Vec<&str> = std::iter::once(peer.id())
                    .chain(via.relays().rev().map(PeerIdentity::id))
                    .collect();
                if !self.policy.may_route(&relays, origin).await {
                    return Err(not_allowed());
                }
                let path: Vec<String> = relays.iter().map(|id| (*id).to_owned()).collect();
                (origin.role(), path)
            }
            (PeerRole::Agent, _) if hello.agent_id != peer.id() => return Err(not_allowed()),
            // A relay's own Hello, or an agent's own direct connection.
            (role, _) if hello.agent_id == peer.id() => (role, Vec::new()),
            // A relay that sends no path speaks for an agent attached to it.
            (PeerRole::Relay, None) => {
                if !self.policy.may_speak_for(peer.id(), &hello.agent_id).await {
                    return Err(not_allowed());
                }
                (PeerRole::Agent, vec![peer.id().to_owned()])
            }
            (PeerRole::Agent | PeerRole::Server, _) => unreachable!("handled above"),
        };
        let via_relay = relay_path.last().cloned();
        let accepted = AcceptedHello {
            peer,
            hello: &hello,
            via_relay: via_relay.as_deref(),
            role,
        };
        check_hello(accepted.role(), &hello)?;
        let site = self.inventory.hello(accepted).await?;
        let sensor_config = match (&self.sensor_configs, accepted.role()) {
            (Some(configs), PeerRole::Agent) => configs
                .load(&hello.agent_id)
                .await
                .map_err(HandshakeError::SensorConfig)?,
            _ => None,
        };
        Ok(Accepted {
            sequence: first.sequence,
            hello,
            role,
            via_relay,
            relay_path,
            site,
            sensor_config,
        })
    }
}

/// What the handshake established.
struct Accepted {
    sequence: u64,
    hello: Hello,
    /// Role of the peer the Hello is about.
    role: PeerRole,
    /// The relay the peer is attached to, if any.
    via_relay: Option<String>,
    /// The relays the stream passes through, the connecting one first.
    relay_path: Vec<String>,
    /// The peer's site, from the inventory.
    site: String,
    /// What to send right after registration.
    sensor_config: Option<Resolved>,
}

#[tonic::async_trait]
impl AgentService for AgentStreamService {
    type StreamStream = Outbound;

    async fn stream(
        &self,
        request: Request<Streaming<Envelope>>,
    ) -> Result<Response<Self::StreamStream>, Status> {
        let peer = tls::peer_identity(&request)?;
        let cert_serial = PresentedCert::from_request(&request).ok().map(|c| c.serial);
        // Only relays forward; an agent speaks for itself whatever it sends.
        let via = match peer.role() {
            PeerRole::Relay => Via::from_metadata(request.metadata())?,
            _ => None,
        };
        let mut inbound = request.into_inner();
        let accepted = match self.handshake(&peer, via, &mut inbound).await {
            Ok(accepted) => accepted,
            Err(error) => {
                match &error {
                    HandshakeError::NotAllowed { agent_id, .. } => tracing::warn!(
                        role = %peer.role(),
                        cert_id = peer.id(),
                        hello_agent_id = %agent_id,
                        "Hello agent_id not allowed for this certificate"
                    ),
                    HandshakeError::ServerRole
                    | HandshakeError::Inventory(
                        InventoryError::Revoked { .. } | InventoryError::NotEnrolled { .. },
                    ) => tracing::warn!(%peer, %error, "stream refused"),
                    HandshakeError::Inventory(InventoryError::Db(_))
                    | HandshakeError::SensorConfig(_) => {
                        tracing::error!(%peer, %error, "stream refused")
                    }
                    _ => tracing::info!(%peer, %error, "stream refused"),
                }
                return Err(error.into());
            }
        };

        let Accepted {
            sequence,
            hello,
            role,
            via_relay,
            relay_path,
            site,
            sensor_config,
        } = accepted;
        let now = Timestamp::now();
        let info = PeerInfo {
            id: hello.agent_id,
            role,
            via_relay: via_relay.clone(),
            relay_path,
            connection: 0,
            cert_serial,
            agent_version: hello.agent_version,
            hostname: hello.hostname,
            connected_at: now,
            last_seen: now,
            last_sequence: sequence,
            counters: Counters::default(),
            sensor_revision_sent: sensor_config.as_ref().map(|c| c.revision),
            sensor_revision_applied: None,
        };
        let (outbound_tx, outbound_rx) = mpsc::channel(self.settings.outbound_capacity);
        let id = info.id.clone();
        let registration = self
            .registry
            .register(info, outbound_tx.clone())
            .map_err(|e| Status::unavailable(e.to_string()))?;
        if let Some(config) = sensor_config {
            let envelope = self
                .registry
                .envelope(Payload::SensorConfig(config.to_proto()));
            // The queue is new and empty.
            let _ = outbound_tx.try_send(envelope);
        }
        drop(outbound_tx);
        tracing::info!(%peer, agent_id = %id, connection = registration.connection, "stream opened");
        if let (Some(alerts), PeerRole::Agent) = (&self.alerts, role) {
            // Another instance may have held this stream until now (ADR-0089).
            alerts.forget(&id);
        }
        if let (Some(commands), PeerRole::Agent) = (&self.commands, role) {
            commands.dispatch(&id);
        }
        if let (Some(push), PeerRole::Agent) = (&self.discovery_settings, role) {
            push.wake();
        }
        if let (Some(commands), PeerRole::Relay) = (&self.relay_commands, role) {
            commands.dispatch(&id);
        }
        if let (Some(probes), PeerRole::Relay) = (&self.probes, role) {
            probes.relay_connected();
        }
        let event = StreamEvent {
            peer: id.clone(),
            site: site.clone(),
            role,
            via_relay: via_relay.unwrap_or_default(),
            connection: registration.connection,
        };
        self.ingest.event(event.record("stream opened", None));

        let (end_tx, end_rx) = oneshot::channel();
        let identity = Identity {
            peer: id.clone(),
            site,
        };
        let connection = Connection {
            registry: self.registry.clone(),
            id,
            role,
            number: registration.connection,
            last_sequence: sequence,
            counters: Counters::default(),
            inventory: self.inventory.clone(),
            seen: self
                .seen
                .get_or_init(|| SeenWriter::spawn(self.inventory.clone()))
                .clone(),
            // The Hello just wrote last_seen_at.
            last_recorded: Instant::now(),
            last_seen_interval: self.settings.last_seen_interval,
            identity,
            ingest: self.ingest.clone(),
            sensor_configs: self.sensor_configs.clone(),
            alerts: self.alerts.clone(),
            probes: self.probes.clone(),
            commands: self.commands.clone(),
            relay_commands: self.relay_commands.clone(),
            remote: self.remote.clone(),
            event,
            invalid_logged: None,
            sample_limit: ingest::SampleLimit::for_peer(role == PeerRole::Relay),
            log_limit: ingest::journal::LogLimit::default(),
            invalid_logs_logged: None,
            pending_logs: ingest::journal::Pending::default(),
            last_discovery: None,
            last_scan_answer: None,
            last_inventory: [None, None],
            inventory_asked: Arc::new(AtomicBool::new(false)),
            writes: Arc::new(Semaphore::new(WRITES_PER_STREAM)),
        };
        tokio::spawn(connection.run(
            inbound,
            registration.close,
            end_tx,
            self.settings.heartbeat_timeout,
        ));
        Ok(Response::new(Outbound {
            envelopes: outbound_rx,
            end: Some(end_rx),
        }))
    }
}

/// Response stream: envelopes queued through the registry, until the
/// connection task ends it, with an error status or cleanly.
pub struct Outbound {
    envelopes: mpsc::Receiver<Envelope>,
    end: Option<oneshot::Receiver<Status>>,
}

impl Stream for Outbound {
    type Item = Result<Envelope, Status>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let Some(end) = self.end.as_mut() else {
            return Poll::Ready(None);
        };
        if let Poll::Ready(status) = Pin::new(end).poll(cx) {
            self.end = None;
            return Poll::Ready(status.ok().map(Err));
        }
        self.envelopes.poll_recv(cx).map(|e| e.map(Ok))
    }
}

/// State of one accepted stream.
struct Connection {
    registry: Registry,
    id: String,
    role: PeerRole,
    number: u64,
    last_sequence: u64,
    counters: Counters,
    inventory: Arc<dyn Inventory>,
    seen: SeenWriter,
    last_recorded: Instant,
    last_seen_interval: Duration,
    /// The `peer` and `site` labels of this stream's series.
    identity: Identity,
    ingest: Ingest,
    sensor_configs: Option<SensorConfigs>,
    alerts: Option<Alerts>,
    probes: Option<Probes>,
    commands: Option<Commands>,
    relay_commands: Option<RelayCommands>,
    remote: Option<RemoteHub>,
    event: StreamEvent,
    /// When invalid samples were last logged.
    invalid_logged: Option<Instant>,
    /// This stream's sample rate limit.
    sample_limit: ingest::SampleLimit,
    /// This stream's log line rate limit (ADR-0091).
    log_limit: ingest::journal::LogLimit,
    /// When invalid log lines were last logged.
    invalid_logs_logged: Option<Instant>,
    /// This stream's batches of log lines being redacted.
    pending_logs: ingest::journal::Pending,
    /// When this stream's last discovery report was taken (ADR-0134).
    last_discovery: Option<Instant>,
    /// When this stream's last answer to "Scan now" was taken (ADR-0232).
    last_scan_answer: Option<Instant>,
    /// When this stream's last inventory reports were taken (ADR-0187):
    /// one with only a hash, then one with a body. Each kind has its own
    /// window, so the change an agent sends just after the hash of a new
    /// stream is not lost: the agent counts it as delivered.
    last_inventory: [Option<Instant>; 2],
    /// Set while the server waits for the inventory it asked for: the
    /// answer is taken even within [`INVENTORY_EVERY`].
    inventory_asked: Arc<AtomicBool>,
    /// Database writes of this stream's reports still running; see
    /// [`WRITES_PER_STREAM`].
    writes: Arc<Semaphore>,
}

/// Database writes one stream may have running at once (command results,
/// package reports, relay mirrors). Past that, the stream is not read
/// until one ends, so a peer sending reports back to back slows only
/// itself instead of taking every connection of the pool.
const WRITES_PER_STREAM: usize = 2;

/// Fewest seconds between two discovery reports stored for one stream;
/// agents send one every 5 minutes at most.
const DISCOVERY_EVERY: Duration = Duration::from_secs(60);

/// Fewest seconds between two answers to "Scan now" taken from one
/// stream, apart from its other reports (ADR-0232); agents answer at most
/// as often.
const SCAN_ANSWER_EVERY: Duration = Duration::from_secs(10);

/// Fewest seconds between two inventory reports taken from one stream,
/// answers to the server's requests aside; agents send one when a stream
/// opens, when it changes and once a day.
const INVENTORY_EVERY: Duration = Duration::from_secs(60);

/// Fields of the stream events recorded in VictoriaLogs. Identifiers only.
struct StreamEvent {
    peer: String,
    site: String,
    role: PeerRole,
    via_relay: String,
    connection: u64,
}

impl StreamEvent {
    fn record(&self, msg: &str, reason: Option<&str>) -> LogRecord {
        LogRecord::new(msg)
            .field(
                "event",
                if reason.is_some() {
                    "peer.disconnect"
                } else {
                    "peer.connect"
                },
            )
            .field("peer", &self.peer)
            .field("site", &self.site)
            .field("role", self.role.to_string())
            .field("relay", &self.via_relay)
            .field("connection", self.connection.to_string())
            .field("reason", reason.unwrap_or_default())
    }
}

impl Connection {
    async fn run(
        mut self,
        mut inbound: Streaming<Envelope>,
        mut close: oneshot::Receiver<CloseReason>,
        end: oneshot::Sender<Status>,
        heartbeat_timeout: Duration,
    ) {
        let idle = sleep(heartbeat_timeout);
        tokio::pin!(idle);
        let mut reason = "closed";
        let status = loop {
            tokio::select! {
                message = inbound.message() => match message {
                    Ok(Some(envelope)) => {
                        idle.as_mut().reset(Instant::now() + heartbeat_timeout);
                        self.receive(envelope).await;
                    }
                    Ok(None) => break None,
                    Err(status) => {
                        tracing::debug!(agent_id = %self.id, %status, "stream failed");
                        reason = "error";
                        break None;
                    }
                },
                close_reason = &mut close => break Some(match close_reason {
                    Ok(CloseReason::Replaced) => {
                        reason = "replaced";
                        Status::aborted("replaced by a newer connection with the same ID")
                    }
                    Ok(CloseReason::Revoked) => {
                        reason = "revoked";
                        Status::permission_denied("revoked by an administrator")
                    }
                    Ok(CloseReason::Shutdown) | Err(_) => {
                        reason = "shutdown";
                        Status::unavailable("server shutting down")
                    }
                }),
                () = &mut idle => {
                    tracing::info!(agent_id = %self.id, timeout = ?heartbeat_timeout, "heartbeat timeout");
                    reason = "heartbeat_timeout";
                    break Some(Status::deadline_exceeded(format!(
                        "no message for {heartbeat_timeout:?}"
                    )));
                }
            }
        };
        // Remove first, so a peer that sees the stream end is already gone.
        if self.registry.remove(self.role, &self.id, self.number) {
            match (self.role, &self.alerts, &self.probes) {
                (PeerRole::Agent, Some(alerts), _) => alerts.forget(&self.id),
                (PeerRole::Relay, _, Some(probes)) => probes.forget(&self.id),
                _ => {}
            }
        }
        self.ingest
            .event(self.event.record("stream closed", Some(reason)));
        if let Some(status) = status {
            let _ = end.send(status);
        }
        tracing::info!(agent_id = %self.id, connection = self.number, "stream closed");
    }

    async fn receive(&mut self, envelope: Envelope) {
        let now = Timestamp::now();
        if envelope.sequence <= self.last_sequence {
            self.counters.stale_sequences += 1;
            tracing::debug!(
                agent_id = %self.id,
                sequence = envelope.sequence,
                last = self.last_sequence,
                "ignoring envelope with stale sequence"
            );
        } else {
            self.last_sequence = envelope.sequence;
            self.handle(envelope.sequence, envelope.payload).await;
            self.record_seen();
        }
        let (sequence, counters) = (self.last_sequence, self.counters);
        self.registry
            .update(self.role, &self.id, self.number, |info| {
                info.last_seen = now;
                info.last_sequence = sequence;
                info.counters = counters;
            });
    }

    /// Writes `last_seen_at` at most once per `last_seen_interval`. Any
    /// accepted envelope counts, not only heartbeats. The write goes
    /// through the [`SeenWriter`], so a slow database never stalls the
    /// stream; a failure is logged and the next interval tries again.
    fn record_seen(&mut self) {
        let now = Instant::now();
        if now.duration_since(self.last_recorded) < self.last_seen_interval {
            return;
        }
        self.last_recorded = now;
        self.seen.record(self.role, &self.id);
    }

    /// Validates a batch and queues it for VictoriaMetrics. Invalid
    /// samples are dropped and counted; the stream stays open (ADR-0013).
    fn samples(&mut self, mut batch: SampleBatch) {
        self.counters.sample_batches += 1;
        self.counters.samples += batch.samples.len() as u64;
        let now_ms = Timestamp::now().as_millisecond();
        // Over the stream's rate: dropped and counted, like a full queue.
        self.counters.dropped_samples += self.sample_limit.apply(&mut batch, now_ms);
        let checked = ingest::check_batch(&self.identity, batch, now_ms);
        let (invalid, first_error) = (checked.invalid, checked.first_error);
        self.counters.invalid_samples += invalid;
        // Never waits: a full engine queue drops the batch and counts it.
        // Agents only: thresholds are loaded by server ID, and a relay may
        // have the ID of an agent, of another customer's even (ADR-0105).
        if let (Some(alerts), PeerRole::Agent) = (&self.alerts, self.role) {
            alerts.submit(&checked.series);
        }
        self.counters.dropped_samples += self.ingest.samples(checked);
        let Some(error) = first_error else { return };
        let now = Instant::now();
        if self
            .invalid_logged
            .is_some_and(|at| now.duration_since(at) < INVALID_SAMPLE_LOG_INTERVAL)
        {
            return;
        }
        self.invalid_logged = Some(now);
        tracing::warn!(
            agent_id = %self.id,
            invalid,
            total_invalid = self.counters.invalid_samples,
            %error,
            "dropped invalid samples"
        );
    }

    /// Checks a batch of agent log lines, then redacts and queues them for
    /// VictoriaLogs on the blocking pool (ADR-0091). Only agents send
    /// them; a relay's own stream has no journal of its agents.
    fn logs(&mut self, batch: LogBatch) {
        if self.role != PeerRole::Agent {
            tracing::debug!(agent_id = %self.id, "ignoring log lines from a relay");
            return;
        }
        self.counters.log_lines += batch.entries.len() as u64;
        let checked = ingest::journal::check_logs(
            &self.identity,
            batch,
            Timestamp::now().as_millisecond(),
            &mut self.log_limit,
        );
        self.counters.dropped_log_lines += checked.invalid + checked.rate_limited;
        if let Some(error) = checked.first_error {
            let now = Instant::now();
            if self
                .invalid_logs_logged
                .is_none_or(|at| now.duration_since(at) >= INVALID_SAMPLE_LOG_INTERVAL)
            {
                self.invalid_logs_logged = Some(now);
                tracing::warn!(agent_id = %self.id, invalid = checked.invalid, %error, "dropped invalid log lines");
            }
        }
        let (ingest, mut records) = (self.ingest.clone(), checked.records);
        if records.is_empty() {
            return;
        }
        // Redaction is the costly part and nothing awaits it: a stream
        // holds a bounded number of batches there, and loses the rest.
        let now_ms = Timestamp::now().as_millisecond();
        let permit = match self
            .pending_logs
            .admit(&self.identity, &mut records, now_ms)
        {
            Ok(permit) => permit,
            Err(dropped) => {
                self.counters.dropped_log_lines += dropped;
                tracing::debug!(agent_id = %self.id, dropped, "dropped log lines: redaction is behind");
                return;
            }
        };
        tokio::task::spawn_blocking(move || {
            ingest::journal::redact(&mut records);
            ingest.logs(records);
            drop(permit);
        });
    }

    /// Records the revision an agent applied. Refused specs are logged:
    /// the operator fixes them in the configuration.
    fn sensor_config_ack(&mut self, sequence: u64, ack: SensorConfigAck) {
        let id = &self.id;
        if self.role != PeerRole::Agent {
            tracing::debug!(agent_id = %id, sequence, "ignoring sensor configuration ack from a relay");
            return;
        }
        if let Some(first) = ack.errors.first() {
            let message: String = first
                .message
                .escape_debug()
                .take(MAX_LOGGED_ERROR)
                .collect();
            tracing::warn!(
                agent_id = %id,
                revision = ack.revision,
                refused = ack.errors.len(),
                sensor = %first.name.escape_debug(),
                instance = %first.instance.escape_debug(),
                error = %message,
                "agent refused sensors of its configuration"
            );
        } else {
            tracing::debug!(agent_id = %id, revision = ack.revision, "sensor configuration applied");
        }
        let revision = ack.revision;
        self.registry.update(self.role, id, self.number, |info| {
            info.sensor_revision_applied = Some(revision);
        });
        if let Some(configs) = &self.sensor_configs {
            configs.applied(id, revision);
        }
    }

    /// A turn to write to the database, waiting while this stream has
    /// [`WRITES_PER_STREAM`] writes running.
    async fn write_turn(&self) -> OwnedSemaphorePermit {
        self.writes
            .clone()
            .acquire_owned()
            .await
            .expect("the semaphore is never closed")
    }

    /// An inventory report (ADR-0187): only an agent speaks for its
    /// machine. When the server cannot use it, it asks the agent for
    /// more, once per report.
    async fn asset_inventory(&mut self, sequence: u64, report: InventoryReport) {
        let id = &self.id;
        let body = report.body.is_some();
        tracing::debug!(agent_id = %id, sequence, body, "inventory report");
        let asked = self.inventory_asked.swap(false, Ordering::AcqRel);
        let last = &mut self.last_inventory[usize::from(body)];
        let due = last.is_none_or(|at| at.elapsed() >= INVENTORY_EVERY);
        if self.role != PeerRole::Agent || !(due || (asked && body)) {
            tracing::debug!(agent_id = %id, sequence, "ignoring the inventory report");
            return;
        }
        *last = Some(Instant::now());
        let (inventory, registry, asked) = (
            self.inventory.clone(),
            self.registry.clone(),
            self.inventory_asked.clone(),
        );
        let id = id.clone();
        let turn = self.write_turn().await;
        tokio::spawn(async move {
            match inventory.asset_inventory(&id, report).await {
                Ok(Outcome::Want(known_hash)) => {
                    asked.store(true, Ordering::Release);
                    let envelope = registry
                        .envelope(Payload::InventoryRequest(InventoryRequest { known_hash }));
                    if let Err(error) = registry.send(PeerRole::Agent, &id, envelope).await {
                        tracing::debug!(agent_id = %id, %error, "could not ask for the inventory");
                    }
                }
                Ok(Outcome::Stored { changes }) => {
                    tracing::debug!(agent_id = %id, changes, "inventory stored")
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(agent_id = %id, %error, "could not record the inventory")
                }
            }
            drop(turn);
        });
    }

    async fn handle(&mut self, sequence: u64, payload: Option<Payload>) {
        let id = &self.id;
        match payload {
            Some(Payload::Heartbeat(_)) => tracing::trace!(agent_id = %id, sequence, "heartbeat"),
            Some(Payload::Samples(batch)) => {
                tracing::debug!(agent_id = %id, sequence, samples = batch.samples.len(), "sample batch");
                self.samples(batch);
            }
            Some(Payload::Logs(batch)) => {
                tracing::debug!(agent_id = %id, sequence, lines = batch.entries.len(), "log batch");
                self.logs(batch);
            }
            Some(Payload::SensorConfigAck(ack)) => self.sensor_config_ack(sequence, ack),
            Some(Payload::SensorConfig(_)) => {
                tracing::warn!(agent_id = %id, sequence, "ignoring SensorConfig sent upstream")
            }
            Some(Payload::ProbeConfig(_)) => {
                tracing::warn!(agent_id = %id, sequence, "ignoring ProbeConfig sent upstream")
            }
            // Only a relay runs probe checks, and speaks for them on its
            // own stream; the probes believe it for its devices only.
            Some(Payload::ProbeResults(results)) => match (&self.probes, self.role) {
                (Some(probes), PeerRole::Relay) => {
                    let samples: usize = results.devices.iter().map(|d| d.samples.len()).sum();
                    self.counters.samples += samples as u64;
                    tracing::debug!(relay_id = %id, sequence, samples, "probe results");
                    probes.ingest(id, results);
                }
                _ => tracing::debug!(agent_id = %id, sequence, "ignoring probe results"),
            },
            // A relay's traffic flows (ADR-0184), believed for its devices.
            Some(Payload::FlowReports(reports)) => match (&self.probes, self.role) {
                (Some(probes), PeerRole::Relay) => {
                    tracing::debug!(relay_id = %id, sequence, reports = reports.reports.len(), "flow reports");
                    probes.flow_reports(id, reports);
                }
                _ => tracing::debug!(agent_id = %id, sequence, "ignoring flow reports"),
            },
            // Only an agent's own stream carries its sessions (ADR-0190);
            // the frames are sealed end to end, so the hub only routes them.
            Some(Payload::Remote(frame)) => match (&self.remote, self.role) {
                (Some(remote), PeerRole::Agent) => remote.from_agent(id, frame).await,
                _ => tracing::debug!(agent_id = %id, sequence, "ignoring a remote session frame"),
            },
            Some(Payload::ProbeTest(_)) => {
                tracing::warn!(agent_id = %id, sequence, "ignoring ProbeTest sent upstream")
            }
            Some(Payload::ProbeTestResult(result)) => {
                if let (Some(probes), PeerRole::Relay) = (&self.probes, self.role) {
                    probes.test_result(id, result);
                }
            }
            Some(Payload::ProbeConfigAck(ack)) => {
                if let (Some(probes), PeerRole::Relay) = (&self.probes, self.role) {
                    probes.acknowledged(id, &ack);
                }
            }
            Some(Payload::CommandResult(result)) => {
                self.counters.command_results += 1;
                tracing::debug!(agent_id = %id, sequence, command_id = %result.command_id.escape_debug(), "command result");
                // A relay's own results are of its self-updates (ADR-0055);
                // its agents' results come on their own streams.
                if let (Some(commands), PeerRole::Agent) = (&self.commands, self.role) {
                    let (commands, id) = (commands.clone(), id.clone());
                    let turn = self.write_turn().await;
                    tokio::spawn(async move {
                        commands.record(&id, result).await;
                        drop(turn);
                    });
                } else if let (Some(commands), PeerRole::Relay) = (&self.relay_commands, self.role)
                {
                    let (commands, id) = (commands.clone(), id.clone());
                    let turn = self.write_turn().await;
                    tokio::spawn(async move {
                        commands.record(&id, result).await;
                        drop(turn);
                    });
                }
            }
            Some(Payload::PackageReport(report)) => {
                tracing::debug!(agent_id = %id, sequence, packages = report.packages.len(), "package report");
                if let (Some(commands), PeerRole::Agent) = (&self.commands, self.role) {
                    let (commands, id) = (commands.clone(), id.clone());
                    let turn = self.write_turn().await;
                    tokio::spawn(async move {
                        commands.report(&id, report).await;
                        drop(turn);
                    });
                }
            }
            Some(Payload::Discovery(report)) => {
                tracing::debug!(agent_id = %id, sequence, services = report.services.len(), "discovery report");
                // Only an agent speaks for its machine, at most once a
                // minute per stream (ADR-0134), and answers "Scan now" at
                // most every 10 s besides (ADR-0232).
                let (last, every) = if report.scan_id.is_empty() {
                    (&mut self.last_discovery, DISCOVERY_EVERY)
                } else {
                    (&mut self.last_scan_answer, SCAN_ANSWER_EVERY)
                };
                if self.role != PeerRole::Agent || last.is_some_and(|at| at.elapsed() < every) {
                    tracing::debug!(agent_id = %id, sequence, "ignoring the discovery report");
                    return;
                }
                *last = Some(Instant::now());
                let (inventory, id) = (self.inventory.clone(), id.clone());
                let received_at = Timestamp::now();
                tokio::spawn(async move {
                    if let Err(error) = inventory.discovery(&id, received_at, report).await {
                        tracing::warn!(agent_id = %id, %error, "could not record the discovery report");
                    }
                });
            }
            Some(Payload::Inventory(report)) => self.asset_inventory(sequence, report).await,
            Some(Payload::InventoryRequest(_)) => {
                tracing::warn!(agent_id = %id, sequence, "ignoring InventoryRequest sent upstream")
            }
            Some(Payload::DiscoverySettings(_)) => {
                tracing::warn!(agent_id = %id, sequence, "ignoring DiscoverySettings sent upstream")
            }
            Some(Payload::RelayMirrors(report)) => {
                tracing::debug!(agent_id = %id, sequence, mirrors = report.mirrors.len(), "relay mirror report");
                // Only a relay speaks for its own mirrors.
                if self.role == PeerRole::Relay {
                    let (inventory, id) = (self.inventory.clone(), id.clone());
                    let received_at = Timestamp::now();
                    let turn = self.write_turn().await;
                    tokio::spawn(async move {
                        if let Err(error) = inventory.relay_mirrors(&id, received_at, report).await
                        {
                            tracing::warn!(relay_id = %id, %error, "could not record the relay's mirrors");
                        }
                        drop(turn);
                    });
                } else {
                    tracing::warn!(agent_id = %id, sequence, "ignoring RelayMirrors from an agent");
                }
            }
            // TODO(relay-mux): on a relay connection, a later Hello opens a
            // sub-session for another agent behind the relay. It must pass
            // the RelayPolicy check, get its own registry entry and sequence
            // tracking, and envelopes need an agent_id to be routed.
            Some(Payload::Hello(_)) => {
                tracing::debug!(agent_id = %id, sequence, "ignoring repeated Hello")
            }
            Some(Payload::Command(_)) => {
                tracing::warn!(agent_id = %id, sequence, "ignoring Command sent upstream")
            }
            None => tracing::debug!(agent_id = %id, sequence, "ignoring envelope without payload"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_major_is_accepted_other_majors_are_not() {
        assert!(check_version("1.0").is_ok());
        assert!(check_version("1.7").is_ok());
        let err = check_version("2.0").unwrap_err().to_string();
        assert!(
            err.contains("2.0") && err.contains(PROTOCOL_VERSION),
            "{err}"
        );
        for bad in ["", "1", "x.1", "1.x", "1.0.0"] {
            assert!(
                matches!(check_version(bad), Err(HandshakeError::BadVersion(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn releases_older_than_the_minimum_are_refused() {
        let minimum: Version = MIN_PEER_VERSION.parse().unwrap();
        assert!(check_release(MIN_PEER_VERSION).is_ok());
        assert!(check_release("99.0.0").is_ok());
        assert!(check_release("").is_ok(), "no version: a development build");
        assert!(check_release("dev").is_ok());
        if minimum > "0.0.0".parse().unwrap() {
            let error = check_release("0.0.0").unwrap_err();
            assert!(matches!(error, HandshakeError::TooOld { .. }));
            assert_eq!(Status::from(error).code(), tonic::Code::FailedPrecondition);
        }
    }

    #[test]
    fn handshake_errors_map_to_grpc_codes() {
        use tonic::Code;
        let code = |e: HandshakeError| Status::from(e).code();
        assert_eq!(code(HandshakeError::ServerRole), Code::PermissionDenied);
        assert_eq!(
            code(HandshakeError::HelloTimeout(Duration::ZERO)),
            Code::DeadlineExceeded
        );
        assert_eq!(code(HandshakeError::NotHello), Code::InvalidArgument);
        let mismatch = HandshakeError::VersionMismatch {
            peer: "2.0".into(),
            server: PROTOCOL_VERSION,
        };
        assert_eq!(code(mismatch), Code::FailedPrecondition);
        let revoked = InventoryError::Revoked {
            role: PeerRole::Agent,
            id: "web-01".into(),
        };
        assert_eq!(code(revoked.into()), Code::PermissionDenied);
        assert_eq!(
            code(InventoryError::AwaitingApproval.into()),
            Code::Unavailable
        );
        let status = Status::from(HandshakeError::from(InventoryError::Db(
            sqlx::Error::PoolClosed,
        )));
        assert_eq!(status.code(), Code::Unavailable);
        assert!(!status.message().contains("pool"), "{status}");
        let status = Status::from(HandshakeError::SensorConfig(sqlx::Error::PoolClosed));
        assert_eq!(status.code(), Code::Unavailable);
        assert!(!status.message().contains("pool"), "{status}");
    }

    fn agent_hello(os_family: &str, hostname: &str) -> Hello {
        Hello {
            agent_id: "web-01".into(),
            hostname: hostname.into(),
            os_family: os_family.into(),
            ..Hello::default()
        }
    }

    #[test]
    fn agent_hello_needs_a_known_os_family_and_a_hostname() {
        assert!(check_agent_hello(&agent_hello("debian", "web-01")).is_ok());
        assert!(check_agent_hello(&agent_hello("rhel", "web-01")).is_ok());
        assert!(check_agent_hello(&agent_hello("windows", "WIN-01")).is_ok());
        for (os_family, hostname) in [
            ("", "web-01"),
            ("Debian", "web-01"),
            ("Windows", "web-01"),
            ("debian", ""),
            ("debian", &"a".repeat(MAX_HOSTNAME + 1)),
        ] {
            let error = check_agent_hello(&agent_hello(os_family, hostname)).unwrap_err();
            assert_eq!(Status::from(error).code(), tonic::Code::InvalidArgument);
        }
        let long = Hello {
            os_version: "x".repeat(MAX_VERSION + 1),
            ..agent_hello("debian", "web-01")
        };
        assert!(check_agent_hello(&long).is_err());
    }

    #[test]
    fn a_relay_reports_a_bounded_version_on_one_line() {
        let relay = |version: String| Hello {
            agent_id: "relay-1".into(),
            agent_version: version,
            ..Hello::default()
        };
        // A relay has no OS fields of its own.
        assert!(check_hello(PeerRole::Relay, &relay("0.13.0".into())).is_ok());
        for bad in ["x".repeat(MAX_VERSION + 1), "0.13.0\nrelay-2".into()] {
            let error = check_hello(PeerRole::Relay, &relay(bad)).unwrap_err();
            assert_eq!(Status::from(error).code(), tonic::Code::InvalidArgument);
        }
    }

    #[test]
    fn agent_hello_refuses_control_characters_in_the_hostname() {
        for hostname in ["café-01", "サーバー", "web-01.example.com", "WEB 01"] {
            assert!(
                check_agent_hello(&agent_hello("debian", hostname)).is_ok(),
                "{hostname}"
            );
        }
        for hostname in [
            "web-01\nApprove here: https://evil.example",
            "web-01\r",
            "\tweb-01",
            "web\u{0}01",
            "web\u{1b}[31m01",
            "web\u{7f}01",
            "web\u{85}01",
        ] {
            let error = check_agent_hello(&agent_hello("debian", hostname)).unwrap_err();
            assert_eq!(Status::from(error).code(), tonic::Code::InvalidArgument);
        }
    }
}
