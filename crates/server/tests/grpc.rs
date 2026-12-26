//! The agent stream over real mTLS on 127.0.0.1.

mod fake_http;
#[path = "../../common/tests/support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::Duration;

use fake_http::FakeHttp;
use monitorflow_common::config::TlsPaths;
use monitorflow_common::proto::v1::agent_service_client::AgentServiceClient;
use monitorflow_common::proto::v1::envelope::Payload;
use monitorflow_common::proto::v1::{
    Command, CommandAcceptance, CommandKindState, DeviceSamples, DiscoveredMount, DiscoveredPort,
    DiscoveredWindowsService, DiscoveryProbes, DiscoveryReport, DiscoverySettings, Envelope,
    Heartbeat, Hello, LogBatch, LogEntry, ProbeConfigAck, ProbeResults, ProbeTestResult,
    RelayMirrors, Sample, SampleBatch, SensorConfigAck, SensorSpecError, ServedMirror,
};
use monitorflow_common::time::Timestamp;
use monitorflow_common::tls::{self, Identity, PeerIdentity, PeerRole};
use monitorflow_common::via::Via;
use monitorflow_common::PROTOCOL_VERSION;
use monitorflow_server::alerting::{AlertStore, Alerts, EngineSettings, LogNotifier};
use monitorflow_server::discovery_settings::Push;
use monitorflow_server::grpc::{
    self, AcceptedHello, AgentStreamService, AllowAllRelayedAgents, DbInventory, DbRelayPolicy,
    DenyRelayedAgents, Inventory, InventoryError, NoInventory, Registry, RelayPolicy,
    StreamSettings,
};
use monitorflow_server::ingest::metrics::decode;
use monitorflow_server::ingest::{
    Ingest, JsonLines, LogRecord, RemoteWrite, Series, Writer, WriterSettings,
};
use monitorflow_server::probes::{ProbeStore, Probes};
use monitorflow_server::sensor_config::{SensorConfigStore, SensorConfigs, WatcherSettings};
use sqlx::PgPool;
use support::{uri_san, Ca, Leaf};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tokio_stream::wrappers::ReceiverStream;
use tonic::{Code, Status, Streaming};
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(5);

fn identity(ca: &Ca, leaf: &Leaf) -> Identity {
    let dir = TempDir::new().unwrap();
    let (ca_cert, cert, key) = support::write(dir.path(), "id", ca, leaf);
    Identity::load(&TlsPaths { ca_cert, cert, key }).unwrap()
}

struct Harness {
    ca: Ca,
    url: String,
    registry: Registry,
    shutdown: tokio::sync::oneshot::Sender<()>,
    server: tokio::task::JoinHandle<Result<(), tonic::transport::Error>>,
}

fn settings() -> StreamSettings {
    StreamSettings {
        hello_timeout: Duration::from_millis(200),
        heartbeat_timeout: TIMEOUT,
        outbound_capacity: 8,
        last_seen_interval: Duration::from_secs(3600),
    }
}

impl Harness {
    async fn start(settings: StreamSettings, policy: Arc<dyn RelayPolicy>) -> Self {
        Self::start_with(settings, policy, Arc::new(NoInventory)).await
    }

    async fn start_with(
        settings: StreamSettings,
        policy: Arc<dyn RelayPolicy>,
        inventory: Arc<dyn Inventory>,
    ) -> Self {
        Self::start_with_ingest(settings, policy, inventory, Ingest::default()).await
    }

    async fn start_with_ingest(
        settings: StreamSettings,
        policy: Arc<dyn RelayPolicy>,
        inventory: Arc<dyn Inventory>,
        ingest: Ingest,
    ) -> Self {
        Self::start_service(|registry| {
            AgentStreamService::new(registry, policy, settings)
                .with_inventory(inventory)
                .with_ingest(ingest)
        })
        .await
    }

    /// Serves the service `make` builds around the harness's registry.
    async fn start_service(make: impl FnOnce(Registry) -> AgentStreamService) -> Self {
        let ca = Ca::new("monitorflow test CA");
        let server = identity(&ca, &ca.server());
        let (_tx, tls_config) = watch::channel(server.server_config(Vec::new()).unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "https://127.0.0.1:{}",
            listener.local_addr().unwrap().port()
        );
        let registry = Registry::default();
        let service = make(registry.clone());
        let (shutdown, stop) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(grpc::serve(listener, tls_config, service, async {
            let _ = stop.await;
        }));
        Self {
            ca,
            url,
            registry,
            shutdown,
            server,
        }
    }

    async fn default() -> Self {
        Self::start(settings(), Arc::new(DenyRelayedAgents)).await
    }

    // `Status` is boxed to keep the `Err` variant small (clippy::result_large_err).
    async fn open(&self, leaf: &Leaf, first: Option<Envelope>) -> Result<Peer, Box<Status>> {
        self.open_via(leaf, None, first).await
    }

    /// [`Self::open`] with the path a relay sends for a forwarded stream.
    async fn open_via(
        &self,
        leaf: &Leaf,
        via: Option<Via>,
        first: Option<Envelope>,
    ) -> Result<Peer, Box<Status>> {
        let config = identity(&self.ca, leaf).client_config().unwrap();
        let channel = tls::connect(&self.url, config, TIMEOUT).await.unwrap();
        let (tx, rx) = mpsc::channel(8);
        if let Some(first) = first {
            tx.send(first).await.unwrap();
        }
        let mut client = AgentServiceClient::new(channel);
        let mut request = tonic::Request::new(ReceiverStream::new(rx));
        if let Some(via) = via {
            via.insert_into(request.metadata_mut());
        }
        let call = client.stream(request);
        let rx = tokio::time::timeout(TIMEOUT, call)
            .await
            .unwrap()
            .map_err(Box::new)?
            .into_inner();
        Ok(Peer { tx, rx })
    }

    async fn wait_until(&self, what: &str, done: impl Fn(&Registry) -> bool) {
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        while !done(&self.registry) {
            assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

struct Peer {
    tx: mpsc::Sender<Envelope>,
    rx: Streaming<Envelope>,
}

impl Peer {
    async fn send(&self, sequence: u64, payload: Payload) {
        let envelope = Envelope {
            sequence,
            payload: Some(payload),
        };
        self.tx.send(envelope).await.unwrap();
    }

    /// Next message from the server, or the status that ended the stream.
    async fn next(&mut self) -> Result<Option<Envelope>, Box<Status>> {
        tokio::time::timeout(TIMEOUT, self.rx.message())
            .await
            .unwrap()
            .map_err(Box::new)
    }
}

fn hello_v(agent_id: &str, version: &str) -> Envelope {
    Envelope {
        sequence: 1,
        payload: Some(Payload::Hello(Hello {
            agent_id: agent_id.into(),
            protocol_version: version.into(),
            agent_version: "0.1.0".into(),
            hostname: format!("{agent_id}.example"),
            os_family: "debian".into(),
            os_version: "debian 12".into(),
            no_package_manager: false,
            command_kinds: Vec::new(),
            system_uuid: String::new(),
            mac_addresses: Vec::new(),
            ..Hello::default()
        })),
    }
}

fn hello(agent_id: &str) -> Option<Envelope> {
    Some(hello_v(agent_id, PROTOCOL_VERSION))
}

fn heartbeat() -> Payload {
    Payload::Heartbeat(Heartbeat { sent_at_unix_ms: 0 })
}

fn refused(result: Result<Peer, Box<Status>>) -> Box<Status> {
    match result {
        Ok(_) => panic!("stream unexpectedly accepted"),
        Err(status) => status,
    }
}

#[tokio::test]
async fn agent_registers_and_disappears_on_disconnect() {
    let h = Harness::default().await;
    let mut peer = h
        .open(&h.ca.client("agent-1", 10), hello("agent-1"))
        .await
        .unwrap();
    let info = h.registry.get(PeerRole::Agent, "agent-1").unwrap();
    assert_eq!(info.role, PeerRole::Agent);
    assert_eq!(info.via_relay, None);
    assert_eq!(info.hostname, "agent-1.example");
    assert_eq!(info.agent_version, "0.1.0");
    assert_eq!(info.last_sequence, 1);
    assert_eq!(h.registry.connected().len(), 1);

    // Closing our side ends the stream cleanly.
    drop(peer.tx);
    assert_eq!(peer.rx.message().await.unwrap(), None);
    assert!(h.registry.get(PeerRole::Agent, "agent-1").is_none());
}

#[tokio::test]
async fn agent_claiming_another_id_is_rejected() {
    let h = Harness::default().await;
    let status = refused(h.open(&h.ca.client("agent-1", 10), hello("agent-2")).await);
    assert_eq!(status.code(), Code::PermissionDenied);
    assert!(status.message().contains("agent-2"), "{status}");
    assert!(h.registry.connected().is_empty());
}

#[tokio::test]
async fn server_role_is_rejected() {
    let h = Harness::default().await;
    let leaf =
        h.ca.leaf("central", vec![uri_san("monitorflow://server/central")], 10);
    let status = refused(h.open(&leaf, hello("central")).await);
    assert_eq!(status.code(), Code::PermissionDenied);
}

#[tokio::test]
async fn missing_or_wrong_first_envelope_is_rejected() {
    let h = Harness::default().await;
    let leaf = h.ca.client("agent-1", 10);
    let status = refused(h.open(&leaf, None).await);
    assert_eq!(status.code(), Code::DeadlineExceeded);
    let not_hello = Envelope {
        sequence: 1,
        payload: Some(heartbeat()),
    };
    let status = refused(h.open(&leaf, Some(not_hello)).await);
    assert_eq!(status.code(), Code::InvalidArgument);
}

#[tokio::test]
async fn other_protocol_major_is_rejected() {
    let h = Harness::default().await;
    let leaf = h.ca.client("agent-1", 10);
    let status = refused(h.open(&leaf, Some(hello_v("agent-1", "2.0"))).await);
    assert_eq!(status.code(), Code::FailedPrecondition);
    assert!(status.message().contains("2.0"), "{status}");
    assert!(status.message().contains(PROTOCOL_VERSION), "{status}");
    // A newer minor of our major is fine.
    h.open(&leaf, Some(hello_v("agent-1", "1.99")))
        .await
        .unwrap();
}

#[tokio::test]
async fn duplicate_connection_replaces_the_old_one() {
    let h = Harness::default().await;
    let mut old = h
        .open(&h.ca.client("agent-1", 10), hello("agent-1"))
        .await
        .unwrap();
    let first = h
        .registry
        .get(PeerRole::Agent, "agent-1")
        .unwrap()
        .connection;
    let mut new = h
        .open(&h.ca.client("agent-1", 11), hello("agent-1"))
        .await
        .unwrap();
    let second = h
        .registry
        .get(PeerRole::Agent, "agent-1")
        .unwrap()
        .connection;
    assert_ne!(first, second);

    // The old stream is closed, and its teardown left the new entry alone.
    assert_eq!(old.next().await.unwrap_err().code(), Code::Aborted);
    assert_eq!(
        h.registry
            .get(PeerRole::Agent, "agent-1")
            .unwrap()
            .connection,
        second
    );
    assert_eq!(h.registry.connected().len(), 1);

    // The new stream is the one that receives.
    let command = Envelope {
        sequence: 1,
        payload: Some(Payload::Command(Command::default())),
    };
    h.registry
        .send(PeerRole::Agent, "agent-1", command.clone())
        .await
        .unwrap();
    assert_eq!(new.next().await.unwrap(), Some(command));
}

#[tokio::test]
async fn a_relay_with_the_id_of_an_agent_does_not_replace_it() {
    let h = Harness::default().await;
    let mut agent = h
        .open(&h.ca.client("web-01", 10), hello("web-01"))
        .await
        .unwrap();
    let before = h.registry.get(PeerRole::Agent, "web-01").unwrap();
    let mut relay = h
        .open(&h.ca.relay("web-01", 11), hello("web-01"))
        .await
        .unwrap();
    let own = h.registry.get(PeerRole::Relay, "web-01").unwrap();
    assert_ne!(own.connection, before.connection);
    assert_eq!(h.registry.connected().len(), 2);

    // The agent's stream is still its own: it is heard, and what the
    // server sends to the agent reaches it and not the relay.
    agent.send(2, heartbeat()).await;
    h.wait_until("the agent's heartbeat", |r| {
        r.get(PeerRole::Agent, "web-01")
            .is_some_and(|p| p.connection == before.connection && p.last_sequence == 2)
    })
    .await;
    let command = h.registry.envelope(Payload::Command(Command {
        agent_id: "web-01".into(),
        ..Command::default()
    }));
    h.registry
        .send(PeerRole::Agent, "web-01", command.clone())
        .await
        .unwrap();
    assert_eq!(agent.next().await.unwrap(), Some(command));

    // And the other way: a second connection of the relay replaces the
    // relay's, never the agent's.
    let _again = h
        .open(&h.ca.relay("web-01", 12), hello("web-01"))
        .await
        .unwrap();
    assert_eq!(relay.next().await.unwrap_err().code(), Code::Aborted);
    agent.send(3, heartbeat()).await;
    h.wait_until("the agent after the relay reconnected", |r| {
        r.get(PeerRole::Agent, "web-01")
            .is_some_and(|p| p.connection == before.connection && p.last_sequence == 3)
    })
    .await;
}

#[tokio::test]
async fn revoking_a_relay_closes_the_streams_of_relays_behind_it() {
    let h = Harness::start(settings(), Arc::new(AllowAllRelayedAgents)).await;
    let r0 = h.ca.relay("r0", 10);
    let _own = h.open(&r0, hello("r0")).await.unwrap();
    // r0 -> r1 -> x: both streams run on r0's connection.
    let r1 = PeerIdentity::new(PeerRole::Relay, "r1").unwrap();
    let mut chained = h
        .open_via(&r0, Some(Via::origin(r1.clone())), hello("r1"))
        .await
        .unwrap();
    let x = PeerIdentity::new(PeerRole::Agent, "x").unwrap();
    let via = Via::extend(Some(Via::origin(x)), &r1).unwrap();
    let mut grandchild = h.open_via(&r0, Some(via), hello("x")).await.unwrap();
    let mut direct = h.open(&h.ca.client("y", 11), hello("y")).await.unwrap();

    let info = h.registry.get(PeerRole::Agent, "x").unwrap();
    assert_eq!(info.via_relay.as_deref(), Some("r1"));
    assert_eq!(info.relay_path, ["r0", "r1"]);
    assert_eq!(
        h.registry.get(PeerRole::Relay, "r1").unwrap().relay_path,
        ["r0"]
    );

    // An agent named r0 is someone else: nothing of the relay closes.
    assert_eq!(
        h.registry
            .close(PeerRole::Agent, "r0", grpc::CloseReason::Revoked),
        0
    );
    assert_eq!(
        h.registry
            .close(PeerRole::Relay, "r0", grpc::CloseReason::Revoked),
        3
    );
    for stream in [&mut chained, &mut grandchild] {
        let status = stream.next().await.unwrap_err();
        assert_eq!(status.code(), Code::PermissionDenied, "{status}");
    }
    assert!(h.registry.get(PeerRole::Agent, "x").is_none());
    direct.send(2, heartbeat()).await;
    h.wait_until("the direct agent stays", |r| {
        r.get(PeerRole::Agent, "y")
            .is_some_and(|p| p.last_sequence == 2)
    })
    .await;
    assert!(
        tokio::time::timeout(Duration::from_millis(100), direct.next())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn silent_peer_is_removed_after_heartbeat_timeout() {
    let settings = StreamSettings {
        heartbeat_timeout: Duration::from_millis(300),
        ..settings()
    };
    let h = Harness::start(settings, Arc::new(DenyRelayedAgents)).await;
    let mut peer = h
        .open(&h.ca.client("agent-1", 10), hello("agent-1"))
        .await
        .unwrap();
    // Heartbeats keep it alive past the timeout...
    for sequence in 2..6 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        peer.send(sequence, heartbeat()).await;
    }
    h.wait_until("last heartbeat", |r| {
        r.get(PeerRole::Agent, "agent-1").unwrap().last_sequence == 5
    })
    .await;
    // ...and silence closes it.
    assert_eq!(
        peer.next().await.unwrap_err().code(),
        Code::DeadlineExceeded
    );
    assert!(h.registry.get(PeerRole::Agent, "agent-1").is_none());
}

#[tokio::test]
async fn stale_sequence_numbers_are_ignored() {
    let h = Harness::default().await;
    let peer = h
        .open(&h.ca.client("agent-1", 10), hello("agent-1"))
        .await
        .unwrap();
    let batch = |n| {
        Payload::Samples(SampleBatch {
            samples: vec![Sample::default(); n],
        })
    };
    peer.send(2, batch(3)).await;
    peer.send(2, batch(5)).await; // duplicate
    peer.send(1, heartbeat()).await; // older than the last one
    peer.send(4, heartbeat()).await;
    h.wait_until("sequence 4", |r| {
        r.get(PeerRole::Agent, "agent-1").unwrap().last_sequence == 4
    })
    .await;
    let counters = h.registry.get(PeerRole::Agent, "agent-1").unwrap().counters;
    assert_eq!(counters.stale_sequences, 2);
    assert_eq!(counters.sample_batches, 1);
    assert_eq!(counters.samples, 3);
}

#[tokio::test]
async fn registry_send_reaches_the_client() {
    let h = Harness::default().await;
    let mut peer = h
        .open(&h.ca.client("agent-1", 10), hello("agent-1"))
        .await
        .unwrap();
    let command = Envelope {
        sequence: 42,
        payload: Some(Payload::Command(Command {
            command_id: "cmd-1".into(),
            ..Command::default()
        })),
    };
    h.registry
        .send(PeerRole::Agent, "agent-1", command.clone())
        .await
        .unwrap();
    assert_eq!(peer.next().await.unwrap(), Some(command));
}

#[tokio::test]
async fn relay_speaks_for_itself_and_others_only_if_allowed() {
    let h = Harness::default().await;
    let _relay = h
        .open(&h.ca.relay("relay-1", 10), hello("relay-1"))
        .await
        .unwrap();
    assert_eq!(
        h.registry.get(PeerRole::Relay, "relay-1").unwrap().role,
        PeerRole::Relay
    );
    let status = refused(h.open(&h.ca.relay("relay-1", 11), hello("agent-9")).await);
    assert_eq!(status.code(), Code::PermissionDenied);

    let h = Harness::start(settings(), Arc::new(AllowAllRelayedAgents)).await;
    let _relay = h
        .open(&h.ca.relay("relay-1", 10), hello("agent-9"))
        .await
        .unwrap();
    let info = h.registry.get(PeerRole::Agent, "agent-9").unwrap();
    assert_eq!(info.role, PeerRole::Agent);
    assert_eq!(info.via_relay.as_deref(), Some("relay-1"));
}

#[tokio::test]
async fn shutdown_closes_streams_and_stops_serving() {
    let h = Harness::default().await;
    let mut peer = h
        .open(&h.ca.client("agent-1", 10), hello("agent-1"))
        .await
        .unwrap();
    h.shutdown.send(()).unwrap();
    assert_eq!(peer.next().await.unwrap_err().code(), Code::Unavailable);
    assert!(h.registry.connected().is_empty());
    let _keep = peer;
    let served = tokio::time::timeout(TIMEOUT, h.server).await.unwrap();
    served.unwrap().unwrap();
}

#[tokio::test]
async fn agent_hello_without_a_valid_os_family_is_rejected() {
    let h = Harness::start(settings(), Arc::new(AllowAllRelayedAgents)).await;
    for os_family in ["", "macos"] {
        let mut envelope = hello_v("agent-1", PROTOCOL_VERSION);
        if let Some(Payload::Hello(hello)) = envelope.payload.as_mut() {
            hello.os_family = os_family.into();
        }
        let status = refused(
            h.open(&h.ca.client("agent-1", 10), Some(envelope.clone()))
                .await,
        );
        assert_eq!(status.code(), Code::InvalidArgument);
        assert!(status.message().contains("os_family"), "{status}");
        // Also when a relay forwards it...
        if let Some(Payload::Hello(hello)) = envelope.payload.as_mut() {
            hello.agent_id = "agent-9".into();
        }
        let status = refused(h.open(&h.ca.relay("relay-1", 10), Some(envelope)).await);
        assert_eq!(status.code(), Code::InvalidArgument);
    }
    // ...but a relay's own Hello has no OS to report.
    let mut own = hello_v("relay-1", PROTOCOL_VERSION);
    if let Some(Payload::Hello(hello)) = own.payload.as_mut() {
        hello.os_family.clear();
    }
    h.open(&h.ca.relay("relay-1", 11), Some(own)).await.unwrap();
    assert!(h.registry.get(PeerRole::Agent, "agent-1").is_none());
}

/// Puts every peer in one site, without a database.
struct OneSite(&'static str);

#[tonic::async_trait]
impl Inventory for OneSite {
    async fn hello(&self, _hello: AcceptedHello<'_>) -> Result<String, InventoryError> {
        Ok(self.0.to_owned())
    }

    async fn seen(&self, _role: PeerRole, _ids: &[String]) -> Result<(), InventoryError> {
        Ok(())
    }
}

/// Writers to a fake VictoriaMetrics and VictoriaLogs.
struct Storage {
    fake: FakeHttp,
    metrics: Writer<Series>,
    events: Writer<LogRecord>,
}

impl Storage {
    async fn start() -> Self {
        let fake = FakeHttp::start().await;
        let settings = WriterSettings {
            flush_interval: Duration::from_millis(20),
            ..WriterSettings::default()
        };
        let metrics = Writer::spawn(RemoteWrite::new(&fake.url).unwrap(), settings.clone());
        let events = Writer::spawn(JsonLines::new(&fake.url).unwrap(), settings);
        Self {
            fake,
            metrics,
            events,
        }
    }

    fn ingest(&self) -> Ingest {
        Ingest {
            metrics: Some(self.metrics.queue()),
            events: Some(self.events.queue()),
            virt: None,
        }
    }

    /// Label sets of every series written so far.
    fn series(&self) -> Vec<Vec<(String, String)>> {
        let mut series = Vec::new();
        for request in self.fake.received() {
            if request.path_and_query == "/api/v1/write" {
                for ts in decode(&request.body).unwrap().timeseries {
                    series.push(ts.labels.into_iter().map(|l| (l.name, l.value)).collect());
                }
            }
        }
        series
    }

    async fn wait_for_series(&self, n: usize) -> Vec<Vec<(String, String)>> {
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        loop {
            let series = self.series();
            if series.len() >= n {
                return series;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{n} series never arrived"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// The JSON log lines written so far.
    fn events(&self) -> Vec<serde_json::Value> {
        self.fake
            .received()
            .iter()
            .filter(|r| r.path_and_query.starts_with("/insert/jsonline"))
            .flat_map(|r| {
                std::str::from_utf8(&r.body)
                    .unwrap()
                    .lines()
                    .map(|l| serde_json::from_str(l).unwrap())
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    async fn wait_for_events(&self, n: usize) -> Vec<serde_json::Value> {
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        loop {
            let events = self.events();
            if events.len() >= n {
                return events;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{n} events never arrived"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

fn samples(entries: &[(&str, &[(&str, &str)])]) -> Payload {
    let now = Timestamp::now().as_millisecond();
    Payload::Samples(SampleBatch {
        samples: entries
            .iter()
            .map(|(sensor, labels)| Sample {
                sensor: sensor.to_string(),
                instance: "/".into(),
                timestamp_unix_ms: now,
                value: 1.0,
                labels: labels
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            })
            .collect(),
    })
}

fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[tokio::test]
async fn samples_are_written_with_the_identity_of_the_stream() {
    let storage = Storage::start().await;
    let h = Harness::start_with_ingest(
        settings(),
        Arc::new(AllowAllRelayedAgents),
        Arc::new(OneSite("paris")),
        storage.ingest(),
    )
    .await;
    let agent = h
        .open(&h.ca.client("agent-1", 10), hello("agent-1"))
        .await
        .unwrap();
    agent
        .send(
            2,
            samples(&[
                ("disk_free_bytes", &[("device", "sda")]),
                // Forged identity labels drop the sample.
                ("disk_free_bytes", &[("peer", "agent-9")]),
                ("disk_free_bytes", &[("site", "lyon")]),
                ("Not-A-Sensor", &[]),
            ]),
        )
        .await;
    let series = storage.wait_for_series(1).await;
    assert_eq!(
        series,
        [owned(&[
            ("__name__", "monitorflow_disk_free_bytes"),
            ("device", "sda"),
            ("instance", "/"),
            ("peer", "agent-1"),
            ("site", "paris"),
        ])]
    );
    h.wait_until("invalid samples counted", |r| {
        r.get(PeerRole::Agent, "agent-1")
            .unwrap()
            .counters
            .invalid_samples
            == 3
    })
    .await;
    let counters = h.registry.get(PeerRole::Agent, "agent-1").unwrap().counters;
    assert_eq!((counters.samples, counters.dropped_samples), (4, 0));

    // Behind a relay, the series belong to the agent the relay speaks for.
    let relayed = h
        .open(&h.ca.relay("relay-1", 11), hello("agent-2"))
        .await
        .unwrap();
    relayed.send(2, samples(&[("cpu", &[])])).await;
    let series = storage.wait_for_series(2).await;
    assert!(
        series[1].contains(&("peer".to_string(), "agent-2".to_string())),
        "{series:?}"
    );

    drop(agent);
    let events = storage.wait_for_events(3).await;
    assert_eq!(events[0]["event"], "peer.connect");
    assert_eq!(events[0]["peer"], "agent-1");
    assert_eq!(events[0]["site"], "paris");
    assert_eq!(events[0]["role"], "agent");
    assert_eq!(events[1]["relay"], "relay-1");
    assert_eq!(events[2]["event"], "peer.disconnect");
    assert_eq!(events[2]["peer"], "agent-1");
    assert_eq!(events[2]["reason"], "closed");

    let stats = storage.metrics.shutdown(TIMEOUT).await;
    assert_eq!((stats.written, stats.rejected), (2, 3));
}

#[tokio::test]
async fn log_lines_are_written_with_the_identity_of_the_stream() {
    let storage = Storage::start().await;
    let h = Harness::start_with_ingest(
        settings(),
        Arc::new(AllowAllRelayedAgents),
        Arc::new(OneSite("paris")),
        storage.ingest(),
    )
    .await;
    let agent = h
        .open(&h.ca.client("agent-1", 10), hello("agent-1"))
        .await
        .unwrap();
    let now = Timestamp::now().as_millisecond();
    let line = |message: &str, source: &str| LogEntry {
        timestamp_unix_ms: now,
        message: message.into(),
        priority: 3,
        unit: "nginx.service".into(),
        source: source.into(),
        ..LogEntry::default()
    };
    agent
        .send(
            2,
            Payload::Logs(LogBatch {
                entries: vec![
                    line("token=abcdefabcdefabcdef1234 refused", "journal"),
                    // Not a source the server knows: dropped.
                    line("x", "other"),
                ],
                rate_limited: 3,
            }),
        )
        .await;
    // The connect event, the agent's drop notice, then its line.
    let events = storage.wait_for_events(3).await;
    assert_eq!(events[0]["event"], "peer.connect");
    assert_eq!(
        events[1]["_msg"],
        "The agent dropped 3 log lines: they came faster than 10 a second."
    );
    let line = &events[2];
    assert_eq!(
        (line["peer"].as_str(), line["site"].as_str()),
        (Some("agent-1"), Some("paris"))
    );
    assert_eq!(
        (line["source"].as_str(), line["priority"].as_str()),
        (Some("journal"), Some("3"))
    );
    assert_eq!(line["unit"], "nginx.service");
    let message = line["_msg"].as_str().unwrap();
    assert!(
        message.starts_with("token=[REDACTED") && !message.contains("abcdef"),
        "{message}"
    );
    h.wait_until("log lines counted", |r| {
        let counters = r.get(PeerRole::Agent, "agent-1").unwrap().counters;
        (counters.log_lines, counters.dropped_log_lines) == (2, 1)
    })
    .await;
}

/// Marks every test in the block as ignored when `DATABASE_URL` is unset.
macro_rules! db_tests {
    ($($item:item)*) => {
        $(
            #[cfg_attr(
                not(db_tests),
                ignore = "DATABASE_URL is not set; run `docker compose -f deploy/docker-compose.dev.yml up -d postgres` and export DATABASE_URL from .env.example"
            )]
            $item
        )*
    };
}

async fn site(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO sites (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// A consumed agent enrollment token, as `Enroller::enroll` leaves it.
async fn enrolled(pool: &PgPool, peer_id: &str, site_id: Uuid) {
    sqlx::query(
        "INSERT INTO enrollment_tokens
             (token_hash, role, peer_id, site_id, expires_at, used_at, used_by_peer_id)
         VALUES (sha256(gen_random_uuid()::text::bytea), 'agent', $1, $2,
                 now() + interval '1 hour', clock_timestamp(), $1)",
    )
    .bind(peer_id)
    .bind(site_id)
    .execute(pool)
    .await
    .unwrap();
}

#[derive(Debug, sqlx::FromRow)]
struct ServerRow {
    id: Uuid,
    site_id: Uuid,
    relay_id: Option<Uuid>,
    hostname: String,
    os_family: String,
    os_version: Option<String>,
    agent_version: Option<String>,
    last_seen_at: Option<Timestamp>,
}

async fn server_row(pool: &PgPool, peer_id: &str) -> Option<ServerRow> {
    sqlx::query_as(
        "SELECT id, site_id, relay_id, hostname, os_family, os_version, agent_version, last_seen_at
         FROM servers WHERE peer_id = $1",
    )
    .bind(peer_id)
    .fetch_optional(pool)
    .await
    .unwrap()
}

async fn audit_count(pool: &PgPool, action: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = $1")
        .bind(action)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn db_harness(pool: &PgPool, settings: StreamSettings) -> Harness {
    Harness::start_with(
        settings,
        Arc::new(DbRelayPolicy::new(pool.clone())),
        Arc::new(DbInventory::new(pool.clone())),
    )
    .await
}

/// The next `DiscoverySettings` the server sends `peer`, past the rest.
async fn next_settings(peer: &mut Peer) -> DiscoverySettings {
    loop {
        if let Some(Payload::DiscoverySettings(settings)) =
            peer.next().await.unwrap().unwrap().payload
        {
            return settings;
        }
    }
}

fn with_hello(agent_id: &str, edit: impl FnOnce(&mut Hello)) -> Option<Envelope> {
    let mut envelope = hello_v(agent_id, PROTOCOL_VERSION);
    if let Some(Payload::Hello(hello)) = envelope.payload.as_mut() {
        edit(hello);
    }
    Some(envelope)
}

db_tests! {
    #[sqlx::test]
    async fn hello_creates_then_updates_the_server_row_in_its_site(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let lyon = site(&pool, "lyon").await;
        enrolled(&pool, "agent-1", paris).await;
        let h = db_harness(&pool, settings()).await;

        let peer = h.open(&h.ca.client("agent-1", 10), hello("agent-1")).await.unwrap();
        let row = server_row(&pool, "agent-1").await.unwrap();
        assert_eq!(row.site_id, paris);
        assert_eq!(row.relay_id, None);
        assert_eq!(row.hostname, "agent-1.example");
        assert_eq!(row.os_family, "debian");
        assert_eq!(row.os_version.as_deref(), Some("debian 12"));
        assert_eq!(row.agent_version.as_deref(), Some("0.1.0"));
        assert!(row.last_seen_at.is_some());
        assert_eq!(audit_count(&pool, "server.create").await, 1);
        drop(peer);

        // A later token for another site does not move an existing row.
        enrolled(&pool, "agent-1", lyon).await;
        let second = with_hello("agent-1", |hello| {
            hello.hostname = "web-1".into();
            hello.os_family = "rhel".into();
            hello.os_version = String::new();
            hello.agent_version = "0.2.0".into();
        });
        let _peer = h.open(&h.ca.client("agent-1", 11), second).await.unwrap();
        let updated = server_row(&pool, "agent-1").await.unwrap();
        assert_eq!(updated.id, row.id);
        assert_eq!(updated.site_id, paris);
        assert_eq!(updated.hostname, "web-1");
        assert_eq!(updated.os_family, "rhel");
        assert_eq!(updated.os_version, None);
        assert_eq!(updated.agent_version.as_deref(), Some("0.2.0"));
        assert!(updated.last_seen_at >= row.last_seen_at);
        assert_eq!(audit_count(&pool, "server.create").await, 1);

        // Windows agents (ADR-0047).
        let windows = with_hello("agent-1", |hello| {
            hello.hostname = "WIN-01".into();
            hello.os_family = "windows".into();
            hello.os_version = "Windows Server 2022 Datacenter 21H2 build 20348.2849".into();
        });
        let _peer = h.open(&h.ca.client("agent-1", 12), windows).await.unwrap();
        let updated = server_row(&pool, "agent-1").await.unwrap();
        assert_eq!(updated.os_family, "windows");
        assert_eq!(updated.hostname, "WIN-01");
    }

    #[sqlx::test]
    async fn any_linux_connects_and_stores_whether_it_takes_package_updates(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        enrolled(&pool, "agent-1", paris).await;
        let h = db_harness(&pool, settings()).await;
        let package_updates = || async {
            let stored: bool =
                sqlx::query_scalar("SELECT package_updates FROM servers WHERE peer_id = 'agent-1'")
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            stored
        };

        // An unknown distribution (ADR-0063).
        let alpine = with_hello("agent-1", |hello| {
            hello.os_family = "linux".into();
            hello.os_version = "alpine 3.20".into();
            hello.no_package_manager = true;
        });
        let _peer = h.open(&h.ca.client("agent-1", 10), alpine).await.unwrap();
        assert_eq!(server_row(&pool, "agent-1").await.unwrap().os_family, "linux");
        assert!(!package_updates().await);

        // An agent before ADR-0063 leaves the flag false: a known family counts.
        let _peer = h.open(&h.ca.client("agent-1", 11), hello("agent-1")).await.unwrap();
        assert!(package_updates().await);

        // A known family on an image-based host, without its tools.
        let image = with_hello("agent-1", |hello| hello.no_package_manager = true);
        let _peer = h.open(&h.ca.client("agent-1", 12), image).await.unwrap();
        assert_eq!(server_row(&pool, "agent-1").await.unwrap().os_family, "debian");
        assert!(!package_updates().await);

        // The family alone is enough, should a relay have dropped the flag.
        let linux = with_hello("agent-1", |hello| hello.os_family = "linux".into());
        let _peer = h.open(&h.ca.client("agent-1", 13), linux).await.unwrap();
        assert!(!package_updates().await);
    }

    /// ADR-0076: each Hello replaces the report, and no report is unknown.
    #[sqlx::test]
    async fn stores_what_the_agent_says_about_commands(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        enrolled(&pool, "agent-1", paris).await;
        let h = db_harness(&pool, settings()).await;
        let stored = || async {
            let stored: Option<serde_json::Value> =
                sqlx::query_scalar("SELECT command_kinds FROM servers WHERE peer_id = 'agent-1'")
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            stored
        };
        let reporting = |shell: CommandAcceptance| {
            with_hello("agent-1", move |hello| {
                hello.command_kinds = vec![CommandKindState {
                    kind: "shell".into(),
                    acceptance: shell.into(),
                }];
            })
        };

        // A 0.1.0 agent creates its row without a report.
        let _peer = h.open(&h.ca.client("agent-1", 10), hello("agent-1")).await.unwrap();
        assert_eq!(stored().await, None);

        // It updated, with the opt-in off.
        let off = reporting(CommandAcceptance::Disabled);
        let _peer = h.open(&h.ca.client("agent-1", 11), off).await.unwrap();
        assert_eq!(stored().await, Some(serde_json::json!({"shell": "off"})));

        // The administrator allowed commands: the agent restarted and said so.
        let on = reporting(CommandAcceptance::Accepted);
        let _peer = h.open(&h.ca.client("agent-1", 12), on).await.unwrap();
        assert_eq!(stored().await, Some(serde_json::json!({"shell": "accepted"})));

        // Behind an old relay, or back on an old agent, it is unknown again,
        // not what it last said.
        let _peer = h.open(&h.ca.client("agent-1", 13), hello("agent-1")).await.unwrap();
        assert_eq!(stored().await, None);

        // Nothing this server knows: a report, but unknown for every kind.
        let future = with_hello("agent-1", |hello| {
            hello.command_kinds = vec![CommandKindState {
                kind: "reboot".into(),
                acceptance: 7,
            }];
        });
        let _peer = h.open(&h.ca.client("agent-1", 14), future).await.unwrap();
        assert_eq!(stored().await, Some(serde_json::json!({})));
    }

    /// ADR-0093: what identifies the machine to Proxmox, cleaned up, and
    /// never a reason to refuse the agent.
    #[sqlx::test]
    async fn stores_the_hardware_the_agent_reports(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        enrolled(&pool, "agent-1", paris).await;
        let h = db_harness(&pool, settings()).await;
        let stored = || async {
            let row: (Option<uuid::Uuid>, Vec<String>) = sqlx::query_as(
                "SELECT system_uuid, mac_addresses FROM servers WHERE peer_id = 'agent-1'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            row
        };
        let vm = with_hello("agent-1", |hello| {
            hello.system_uuid = "1B3E2F80-6C0A-4E1B-9C3D-2A4B5C6D7E8F".into();
            hello.mac_addresses = vec![
                "BC:24:11:00:00:01".into(),
                "bc:24:11:00:00:01".into(),
                "00:00:00:00:00:00".into(),
                "not a mac".into(),
            ];
        });
        let _peer = h.open(&h.ca.client("agent-1", 10), vm).await.unwrap();
        let (uuid, macs) = stored().await;
        assert_eq!(uuid.unwrap().to_string(), "1b3e2f80-6c0a-4e1b-9c3d-2a4b5c6d7e8f");
        assert_eq!(macs, ["bc:24:11:00:00:01"]);

        // Garbage is dropped, and an older agent reports nothing.
        let odd = with_hello("agent-1", |hello| hello.system_uuid = "Not Settable".into());
        let _peer = h.open(&h.ca.client("agent-1", 11), odd).await.unwrap();
        assert_eq!(stored().await, (None, Vec::new()));
    }

    #[sqlx::test]
    async fn unenrolled_or_invalid_agents_get_no_row(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let h = db_harness(&pool, settings()).await;
        let status = refused(h.open(&h.ca.client("agent-1", 10), hello("agent-1")).await);
        assert_eq!(status.code(), Code::PermissionDenied);
        assert!(status.message().contains("not enrolled"), "{status}");

        enrolled(&pool, "agent-1", paris).await;
        let bad = with_hello("agent-1", |hello| hello.os_family = "arch".into());
        let status = refused(h.open(&h.ca.client("agent-1", 10), bad).await);
        assert_eq!(status.code(), Code::InvalidArgument);
        assert!(server_row(&pool, "agent-1").await.is_none());
        assert!(h.registry.connected().is_empty());
    }

    #[sqlx::test]
    async fn revoked_rows_refuse_valid_certificates(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        enrolled(&pool, "agent-1", paris).await;
        sqlx::query("INSERT INTO relays (peer_id, site_id, name) VALUES ('relay-1', $1, 'relay-1')")
            .bind(paris)
            .execute(&pool)
            .await
            .unwrap();
        let h = db_harness(&pool, settings()).await;
        drop(h.open(&h.ca.client("agent-1", 10), hello("agent-1")).await.unwrap());
        drop(h.open(&h.ca.relay("relay-1", 10), hello("relay-1")).await.unwrap());

        sqlx::query("UPDATE servers SET revoked_at = now()").execute(&pool).await.unwrap();
        sqlx::query("UPDATE relays SET revoked_at = now()").execute(&pool).await.unwrap();
        for (leaf, id) in [(h.ca.client("agent-1", 11), "agent-1"), (h.ca.relay("relay-1", 11), "relay-1")] {
            let status = refused(h.open(&leaf, hello(id)).await);
            assert_eq!(status.code(), Code::PermissionDenied);
            assert!(status.message().contains("revoked"), "{status}");
        }
        // A relay with no row at all is not enrolled.
        let status = refused(h.open(&h.ca.relay("relay-2", 10), hello("relay-2")).await);
        assert!(status.message().contains("not enrolled"), "{status}");
    }

    #[sqlx::test]
    async fn last_seen_at_is_written_at_most_once_per_interval(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        enrolled(&pool, "agent-1", paris).await;
        enrolled(&pool, "agent-2", paris).await;
        let set_old = || async {
            sqlx::query("UPDATE servers SET last_seen_at = '2020-01-01T00:00:00Z'")
                .execute(&pool)
                .await
                .unwrap();
        };
        let old = "2020-01-01T00:00:00Z".parse::<Timestamp>().unwrap();

        // An hour between writes: heartbeats do not touch the row.
        let h = db_harness(&pool, settings()).await;
        let peer = h.open(&h.ca.client("agent-1", 10), hello("agent-1")).await.unwrap();
        set_old().await;
        for sequence in 2..12 {
            peer.send(sequence, heartbeat()).await;
        }
        h.wait_until("heartbeats", |r| r.get(PeerRole::Agent, "agent-1").unwrap().last_sequence == 11).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(server_row(&pool, "agent-1").await.unwrap().last_seen_at, Some(old));

        // No minimum interval: the next heartbeat writes it.
        let h = db_harness(&pool, StreamSettings { last_seen_interval: Duration::ZERO, ..settings() }).await;
        let peer = h.open(&h.ca.client("agent-2", 10), hello("agent-2")).await.unwrap();
        set_old().await;
        peer.send(2, heartbeat()).await;
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        while server_row(&pool, "agent-2").await.unwrap().last_seen_at == Some(old) {
            assert!(tokio::time::Instant::now() < deadline, "last_seen_at never updated");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[sqlx::test]
    async fn series_get_the_site_of_the_inventory_row(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        enrolled(&pool, "agent-1", paris).await;
        let storage = Storage::start().await;
        let h = Harness::start_with_ingest(
            settings(),
            Arc::new(DbRelayPolicy::new(pool.clone())),
            Arc::new(DbInventory::new(pool.clone())),
            storage.ingest(),
        )
        .await;
        // First Hello creates the row, the second reads it back.
        for sequence in [10, 20] {
            let peer = h.open(&h.ca.client("agent-1", 10), hello("agent-1")).await.unwrap();
            peer.send(sequence, samples(&[("cpu", &[])])).await;
            let series = storage.wait_for_series(sequence as usize / 10).await;
            let last = series.last().unwrap();
            assert!(last.contains(&("site".to_string(), "paris".to_string())), "{last:?}");
        }
    }

    #[sqlx::test]
    async fn relayed_agent_gets_its_row_with_the_relay(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let lyon = site(&pool, "lyon").await;
        let relay_id: Uuid = sqlx::query_scalar(
            "INSERT INTO relays (peer_id, site_id, name) VALUES ('relay-1', $1, 'relay-1') RETURNING id",
        )
        .bind(paris)
        .fetch_one(&pool)
        .await
        .unwrap();
        enrolled(&pool, "agent-1", paris).await;
        enrolled(&pool, "agent-2", lyon).await;
        let h = db_harness(&pool, settings()).await;

        // First Hello through the relay: the agent has no row yet.
        let _peer = h.open(&h.ca.relay("relay-1", 10), hello("agent-1")).await.unwrap();
        let row = server_row(&pool, "agent-1").await.unwrap();
        assert_eq!((row.site_id, row.relay_id), (paris, Some(relay_id)));
        assert_eq!(h.registry.get(PeerRole::Agent, "agent-1").unwrap().via_relay.as_deref(), Some("relay-1"));

        // An agent of another site is refused and gets no row.
        let status = refused(h.open(&h.ca.relay("relay-1", 11), hello("agent-2")).await);
        assert_eq!(status.code(), Code::PermissionDenied);
        assert!(server_row(&pool, "agent-2").await.is_none());

        // Connecting directly clears the relay.
        let _direct = h.open(&h.ca.client("agent-1", 10), hello("agent-1")).await.unwrap();
        assert_eq!(server_row(&pool, "agent-1").await.unwrap().relay_id, None);
    }

    #[sqlx::test]
    async fn sensor_config_is_sent_after_hello_and_again_on_change(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        enrolled(&pool, "agent-1", paris).await;
        let watcher = WatcherSettings { poll_interval: Duration::from_millis(50), ..WatcherSettings::default() };
        let h = Harness::start_service(|registry| {
            let configs = SensorConfigs::spawn(SensorConfigStore::new(pool.clone()), registry.clone(), watcher);
            AgentStreamService::new(registry, Arc::new(DbRelayPolicy::new(pool.clone())), settings())
                .with_inventory(Arc::new(DbInventory::new(pool.clone())))
                .with_sensor_configs(configs)
        })
        .await;
        let config = |envelope: Option<Envelope>| match envelope.and_then(|e| e.payload) {
            Some(Payload::SensorConfig(config)) => config,
            other => panic!("expected a SensorConfig, got {other:?}"),
        };

        // The first message after Hello: the built-in defaults.
        let mut peer = h.open(&h.ca.client("agent-1", 10), hello("agent-1")).await.unwrap();
        let first = config(peer.next().await.unwrap());
        let kinds: Vec<_> = first.sensors.iter().map(|s| s.kind.as_str()).collect();
        assert_eq!(kinds, ["cpu", "disk", "diskio", "memory", "net"]);
        assert_eq!(first.revision, 0);
        assert_eq!(h.registry.get(PeerRole::Agent, "agent-1").unwrap().sensor_revision_sent, Some(0));

        // A change in the database reaches the stream without a reconnect.
        sqlx::query(
            "INSERT INTO sensor_configs (site_id, kind, name, instance, interval_ms, params)
             VALUES ($1, 'port', 'port', '22', 10000, '{\"port\": 22}')",
        )
        .bind(paris)
        .execute(&pool)
        .await
        .unwrap();
        let second = config(peer.next().await.unwrap());
        assert!(second.revision > first.revision);
        let port = second.sensors.iter().find(|s| s.kind == "port").unwrap();
        assert_eq!((port.instance.as_str(), port.interval_ms), ("22", 10_000));
        assert_eq!(port.params["port"], "22");

        // The acknowledgement is recorded on the row and in the registry.
        let ack = SensorConfigAck {
            revision: second.revision,
            errors: vec![SensorSpecError { name: "port".into(), instance: "22".into(), message: "refused".into() }],
        };
        peer.send(2, Payload::SensorConfigAck(ack)).await;
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        loop {
            let applied: Option<i64> =
                sqlx::query_scalar("SELECT sensor_revision_applied FROM servers WHERE peer_id = 'agent-1'")
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            if applied == Some(second.revision as i64) {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "ack never recorded");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let problems: serde_json::Value = sqlx::query_scalar("SELECT sensor_problems FROM servers WHERE peer_id = 'agent-1'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(problems, serde_json::json!([{"name": "port", "instance": "22", "message": "refused"}]));
        let info = h.registry.get(PeerRole::Agent, "agent-1").unwrap();
        assert_eq!(info.sensor_revision_applied, Some(second.revision));
        assert_eq!(info.sensor_revision_sent, Some(second.revision));

        // Nothing more while the revision stays the same.
        assert!(tokio::time::timeout(Duration::from_millis(300), peer.rx.message()).await.is_err());

        // A reconnect gets the current configuration again.
        drop(peer);
        let mut again = h.open(&h.ca.client("agent-1", 11), hello("agent-1")).await.unwrap();
        assert_eq!(config(again.next().await.unwrap()), second);
    }

    #[sqlx::test]
    async fn relays_report_their_mirrors_and_agents_cannot(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        sqlx::query("INSERT INTO relays (peer_id, site_id, name) VALUES ('relay-1', $1, 'relay-1')")
            .bind(paris)
            .execute(&pool)
            .await
            .unwrap();
        enrolled(&pool, "agent-1", paris).await;
        let h = db_harness(&pool, settings()).await;
        let report = |url: &str, family: &str| RelayMirrors {
            public_url: url.into(),
            mirrors: vec![ServedMirror {
                family: family.into(),
                name: "debian-12".into(),
                current: "s1".into(),
                snapshots: vec!["s1".into()],
            }],
        };
        let url = || async {
            sqlx::query_scalar::<_, Option<String>>("SELECT mirror_url FROM relays WHERE peer_id = 'relay-1'")
                .fetch_one(&pool)
                .await
                .unwrap()
        };
        let mirrors = || async {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM relay_mirrors")
                .fetch_one(&pool)
                .await
                .unwrap()
        };
        let wait = |what: &'static str, want: Option<&'static str>, count: i64| {
            let (url, mirrors) = (&url, &mirrors);
            async move {
                let deadline = tokio::time::Instant::now() + TIMEOUT;
                while (url().await.as_deref(), mirrors().await) != (want, count) {
                    assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        };

        // An agent's report is ignored.
        let agent = h.open(&h.ca.client("agent-1", 10), hello("agent-1")).await.unwrap();
        agent.send(2, Payload::RelayMirrors(report("http://agent.example", "apt"))).await;
        agent.send(3, heartbeat()).await;
        h.wait_until("agent heartbeat", |r| r.get(PeerRole::Agent, "agent-1").is_some_and(|i| i.last_sequence == 3)).await;
        assert_eq!(url().await, None);

        let relay = h.open(&h.ca.relay("relay-1", 10), hello("relay-1")).await.unwrap();
        relay.send(2, Payload::RelayMirrors(report("http://relay.example:7480/", "apt"))).await;
        wait("report stored", Some("http://relay.example:7480"), 1).await;
        // An invalid report clears the relay's mirrors.
        relay.send(3, Payload::RelayMirrors(report("http://relay.example:7480", "rpm"))).await;
        wait("invalid report", None, 0).await;
    }

    #[sqlx::test]
    async fn agents_report_what_runs_once_a_minute_and_relays_cannot(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        sqlx::query("INSERT INTO relays (peer_id, site_id, name) VALUES ('relay-1', $1, 'relay-1')")
            .bind(paris)
            .execute(&pool)
            .await
            .unwrap();
        enrolled(&pool, "agent-1", paris).await;
        let h = db_harness(&pool, settings()).await;
        let report = |services: &[&str]| DiscoveryReport {
            collected_at_unix_ms: 1,
            scan_id: String::new(),
            services: services.iter().map(|s| (*s).to_owned()).collect(),
            ports: vec![DiscoveredPort { port: 5432, loopback_only: false, local: true }],
            mounts: Vec::new(),
            windows_services: Vec::new(),
            // No rule names this file: it is dropped (ADR-0229).
            probes: Some(DiscoveryProbes { files: vec!["/etc/shadow".into()], ..DiscoveryProbes::default() }),
        };
        let stored = || async {
            sqlx::query_as::<_, (serde_json::Value, i32)>(
                "SELECT d.report, d.dropped FROM server_discovery d
                 JOIN servers s ON s.id = d.server_id WHERE s.peer_id = $1",
            )
            .bind("agent-1")
            .fetch_optional(&pool)
            .await
            .unwrap()
        };

        // A relay's report about itself is ignored.
        let relay = h.open(&h.ca.relay("relay-1", 10), hello("relay-1")).await.unwrap();
        relay.send(2, Payload::Discovery(report(&["nginx.service"]))).await;
        relay.send(3, heartbeat()).await;
        h.wait_until("relay heartbeat", |r| r.get(PeerRole::Relay, "relay-1").is_some_and(|i| i.last_sequence == 3)).await;
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM server_discovery").fetch_one(&pool).await.unwrap();
        assert_eq!(rows, 0);

        let agent = h.open(&h.ca.client("agent-1", 10), hello("agent-1")).await.unwrap();
        agent.send(2, Payload::Discovery(report(&["postgresql@16-main.service", "bad name.service"]))).await;
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        let (report_json, dropped) = loop {
            if let Some(row) = stored().await {
                break row;
            }
            assert!(tokio::time::Instant::now() < deadline, "timed out: report stored");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert_eq!(
            report_json,
            serde_json::json!({
                "services": ["postgresql@16-main.service"],
                "ports": [{ "port": 5432, "loopback_only": false, "local": true }],
                "mounts": [],
            })
        );
        assert_eq!(dropped, 2);

        // Another within the minute is not stored.
        agent.send(3, Payload::Discovery(report(&["redis-server.service"]))).await;
        agent.send(4, heartbeat()).await;
        h.wait_until("agent heartbeat", |r| r.get(PeerRole::Agent, "agent-1").is_some_and(|i| i.last_sequence == 4)).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(stored().await.unwrap().0["services"], serde_json::json!(["postgresql@16-main.service"]));
    }

    /// Agents that say so get their site's interval after Hello, again when
    /// it changes, and "Scan now", whose answer is taken within the minute
    /// (ADR-0232).
    #[sqlx::test]
    async fn agents_get_discovery_settings_and_answer_a_scan(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        enrolled(&pool, "agent-1", paris).await;
        enrolled(&pool, "agent-2", paris).await;
        let mut push = None;
        let h = Harness::start_service(|registry| {
            let started = Push::spawn(pool.clone(), registry.clone());
            push = Some(started.clone());
            AgentStreamService::new(registry, Arc::new(DbRelayPolicy::new(pool.clone())), settings())
                .with_inventory(Arc::new(DbInventory::new(pool.clone())))
                .with_discovery_settings(started)
        })
        .await;
        let push = push.unwrap();
        let takes = |id: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, bool>("SELECT discovery_settings FROM servers WHERE peer_id = $1")
                    .bind(id)
                    .fetch_one(&pool)
                    .await
                    .unwrap()
            }
        };

        let mut agent = h
            .open(&h.ca.client("agent-1", 10), with_hello("agent-1", |hello| hello.discovery_settings = true))
            .await
            .unwrap();
        let first = next_settings(&mut agent).await;
        assert_eq!((first.interval_seconds, first.scan_id.as_str()), (300, ""));
        assert!(takes("agent-1").await);
        // An older agent is told nothing.
        let mut older = h.open(&h.ca.client("agent-2", 10), hello("agent-2")).await.unwrap();
        assert!(!takes("agent-2").await);

        sqlx::query("UPDATE sites SET discovery_interval_s = 60 WHERE id = $1")
            .bind(paris)
            .execute(&pool)
            .await
            .unwrap();
        push.wake();
        assert_eq!(next_settings(&mut agent).await.interval_seconds, 60);

        let scan = Uuid::new_v4();
        sqlx::query("INSERT INTO discovery_scans (server_id, scan_id) SELECT id, $1 FROM servers WHERE peer_id = 'agent-1'")
            .bind(scan)
            .execute(&pool)
            .await
            .unwrap();
        push.wake();
        let asked = next_settings(&mut agent).await;
        assert_eq!((asked.interval_seconds, asked.scan_id.clone()), (60, scan.to_string()));
        assert!(tokio::time::timeout(Duration::from_millis(1500), older.rx.message()).await.is_err());

        // A report of its own, then the answer within the same minute.
        let report = |service: &str, scan_id: &str| {
            Payload::Discovery(DiscoveryReport {
                collected_at_unix_ms: 1,
                scan_id: scan_id.into(),
                services: vec![service.into()],
                ..DiscoveryReport::default()
            })
        };
        agent.send(2, report("ssh.service", "")).await;
        agent.send(3, report("nginx.service", &scan.to_string())).await;
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        loop {
            let (services, answered): (serde_json::Value, bool) = sqlx::query_as(
                "SELECT d.report -> 'services', a.answered_at IS NOT NULL
                 FROM server_discovery d JOIN discovery_scans a USING (server_id)",
            )
            .fetch_optional(&pool)
            .await
            .unwrap()
            .unwrap_or_default();
            if services == serde_json::json!(["nginx.service"]) && answered {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "timed out: scan answered");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[sqlx::test]
    async fn windows_agents_report_their_services_and_drives(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        enrolled(&pool, "web-01", paris).await;
        let h = db_harness(&pool, settings()).await;
        let service = |name: &str, display_name: &str| DiscoveredWindowsService {
            name: name.to_owned(),
            display_name: display_name.to_owned(),
        };
        let agent = h.open(&h.ca.client("web-01", 10), hello("web-01")).await.unwrap();
        agent
            .send(
                2,
                Payload::Discovery(DiscoveryReport {
                    collected_at_unix_ms: 1,
                    windows_services: vec![
                        service("W3SVC", "World Wide Web Publishing Service"),
                        service("bad\\name", ""),
                    ],
                    ports: vec![DiscoveredPort { port: 80, loopback_only: false, local: true }],
                    mounts: vec![DiscoveredMount {
                        path: "C:\\".into(),
                        fs_type: "ntfs".into(),
                        source_host: String::new(),
                    }],
                    ..DiscoveryReport::default()
                }),
            )
            .await;
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        let (report_json, dropped) = loop {
            let row = sqlx::query_as::<_, (serde_json::Value, i32)>(
                "SELECT d.report, d.dropped FROM server_discovery d
                 JOIN servers s ON s.id = d.server_id WHERE s.peer_id = 'web-01'",
            )
            .fetch_optional(&pool)
            .await
            .unwrap();
            if let Some(row) = row {
                break row;
            }
            assert!(tokio::time::Instant::now() < deadline, "timed out: report stored");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert_eq!(
            report_json,
            serde_json::json!({
                "services": [],
                "ports": [{ "port": 80, "loopback_only": false, "local": true }],
                "mounts": [{ "path": "C:\\", "fs_type": "ntfs", "source_host": "" }],
                "windows_services": [{ "name": "W3SVC", "display_name": "World Wide Web Publishing Service" }],
            })
        );
        assert_eq!(dropped, 1);
    }

    #[sqlx::test]
    async fn relays_get_no_sensor_config(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        sqlx::query("INSERT INTO relays (peer_id, site_id, name) VALUES ('relay-1', $1, 'relay-1')")
            .bind(paris)
            .execute(&pool)
            .await
            .unwrap();
        let h = Harness::start_service(|registry| {
            let configs = SensorConfigs::spawn(SensorConfigStore::new(pool.clone()), registry.clone(), WatcherSettings::default());
            AgentStreamService::new(registry, Arc::new(DbRelayPolicy::new(pool.clone())), settings())
                .with_inventory(Arc::new(DbInventory::new(pool.clone())))
                .with_sensor_configs(configs)
        })
        .await;
        let mut relay = h.open(&h.ca.relay("relay-1", 10), hello("relay-1")).await.unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(200), relay.rx.message()).await.is_err());
        assert_eq!(h.registry.get(PeerRole::Relay, "relay-1").unwrap().sensor_revision_sent, None);
    }

    #[sqlx::test]
    async fn samples_on_the_stream_open_then_resolve_an_incident(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        enrolled(&pool, "agent-1", paris).await;
        sqlx::query(
            "INSERT INTO thresholds (site_id, metric, instance, comparison, warning, duration_s)
             VALUES ($1, 'monitorflow_disk_used_ratio', '/', '>', 0.8, 1)",
        )
        .bind(paris)
        .execute(&pool)
        .await
        .unwrap();
        let alerts = Alerts::start(AlertStore::new(pool.clone()), EngineSettings::default(), Arc::new(LogNotifier))
            .await
            .unwrap();
        let engine = alerts.clone();
        let h = Harness::start_service(|registry| {
            AgentStreamService::new(registry, Arc::new(DbRelayPolicy::new(pool.clone())), settings())
                .with_inventory(Arc::new(DbInventory::new(pool.clone())))
                .with_alerts(engine)
        })
        .await;
        let agent = h.open(&h.ca.client("agent-1", 10), hello("agent-1")).await.unwrap();
        let now = Timestamp::now().as_millisecond();
        let disk = |ts: i64, value: f64| {
            Payload::Samples(SampleBatch {
                samples: vec![Sample {
                    sensor: "disk_used_ratio".into(),
                    instance: "/".into(),
                    timestamp_unix_ms: ts,
                    value,
                    labels: Default::default(),
                }],
            })
        };
        let incident = || async {
            sqlx::query_as::<_, (String, String, f64)>("SELECT state, severity, last_value FROM incidents")
                .fetch_optional(&pool)
                .await
                .unwrap()
        };
        let wait_for = |state: &'static str| async move {
            let deadline = tokio::time::Instant::now() + TIMEOUT;
            loop {
                if let Some(found) = incident().await.filter(|i| i.0 == state) {
                    return found;
                }
                assert!(tokio::time::Instant::now() < deadline, "no {state} incident");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };

        // The condition holds 1.5 s of sample time: past the 1 s duration.
        agent.send(2, disk(now - 3_000, 0.9)).await;
        agent.send(3, disk(now - 1_500, 0.92)).await;
        assert_eq!(wait_for("open").await, ("open".into(), "warning".into(), 0.92));
        agent.send(4, disk(now, 0.5)).await;
        assert_eq!(wait_for("resolved").await, ("resolved".into(), "warning".into(), 0.5));
        assert_eq!(alerts.stats().transitions, 2);
    }

    #[sqlx::test]
    async fn a_relay_with_the_id_of_an_agent_cannot_feed_its_thresholds(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let lyon = site(&pool, "lyon").await;
        enrolled(&pool, "web-01", paris).await;
        // Another customer's relay, of the same ID.
        sqlx::query("INSERT INTO relays (peer_id, site_id, name) VALUES ('web-01', $1, 'web-01')")
            .bind(lyon)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO thresholds (site_id, metric, instance, comparison, warning, duration_s)
             VALUES ($1, 'monitorflow_disk_used_ratio', '/', '>', 0.8, 1)",
        )
        .bind(paris)
        .execute(&pool)
        .await
        .unwrap();
        let alerts = Alerts::start(AlertStore::new(pool.clone()), EngineSettings::default(), Arc::new(LogNotifier))
            .await
            .unwrap();
        let engine = alerts.clone();
        let h = Harness::start_service(|registry| {
            AgentStreamService::new(registry, Arc::new(DbRelayPolicy::new(pool.clone())), settings())
                .with_inventory(Arc::new(DbInventory::new(pool.clone())))
                .with_alerts(engine)
        })
        .await;
        let agent = h.open(&h.ca.client("web-01", 10), hello("web-01")).await.unwrap();
        let relay = h.open(&h.ca.relay("web-01", 11), hello("web-01")).await.unwrap();
        let now = Timestamp::now().as_millisecond();
        let disk = |ts: i64, value: f64| {
            Payload::Samples(SampleBatch {
                samples: vec![Sample {
                    sensor: "disk_used_ratio".into(),
                    instance: "/".into(),
                    timestamp_unix_ms: ts,
                    value,
                    labels: Default::default(),
                }],
            })
        };
        let incidents = || async {
            sqlx::query_as::<_, (String, f64)>("SELECT state, last_value FROM incidents")
                .fetch_all(&pool)
                .await
                .unwrap()
        };

        // A false alarm, then points dated after the agent's to hide a real one.
        relay.send(2, disk(now - 3_000, 0.99)).await;
        relay.send(3, disk(now - 1_500, 0.99)).await;
        relay.send(4, disk(now + 60_000, 0.1)).await;
        h.wait_until("the relay's batches", |r| {
            r.get(PeerRole::Relay, "web-01").is_some_and(|p| p.counters.sample_batches == 3)
        })
        .await;
        assert_eq!(alerts.stats().batches, 0, "nothing reached the engine");
        assert_eq!(incidents().await, []);

        // The agent's own samples still count, and are not out of order.
        agent.send(2, disk(now - 3_000, 0.9)).await;
        agent.send(3, disk(now - 1_500, 0.92)).await;
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        while incidents().await != [("open".to_owned(), 0.92)] {
            assert!(tokio::time::Instant::now() < deadline, "no incident from the agent");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let stats = alerts.stats();
        assert_eq!((stats.batches, stats.out_of_order), (2, 0));
    }

    /// A relay gets the probe checks it runs, and is believed for their
    /// devices only (ADR-0148); its results reach storage and thresholds.
    #[sqlx::test]
    async fn relays_run_their_probe_checks(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let relay: Uuid = sqlx::query_scalar(
            "INSERT INTO relays (peer_id, site_id, name) VALUES ('relay-1', $1, 'relay-1') RETURNING id",
        )
        .bind(paris)
        .fetch_one(&pool)
        .await
        .unwrap();
        let device = |peer: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO servers (peer_id, site_id, hostname, os_family, kind, address, package_updates)
                     VALUES ($1, $2, $1, 'device', 'device', '192.0.2.5', false) RETURNING id",
                )
                .bind(peer)
                .bind(paris)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let nas = device("nas").await;
        let other = device("printer").await;
        for (server, probe, relay_id) in [(nas, "relay", Some(relay)), (nas, "central", None), (other, "central", None)] {
            sqlx::query(
                "INSERT INTO sensor_configs (server_id, kind, name, instance, interval_ms, params, probe, probe_relay_id)
                 VALUES ($1, 'ping', 'ping', $2, 60000, '{}', $3, $4)",
            )
            .bind(server)
            .bind(if relay_id.is_some() { "relay-1" } else { "central" })
            .bind(probe)
            .bind(relay_id)
            .execute(&pool)
            .await
            .unwrap();
        }
        // A device runs no agent checks, not even the site's.
        sqlx::query("INSERT INTO sensor_configs (site_id, kind, name, interval_ms) VALUES ($1, 'cpu', 'cpu', 60000)")
            .bind(paris)
            .execute(&pool)
            .await
            .unwrap();
        assert!(SensorConfigStore::new(pool.clone()).load("nas").await.unwrap().unwrap().sensors.is_empty());
        sqlx::query(
            "INSERT INTO thresholds (server_id, metric, instance, comparison, critical, duration_s)
             VALUES ($1, 'monitorflow_ping_up', NULL, '<', 1, 0)",
        )
        .bind(nas)
        .execute(&pool)
        .await
        .unwrap();
        let alerts = Alerts::start(AlertStore::new(pool.clone()), EngineSettings::default(), Arc::new(LogNotifier))
            .await
            .unwrap();
        let storage = Storage::start().await;
        let probes = Probes::new(ProbeStore::new(pool.clone()), storage.ingest(), Some(alerts));
        let service_probes = probes.clone();
        let h = Harness::start_service(|registry| {
            AgentStreamService::new(registry, Arc::new(DbRelayPolicy::new(pool.clone())), settings())
                .with_inventory(Arc::new(DbInventory::new(pool.clone())))
                .with_probes(service_probes)
        })
        .await;
        tokio::spawn(probes.clone().run_relays(h.registry.clone(), std::future::pending()));
        let mut relay_peer = h.open(&h.ca.relay("relay-1", 10), hello("relay-1")).await.unwrap();
        let config = loop {
            let envelope = tokio::time::timeout(Duration::from_secs(15), relay_peer.rx.message())
                .await
                .expect("a probe configuration within the poll")
                .unwrap()
                .unwrap();
            if let Some(Payload::ProbeConfig(config)) = envelope.payload {
                break config;
            }
        };
        assert_eq!(config.checks.len(), 1, "{config:?}");
        let check = &config.checks[0];
        assert_eq!(check.device, "nas");
        let spec = check.spec.as_ref().unwrap();
        assert_eq!((spec.kind.as_str(), spec.instance.as_str()), ("ping", "relay-1"));
        assert_eq!(spec.params["host"], "192.0.2.5");
        relay_peer
            .send(2, Payload::ProbeConfigAck(ProbeConfigAck { revision: config.revision, errors: vec![] }))
            .await;
        let now = Timestamp::now().as_millisecond();
        let down = |device: &str| DeviceSamples {
            device: device.into(),
            samples: vec![Sample {
                sensor: "ping_up".into(),
                instance: "relay-1".into(),
                timestamp_unix_ms: now,
                value: 0.0,
                labels: Default::default(),
            }],
        };
        relay_peer
            .send(3, Payload::ProbeResults(ProbeResults { devices: vec![down("nas"), down("printer")] }))
            .await;
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        let incident = loop {
            let found: Option<(Uuid, String, String)> =
                sqlx::query_as("SELECT server_id, instance, severity FROM incidents WHERE state = 'open'")
                    .fetch_optional(&pool)
                    .await
                    .unwrap();
            if let Some(found) = found {
                break found;
            }
            assert!(tokio::time::Instant::now() < deadline, "no incident on the device");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert_eq!(incident, (nas, "relay-1".to_string(), "critical".to_string()));
        let series = storage.wait_for_series(1).await;
        assert_eq!(series.len(), 1, "{series:?}");
        assert!(series[0].contains(&("probe".into(), "relay-1".into())));
        assert!(series[0].contains(&("peer".into(), "nas".into())));
        assert_eq!(probes.stats().unknown_device, 1, "the printer is the central server's");
    }

    /// A one-off test goes to the relay and its answer comes back to who
    /// asked; an answer from another relay does not (ADR-0149).
    #[sqlx::test]
    async fn relays_answer_one_off_tests(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        for relay in ["relay-1", "relay-2"] {
            sqlx::query("INSERT INTO relays (peer_id, site_id, name) VALUES ($1, $2, $1)")
                .bind(relay)
                .bind(paris)
                .execute(&pool)
                .await
                .unwrap();
        }
        let probes = Probes::new(ProbeStore::new(pool.clone()), Ingest::default(), None);
        let service_probes = probes.clone();
        let h = Harness::start_service(|registry| {
            AgentStreamService::new(registry, Arc::new(DbRelayPolicy::new(pool.clone())), settings())
                .with_inventory(Arc::new(DbInventory::new(pool.clone())))
                .with_probes(service_probes)
        })
        .await;
        let mut relay = h.open(&h.ca.relay("relay-1", 10), hello("relay-1")).await.unwrap();
        let other = h.open(&h.ca.relay("relay-2", 10), hello("relay-2")).await.unwrap();
        let mut config = monitorflow_sensors::SensorConfig::new("snmp", Duration::from_secs(60));
        config.timeout = Some(Duration::from_secs(2));
        let check = monitorflow_probe::Check { device: "detect".into(), kind: "snmp".into(), config };
        let (asking, registry) = (probes.clone(), h.registry.clone());
        let answer = tokio::spawn(async move { asking.test(&registry, "relay-1", check).await });
        let test = loop {
            let envelope = relay.next().await.unwrap().unwrap();
            if let Some(Payload::ProbeTest(test)) = envelope.payload {
                break test;
            }
        };
        assert_eq!(test.check.unwrap().spec.unwrap().kind, "snmp");
        let result = |error: &str| ProbeTestResult {
            id: test.id.clone(),
            samples: vec![Sample { sensor: "snmp_answers".into(), value: 1.0, ..Default::default() }],
            error: error.into(),
        };
        other.send(2, Payload::ProbeTestResult(result("forged"))).await;
        relay.send(2, Payload::ProbeTestResult(result(""))).await;
        let samples = answer.await.unwrap().unwrap();
        assert_eq!(samples[0].sensor, "snmp_answers");
        // A relay this instance does not hold is said so at once.
        let mut config = monitorflow_sensors::SensorConfig::new("snmp", Duration::from_secs(60));
        config.timeout = Some(Duration::from_secs(1));
        let check = monitorflow_probe::Check { device: "detect".into(), kind: "snmp".into(), config };
        let error = probes.test(&h.registry, "relay-3", check).await.unwrap_err();
        assert_eq!(error, monitorflow_server::probes::TestError::NotConnected);
    }
}
