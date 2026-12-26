//! The agent's stream against the real `AgentService` over mTLS on
//! 127.0.0.1: Hello and heartbeats, reconnects, revocation, shutdown.

// The real server and the Linux helpers only build on Unix (ADR-0047).
#![cfg(unix)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use monitorflow_agent::backoff::Backoff;
use monitorflow_agent::commands::ai_switch::AiSwitch;
use monitorflow_agent::commands::shell::ShellHandler;
use monitorflow_agent::commands::unsupported::Unsupported;
use monitorflow_agent::commands::Handlers;
use monitorflow_agent::discovery_settings::{Asked, Schedule};
use monitorflow_agent::enroll::ensure_identity;
use monitorflow_agent::identity::AgentIdentity;
use monitorflow_agent::os::{HostInfo, OsFamily};
use monitorflow_agent::shutdown::{self, Trigger};
use monitorflow_agent::stream::{Agent, Failure, StreamSettings};
use monitorflow_common::command;
use monitorflow_common::config::AgentConfig;
use monitorflow_common::proto::v1::envelope::Payload;
use monitorflow_common::proto::v1::{CommandAcceptance, CommandKindState, DiscoverySettings};
use monitorflow_common::tls::PeerRole;
use monitorflow_server::ca::RevocationReason;
use monitorflow_server::grpc::{self, Registry};
use sqlx::PgPool;
use support::{agent_config, Pki, Upstream};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const TIMEOUT: Duration = Duration::from_secs(10);

fn host() -> HostInfo {
    HostInfo {
        hostname: "web-01.example".into(),
        os_family: OsFamily::Debian,
        os_version: "debian 12".into(),
        package_manager: true,
        hardware: Default::default(),
    }
}

fn settings(config: &AgentConfig) -> StreamSettings {
    StreamSettings {
        heartbeat_interval: Duration::from_millis(100),
        backoff: Backoff::new(Duration::from_millis(20), Duration::from_millis(200)),
        ..StreamSettings::from_config(config)
    }
}

fn server_settings() -> grpc::StreamSettings {
    grpc::StreamSettings {
        heartbeat_timeout: TIMEOUT,
        ..grpc::StreamSettings::default()
    }
}

async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    while !check() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn connection(registry: &Registry, id: &str) -> Option<u64> {
    registry
        .get(PeerRole::Agent, id)
        .map(|peer| peer.connection)
}

struct Running {
    trigger: Trigger,
    task: JoinHandle<()>,
}

impl Running {
    fn start(settings: StreamSettings, identity: AgentIdentity) -> Self {
        let (trigger, stop) = shutdown::channel();
        let agent = Agent::new(settings, identity, host());
        let task = tokio::spawn(async move { agent.run(stop).await.unwrap() });
        Self { trigger, task }
    }

    async fn stop(self) {
        self.trigger.fire();
        tokio::time::timeout(TIMEOUT, self.task)
            .await
            .unwrap()
            .unwrap();
    }
}

struct Setup {
    _data: TempDir,
    pki: Pki,
    upstream: Upstream,
    config: AgentConfig,
}

async fn setup(server: grpc::StreamSettings) -> Setup {
    let pki = Pki::new();
    let upstream = pki.serve_grpc(server).await;
    let data = TempDir::new().unwrap();
    let config = agent_config(data.path().into(), &upstream.url, "https://localhost:1");
    Setup {
        _data: data,
        pki,
        upstream,
        config,
    }
}

#[tokio::test]
async fn hello_then_heartbeats_then_clean_shutdown() {
    let s = setup(server_settings()).await;
    let (identity, _) = s.pki.agent_identity(&s.config, "web-01");
    let agent = Running::start(settings(&s.config), identity);

    let registry = &s.upstream.registry;
    eventually("registration", || {
        registry.get(PeerRole::Agent, "web-01").is_some()
    })
    .await;
    let peer = registry.get(PeerRole::Agent, "web-01").unwrap();
    assert_eq!(
        (peer.role, peer.hostname.as_str()),
        (PeerRole::Agent, "web-01.example")
    );
    assert_eq!(peer.agent_version, env!("CARGO_PKG_VERSION"));
    let first = peer.last_sequence;
    eventually("heartbeats", || {
        registry
            .get(PeerRole::Agent, "web-01")
            .unwrap()
            .last_sequence
            >= first + 3
    })
    .await;
    assert_eq!(
        registry
            .get(PeerRole::Agent, "web-01")
            .unwrap()
            .counters
            .stale_sequences,
        0
    );

    agent.stop().await;
    eventually("removal after shutdown", || {
        registry.get(PeerRole::Agent, "web-01").is_none()
    })
    .await;
}

/// The report comes from the handlers, through the same `Handlers` the
/// dispatcher runs (ADR-0076).
#[tokio::test]
async fn hello_says_what_each_handler_does() {
    let s = setup(server_settings()).await;
    let (identity, _) = s.pki.agent_identity(&s.config, "web-01");
    let mut handlers = Handlers::default();
    handlers
        .register(command::SHELL, Arc::new(ShellHandler::new(false)))
        .register(
            command::CONFIGURE_SOURCES,
            Arc::new(Unsupported::new("package sources", "Windows")),
        );
    let silent = Agent::new(settings(&s.config), identity.clone(), host());
    assert!(silent.hello().command_kinds.is_empty());
    let agent = Agent::new(settings(&s.config), identity.clone(), host())
        .with_command_kinds(handlers.report());
    let state = |kind: &str, acceptance: CommandAcceptance| CommandKindState {
        kind: kind.into(),
        acceptance: acceptance.into(),
    };
    assert_eq!(
        agent.hello().command_kinds,
        [
            state("configure_sources", CommandAcceptance::Unsupported),
            state("shell", CommandAcceptance::Disabled),
        ]
    );

    handlers.register(command::SHELL, Arc::new(ShellHandler::new(true)));
    let agent =
        Agent::new(settings(&s.config), identity, host()).with_command_kinds(handlers.report());
    assert_eq!(
        agent.hello().command_kinds[1],
        state("shell", CommandAcceptance::Accepted)
    );
}

/// AI commands turned on or off by the server reach it in a new `Hello`
/// at once, not at the next restart (ADR-0098).
#[tokio::test]
async fn reports_again_when_ai_commands_change() {
    let s = setup(server_settings()).await;
    let (identity, _) = s.pki.agent_identity(&s.config, "web-01");
    let state = TempDir::new().unwrap();
    let switch = Arc::new(AiSwitch::load(false, true, state.path()));
    let mut handlers = Handlers::default();
    handlers.register(
        command::SHELL,
        Arc::new(ShellHandler::switched(switch.clone())),
    );
    let agent = Agent::new(settings(&s.config), identity, host())
        .with_command_handlers(handlers.clone(), switch.subscribe());
    let shell = |agent: &Agent| agent.hello().command_kinds[0].acceptance();
    assert_eq!(shell(&agent), CommandAcceptance::Disabled);
    let (trigger, stop) = shutdown::channel();
    let task = tokio::spawn(async move { agent.run(stop).await.unwrap() });
    let registry = &s.upstream.registry;
    eventually("registration", || {
        registry.get(PeerRole::Agent, "web-01").is_some()
    })
    .await;
    let first = connection(registry, "web-01");

    assert!(switch.set(true).await.unwrap());
    eventually("a new Hello", || connection(registry, "web-01") > first).await;
    assert_eq!(
        handlers.report()[0].acceptance(),
        CommandAcceptance::Accepted
    );
    let second = connection(registry, "web-01");
    // Setting what is already set says nothing new.
    switch.set(true).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(connection(registry, "web-01"), second);

    trigger.fire();
    tokio::time::timeout(TIMEOUT, task).await.unwrap().unwrap();
}

/// A renamed host says so on the open stream's next heartbeat, not at the
/// next restart of the agent.
#[tokio::test]
async fn reports_a_new_hostname_once() {
    let s = setup(server_settings()).await;
    let (identity, _) = s.pki.agent_identity(&s.config, "web-01");
    let (rename, hostname) = tokio::sync::watch::channel(host().hostname);
    let agent = Agent::new(settings(&s.config), identity, host()).with_hostname(hostname);
    let (trigger, stop) = shutdown::channel();
    let task = tokio::spawn(async move { agent.run(stop).await.unwrap() });
    let registry = &s.upstream.registry;
    let named = |name: &str| {
        registry
            .get(PeerRole::Agent, "web-01")
            .is_some_and(|peer| peer.hostname == name)
    };
    eventually("registration", || named("web-01.example")).await;

    rename.send("web-02.example".into()).unwrap();
    eventually("the new name", || named("web-02.example")).await;
    let renamed = connection(registry, "web-01");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(connection(registry, "web-01"), renamed);

    trigger.fire();
    tokio::time::timeout(TIMEOUT, task).await.unwrap().unwrap();
}

/// The server's discovery settings reach discovery, and `Hello` says the
/// agent takes them (ADR-0232).
#[tokio::test]
async fn takes_discovery_settings_from_the_server() {
    let s = setup(server_settings()).await;
    let (identity, _) = s.pki.agent_identity(&s.config, "web-01");
    let silent = Agent::new(settings(&s.config), identity.clone(), host());
    assert!(!silent.hello().discovery_settings);
    let schedule = Schedule::new();
    let mut asked = schedule.subscribe();
    let agent = Agent::new(settings(&s.config), identity, host()).with_discovery_settings(schedule);
    assert!(agent.hello().discovery_settings);
    let (trigger, stop) = shutdown::channel();
    let task = tokio::spawn(async move { agent.run(stop).await.unwrap() });
    let registry = &s.upstream.registry;
    eventually("registration", || {
        registry.get(PeerRole::Agent, "web-01").is_some()
    })
    .await;

    let envelope = registry.envelope(Payload::DiscoverySettings(DiscoverySettings {
        interval_seconds: 120,
        scan_id: "4b1c2a8e-0d6f-4f4e-9a57-1f0f3c2b9d10".into(),
    }));
    registry
        .send(PeerRole::Agent, "web-01", envelope)
        .await
        .unwrap();
    tokio::time::timeout(TIMEOUT, asked.changed())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        *asked.borrow(),
        Asked {
            every: Duration::from_secs(120),
            scan: Some("4b1c2a8e-0d6f-4f4e-9a57-1f0f3c2b9d10".into()),
        }
    );

    trigger.fire();
    tokio::time::timeout(TIMEOUT, task).await.unwrap().unwrap();
}

#[tokio::test]
async fn reconnects_after_being_replaced() {
    let s = setup(server_settings()).await;
    let (identity, _) = s.pki.agent_identity(&s.config, "web-01");
    let agent = Running::start(settings(&s.config), identity);
    let registry = &s.upstream.registry;
    eventually("registration", || {
        registry.get(PeerRole::Agent, "web-01").is_some()
    })
    .await;

    // An intruder with the same ID makes the server abort the agent's stream.
    let mut intruder = registry.get(PeerRole::Agent, "web-01").unwrap();
    intruder.hostname = "intruder".into();
    let (tx, _rx) = mpsc::channel(1);
    let taken = registry.register(intruder, tx).unwrap().connection;
    eventually("reconnect", || connection(registry, "web-01") > Some(taken)).await;
    let peer = registry.get(PeerRole::Agent, "web-01").unwrap();
    assert_eq!(peer.hostname, "web-01.example");
    // Sequences keep growing across connections.
    assert!(peer.last_sequence > 1, "{peer:?}");
    agent.stop().await;
}

#[tokio::test]
async fn reconnects_after_a_heartbeat_timeout() {
    let s = setup(grpc::StreamSettings {
        heartbeat_timeout: Duration::from_millis(300),
        ..server_settings()
    })
    .await;
    let (identity, _) = s.pki.agent_identity(&s.config, "web-01");
    let slow = StreamSettings {
        heartbeat_interval: Duration::from_secs(60),
        ..settings(&s.config)
    };
    let agent = Running::start(slow, identity);
    let registry = &s.upstream.registry;
    eventually("registration", || {
        registry.get(PeerRole::Agent, "web-01").is_some()
    })
    .await;
    let first = connection(registry, "web-01").unwrap();
    eventually("reconnect", || connection(registry, "web-01") > Some(first)).await;
    agent.stop().await;
}

/// One session, stopped after `TIMEOUT` if still open.
async fn session(agent: &mut Agent) -> Result<(), Failure> {
    let (trigger, mut stop) = shutdown::channel();
    let guard = tokio::spawn(async move {
        tokio::time::sleep(TIMEOUT).await;
        trigger.fire();
    });
    let result = agent.session(&mut stop, &mut None).await;
    guard.abort();
    result
}

#[tokio::test]
async fn revoked_certificate_is_reported_as_such() {
    let s = setup(server_settings()).await;
    let (identity, serial) = s.pki.agent_identity(&s.config, "web-01");
    s.upstream
        .crl
        .revoke(
            serial,
            RevocationReason::KeyCompromise,
            std::time::SystemTime::now() + std::time::Duration::from_secs(86_400),
        )
        .await
        .unwrap();
    let mut agent = Agent::new(settings(&s.config), identity, host());
    assert_eq!(session(&mut agent).await, Err(Failure::Revoked));
    assert!(s.upstream.registry.get(PeerRole::Agent, "web-01").is_none());
}

#[tokio::test]
async fn certificate_from_another_ca_is_rejected() {
    let s = setup(server_settings()).await;
    // Our certificate comes from another CA, but we trust the server's: the
    // server is the side that refuses.
    Pki::new().agent_identity(&s.config, "web-01");
    let paths = s.config.tls_paths();
    std::fs::write(&paths.ca_cert, s.pki.ca.ca_cert_pem()).unwrap();
    let identity = monitorflow_agent::identity::load(&paths).unwrap().unwrap();
    let mut agent = Agent::new(settings(&s.config), identity, host());
    let failure = session(&mut agent).await.unwrap_err();
    assert!(matches!(failure, Failure::Rejected(_)), "{failure:?}");
}

#[tokio::test]
async fn shutdown_interrupts_the_backoff() {
    let s = setup(server_settings()).await;
    let (identity, _) = s.pki.agent_identity(&s.config, "web-01");
    let mut config = s.config.clone();
    config.upstream_url = support::closed_port_url().await;
    let long = StreamSettings {
        backoff: Backoff::new(Duration::from_secs(3600), Duration::from_secs(3600)),
        ..settings(&config)
    };
    // The first delay is random in [0, 1 h]: shutdown must cut it short.
    let agent = Running::start(long, identity);
    tokio::time::sleep(Duration::from_millis(200)).await;
    agent.stop().await;
}

db_tests! {
    #[sqlx::test(migrations = "../server/migrations")]
    async fn enrolls_then_appears_in_the_registry(pool: PgPool) {
        let pki = Pki::new();
        let enroll_url = pki.serve_enroll(&pool).await;
        let upstream = pki.serve_grpc(server_settings()).await;
        let data = TempDir::new().unwrap();
        let mut config = agent_config(data.path().into(), &upstream.url, &enroll_url);
        config.enrollment_token = Some(pki.token(&pool, "web-01").await);

        let (_trigger, stop) = shutdown::channel();
        let identity = ensure_identity(&config, settings(&config).backoff, stop).await.unwrap();
        assert_eq!(identity.peer_id(), "web-01");
        let agent = Running::start(settings(&config), identity);
        let registry = &upstream.registry;
        eventually("registration", || registry.get(PeerRole::Agent, "web-01").is_some()).await;
        assert_eq!(registry.get(PeerRole::Agent, "web-01").unwrap().role, PeerRole::Agent);
        agent.stop().await;
    }
}
