//! Commands (ADR-0031): the `commands` table's transitions, and dispatch
//! on agents' streams over real mTLS.

#[path = "../../common/tests/support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::Duration;

use monitorflow_common::command;
use monitorflow_common::config::TlsPaths;
use monitorflow_common::proto::v1::agent_service_client::AgentServiceClient;
use monitorflow_common::proto::v1::envelope::Payload;
use monitorflow_common::proto::v1::{
    Command, CommandResult, CommandStatus, Envelope, Hello, Package, PackageReport,
};
use monitorflow_common::time::Timestamp;
use monitorflow_common::tls::{self, Identity, PeerRole};
use monitorflow_common::PROTOCOL_VERSION;
use monitorflow_server::ca::{CaOptions, CertificateAuthority};
use monitorflow_server::commands::{
    CommandStore, Commands, DispatcherSettings, NewCommand, PackageStore, State,
};
use monitorflow_server::grpc::{
    self, AgentStreamService, Counters, DbInventory, DbRelayPolicy, PeerInfo, Registry,
    StreamSettings,
};
use rustls::pki_types::CertificateDer;
use sqlx::PgPool;
use support::{Ca, Leaf};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tokio_stream::wrappers::ReceiverStream;
use tonic::Streaming;
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(5);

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

async fn server(pool: &PgPool, peer_id: &str, site_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO servers (peer_id, site_id, hostname, os_family)
         VALUES ($1, $2, $1, 'debian') RETURNING id",
    )
    .bind(peer_id)
    .bind(site_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn new(server_id: Uuid, payload: &[u8]) -> NewCommand {
    NewCommand {
        server_id,
        kind: command::APPLY_UPDATES.into(),
        payload: payload.to_vec(),
        ttl: Duration::from_secs(3600),
        requested_by: None,
        campaign_id: None,
    }
}

fn result(id: Uuid, status: CommandStatus, exit_code: i32) -> CommandResult {
    CommandResult {
        command_id: id.to_string(),
        exit_code,
        status: status as i32,
        stdout: b"done".to_vec(),
        ..CommandResult::default()
    }
}

async fn state(store: &CommandStore, id: Uuid) -> State {
    store.get(id).await.unwrap().unwrap().state
}

async fn audit_count(pool: &PgPool, action: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = $1")
        .bind(action)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// The server's stream service with a dispatcher, over mTLS from a test CA;
/// commands are signed by `signer`, a separate built-in CA.
struct Harness {
    ca: Ca,
    url: String,
    registry: Registry,
    signer: Arc<CertificateAuthority>,
    commands: Commands,
    _dir: TempDir,
}

impl Harness {
    async fn start(pool: &PgPool) -> Self {
        let dir = TempDir::new().unwrap();
        let signer = Arc::new(
            CertificateAuthority::open_or_create(&dir.path().join("ca"), CaOptions::default())
                .unwrap(),
        );
        let ca = Ca::new("monitorflow test CA");
        let server = identity(&ca, &ca.server());
        let (_tx, tls_config) = watch::channel(server.server_config(Vec::new()).unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "https://127.0.0.1:{}",
            listener.local_addr().unwrap().port()
        );
        let registry = Registry::default();
        let settings = DispatcherSettings {
            poll_interval: Duration::from_millis(100),
            ..DispatcherSettings::default()
        };
        let commands = Commands::spawn(
            CommandStore::new(pool.clone()),
            registry.clone(),
            signer.clone(),
            settings,
        );
        let stream = StreamSettings {
            heartbeat_timeout: TIMEOUT,
            ..StreamSettings::default()
        };
        let service = AgentStreamService::new(
            registry.clone(),
            Arc::new(DbRelayPolicy::new(pool.clone())),
            stream,
        )
        .with_inventory(Arc::new(DbInventory::new(pool.clone())))
        .with_commands(commands.clone());
        tokio::spawn(grpc::serve(
            listener,
            tls_config,
            service,
            std::future::pending(),
        ));
        Self {
            ca,
            url,
            registry,
            signer,
            commands,
            _dir: dir,
        }
    }

    async fn open(&self, agent_id: &str, serial: u64) -> Peer {
        let config = identity(&self.ca, &self.ca.client(agent_id, serial))
            .client_config()
            .unwrap();
        let channel = tls::connect(&self.url, config, TIMEOUT).await.unwrap();
        let (tx, rx) = mpsc::channel(8);
        let hello = Hello {
            agent_id: agent_id.into(),
            protocol_version: PROTOCOL_VERSION.into(),
            agent_version: "0.1.0".into(),
            hostname: format!("{agent_id}.example"),
            os_family: "debian".into(),
            os_version: "debian 12".into(),
            no_package_manager: false,
            command_kinds: Vec::new(),
            system_uuid: String::new(),
            mac_addresses: Vec::new(),
            applies_exclusions: false,
            direct_repositories: false,
            ..Hello::default()
        };
        tx.send(Envelope {
            sequence: 1,
            payload: Some(Payload::Hello(hello)),
        })
        .await
        .unwrap();
        let rx = AgentServiceClient::new(channel)
            .stream(ReceiverStream::new(rx))
            .await
            .unwrap()
            .into_inner();
        Peer {
            tx,
            rx,
            sequence: 1,
        }
    }

    fn signer_cert(&self) -> CertificateDer<'static> {
        let pem = pem::parse(self.signer.ca_cert_pem()).unwrap();
        CertificateDer::from(pem.into_contents())
    }
}

fn identity(ca: &Ca, leaf: &Leaf) -> Identity {
    let dir = TempDir::new().unwrap();
    let (ca_cert, cert, key) = support::write(dir.path(), "id", ca, leaf);
    Identity::load(&TlsPaths { ca_cert, cert, key }).unwrap()
}

struct Peer {
    tx: mpsc::Sender<Envelope>,
    rx: Streaming<Envelope>,
    sequence: u64,
}

impl Peer {
    /// The next command on the stream, skipping anything else.
    async fn command(&mut self) -> Command {
        loop {
            let envelope = tokio::time::timeout(TIMEOUT, self.rx.message())
                .await
                .expect("no command in time")
                .unwrap()
                .expect("stream ended");
            if let Some(Payload::Command(command)) = envelope.payload {
                return command;
            }
        }
    }

    /// Fails if a command arrives within `wait`.
    async fn no_command(&mut self, wait: Duration) {
        let deadline = tokio::time::Instant::now() + wait;
        while let Ok(message) = tokio::time::timeout_at(deadline, self.rx.message()).await {
            if let Some(Payload::Command(c)) = message.unwrap().and_then(|e| e.payload) {
                panic!("unexpected command {}", c.command_id);
            }
        }
    }

    async fn send(&mut self, result: CommandResult) {
        self.sequence += 1;
        self.tx
            .send(Envelope {
                sequence: self.sequence,
                payload: Some(Payload::CommandResult(result)),
            })
            .await
            .unwrap();
    }
}

async fn wait_for(store: &CommandStore, id: Uuid, expected: State) {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        let now = state(store, id).await;
        if now == expected {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "command stayed {now:?}, expected {expected:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

db_tests! {
    #[sqlx::test]
    async fn one_command_in_flight_per_server_and_results_only_from_its_agent(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let (web1, web2) = (server(&pool, "web-01", paris).await, server(&pool, "web-02", paris).await);
        let store = CommandStore::new(pool.clone());
        let first = store.enqueue(&new(web1, b"1")).await.unwrap();
        let second = store.enqueue(&new(web1, b"2")).await.unwrap();
        let other = store.enqueue(&new(web2, b"3")).await.unwrap();
        assert_eq!(first.state, State::Queued);
        assert!(first.expires_at > first.issued_at);

        assert_eq!(store.next("web-01").await.unwrap().unwrap().id, first.id);
        assert!(store.mark_sent(first.id).await.unwrap());
        assert!(!store.mark_sent(first.id).await.unwrap(), "already sent");
        // The unique index keeps a second command of web-01 queued.
        assert!(!store.mark_sent(second.id).await.unwrap());
        assert!(store.mark_sent(other.id).await.unwrap());
        // The command in flight comes before anything queued.
        assert_eq!(store.next("web-01").await.unwrap().unwrap().id, first.id);

        // Another agent cannot report web-01's command.
        let done = result(first.id, CommandStatus::Succeeded, 0);
        assert_eq!(store.record("web-02", &done).await.unwrap(), None);
        assert_eq!(state(&store, first.id).await, State::Sent);
        let bogus = CommandResult { command_id: "not-a-uuid".into(), ..done.clone() };
        assert_eq!(store.record("web-01", &bogus).await.unwrap(), None);

        let running = result(first.id, CommandStatus::Running, 0);
        assert_eq!(store.record("web-01", &running).await.unwrap(), Some(State::Running));
        assert_eq!(store.record("web-01", &running).await.unwrap(), None);
        assert_eq!(store.record("web-01", &done).await.unwrap(), Some(State::Succeeded));
        // Final states never change again.
        let failed = result(first.id, CommandStatus::Failed, 1);
        assert_eq!(store.record("web-01", &failed).await.unwrap(), None);
        let row = store.get(first.id).await.unwrap().unwrap();
        assert_eq!((row.exit_code, row.stdout.as_deref()), (Some(0), Some("done")));
        assert!(row.started_at.is_some() && row.finished_at.is_some());
        assert_eq!(audit_count(&pool, "command.finish").await, 1);

        assert_eq!(store.next("web-01").await.unwrap().unwrap().id, second.id);
        assert!(store.mark_sent(second.id).await.unwrap());
        // A rejected command did not run: no start time.
        let mut rejected = result(second.id, CommandStatus::Rejected, 0);
        rejected.error = "unknown command kind".into();
        assert_eq!(store.record("web-01", &rejected).await.unwrap(), Some(State::Failed));
        let row = store.get(second.id).await.unwrap().unwrap();
        assert_eq!((row.started_at, row.error.as_deref()), (None, Some("unknown command kind")));
        assert_eq!(store.next("web-01").await.unwrap(), None);
    }

    #[sqlx::test]
    async fn the_sweep_finds_the_agents_next_would_answer_for(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let store = CommandStore::new(pool.clone());
        let mut ids = Vec::new();
        for peer in ["queued", "sent", "done", "expired", "revoked", "idle"] {
            ids.push(server(&pool, peer, paris).await);
        }
        for id in &ids[..5] {
            store.enqueue(&new(*id, b"x")).await.unwrap();
        }
        let sent = store.next("sent").await.unwrap().unwrap();
        assert!(store.mark_sent(sent.id).await.unwrap());
        let done = store.next("done").await.unwrap().unwrap();
        assert!(store.mark_sent(done.id).await.unwrap());
        let finished = result(done.id, CommandStatus::Succeeded, 0);
        store.record("done", &finished).await.unwrap();
        sqlx::query("UPDATE commands SET issued_at = now() - interval '1 hour',
                                expires_at = now() - interval '1 second'
             WHERE server_id = $1")
            .bind(ids[3])
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE servers SET revoked_at = now() WHERE id = $1")
            .bind(ids[4])
            .execute(&pool)
            .await
            .unwrap();

        let all: Vec<String> = ["queued", "sent", "done", "expired", "revoked", "idle", "unknown"]
            .map(String::from)
            .to_vec();
        let mut busy = store.with_commands(&all).await.unwrap();
        busy.sort();
        assert_eq!(busy, ["queued", "sent"]);
        // Exactly the agents `next` answers for.
        for peer in &all {
            let next = store.next(peer).await.unwrap();
            assert_eq!(next.is_some(), busy.contains(peer), "{peer}");
        }
        assert!(store.with_commands(&all[2..3]).await.unwrap().is_empty());
    }

    #[sqlx::test]
    async fn stale_commands_expire_and_late_results_still_count(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let (web1, web2, web3) = (
            server(&pool, "web-01", paris).await,
            server(&pool, "web-02", paris).await,
            server(&pool, "web-03", paris).await,
        );
        let store = CommandStore::new(pool.clone());
        let queued = store.enqueue(&new(web1, b"")).await.unwrap();
        let sent = store.enqueue(&new(web2, b"")).await.unwrap();
        let running = store.enqueue(&new(web3, b"")).await.unwrap();
        for id in [sent.id, running.id] {
            assert!(store.mark_sent(id).await.unwrap());
        }
        store.record("web-03", &result(running.id, CommandStatus::Running, 0)).await.unwrap();
        let grace = Duration::from_secs(60);
        assert_eq!(store.expire(grace, Duration::from_secs(3600)).await.unwrap(), 0);

        sqlx::query(
            "UPDATE commands SET issued_at = issued_at - interval '3 hours',
                 expires_at = now() - interval '2 minutes',
                 started_at = started_at - interval '3 hours'",
        )
        .execute(&pool)
        .await
        .unwrap();
        // The queued one is past expiry, the sent one within its grace, the
        // running one past the run timeout.
        assert_eq!(store.expire(Duration::from_secs(300), Duration::from_secs(3600)).await.unwrap(), 2);
        assert_eq!(state(&store, queued.id).await, State::Expired);
        assert_eq!(state(&store, sent.id).await, State::Sent);
        let failed = store.get(running.id).await.unwrap().unwrap();
        assert_eq!((failed.state, failed.error.as_deref()), (State::Failed, Some("no result from the agent")));
        assert_eq!(store.expire(grace, Duration::from_secs(3600)).await.unwrap(), 1);
        assert_eq!(state(&store, sent.id).await, State::Expired);
        // Nothing queued past its expiry is ever sent.
        assert!(!store.mark_sent(queued.id).await.unwrap());
        assert_eq!(store.next("web-01").await.unwrap(), None);

        // The agent ran it before expiry by its clock: the result wins.
        let late = result(sent.id, CommandStatus::Succeeded, 0);
        assert_eq!(store.record("web-02", &late).await.unwrap(), Some(State::Succeeded));
        let finished = audit_count(&pool, "command.finish").await;

        // A command that expired before it was sent never reached the
        // agent: no result can finish it.
        assert_eq!(store.record("web-01", &late).await.unwrap(), None);
        assert_eq!(state(&store, queued.id).await, State::Expired);
        let mut never_sent = late.clone();
        never_sent.command_id = queued.id.to_string();
        assert_eq!(store.record("web-01", &never_sent).await.unwrap(), None);
        assert_eq!(state(&store, queued.id).await, State::Expired);
        assert_eq!(audit_count(&pool, "command.finish").await, finished);
    }

    #[sqlx::test]
    async fn a_replayed_expired_result_is_recorded_once(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let web1 = server(&pool, "web-01", paris).await;
        let store = CommandStore::new(pool.clone());
        let cmd = store.enqueue(&new(web1, b"")).await.unwrap();
        assert!(store.mark_sent(cmd.id).await.unwrap());
        let expired = result(cmd.id, CommandStatus::Expired, 0);
        assert_eq!(store.record("web-01", &expired).await.unwrap(), Some(State::Expired));
        for _ in 0..3 {
            assert_eq!(store.record("web-01", &expired).await.unwrap(), None);
        }
        assert_eq!(audit_count(&pool, "command.finish").await, 1);
        // The agent may still report that it ran it after all.
        let late = result(cmd.id, CommandStatus::Succeeded, 0);
        assert_eq!(store.record("web-01", &late).await.unwrap(), Some(State::Succeeded));
        assert_eq!(audit_count(&pool, "command.finish").await, 2);
    }

    #[sqlx::test]
    async fn a_command_that_could_not_be_sent_expires_undelivered(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let web1 = server(&pool, "web-01", paris).await;
        let dir = TempDir::new().unwrap();
        let signer = Arc::new(
            CertificateAuthority::open_or_create(&dir.path().join("ca"), CaOptions::default())
                .unwrap(),
        );
        // Still registered, its stream already gone: what the dispatcher
        // sees when the agent leaves between the registry check and the send.
        let registry = Registry::default();
        let (outbound, _) = mpsc::channel(1);
        let now = Timestamp::now();
        let _registration = registry
            .register(
                PeerInfo {
                    id: "web-01".into(),
                    role: PeerRole::Agent,
                    via_relay: None,
                    relay_path: Vec::new(),
                    connection: 0,
                    cert_serial: None,
                    agent_version: "0.1.0".into(),
                    hostname: "web-01".into(),
                    connected_at: now,
                    last_seen: now,
                    last_sequence: 1,
                    counters: Counters::default(),
                    sensor_revision_sent: None,
                    sensor_revision_applied: None,
                },
                outbound,
            )
            .unwrap();
        let store = CommandStore::new(pool.clone());
        let settings = DispatcherSettings {
            poll_interval: Duration::from_millis(50),
            ..DispatcherSettings::default()
        };
        let commands = Commands::spawn(store.clone(), registry, signer, settings);
        let id = store
            .enqueue(&NewCommand { ttl: Duration::from_millis(500), ..new(web1, b"") })
            .await
            .unwrap()
            .id;
        commands.dispatch("web-01");

        let deadline = tokio::time::Instant::now() + TIMEOUT;
        while state(&store, id).await != State::Expired {
            assert!(
                tokio::time::Instant::now() < deadline,
                "stayed {:?}",
                state(&store, id).await
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let row = store.get(id).await.unwrap().unwrap();
        assert_eq!(row.sent_at, None);
        assert_eq!(row.error.as_deref(), Some("not delivered before expiry"));
    }

    #[sqlx::test]
    async fn commands_are_signed_sent_one_at_a_time_and_sent_again_after_a_reconnect(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let web1 = server(&pool, "web-01", paris).await;
        let h = Harness::start(&pool).await;
        let store = h.commands.store().clone();
        let first = store.enqueue(&new(web1, b"first")).await.unwrap();
        let second = store.enqueue(&new(web1, b"second")).await.unwrap();

        // Sent right after Hello, signed for this agent.
        let mut peer = h.open("web-01", 10).await;
        let cmd = peer.command().await;
        assert_eq!(cmd.command_id, first.id.to_string());
        assert_eq!((cmd.agent_id.as_str(), cmd.kind.as_str()), ("web-01", command::APPLY_UPDATES));
        assert_eq!(cmd.payload, b"first");
        assert_eq!(cmd.expires_at_unix_ms, first.expires_at.as_millisecond());
        assert_eq!(command::verify(&cmd, &[h.signer_cert()]), Ok(()));
        assert_eq!(state(&store, first.id).await, State::Sent);

        // Nothing else while it is in flight, polls included.
        peer.send(result(first.id, CommandStatus::Running, 0)).await;
        wait_for(&store, first.id, State::Running).await;
        peer.no_command(Duration::from_millis(400)).await;

        // A new connection gets the command in flight again.
        drop(peer);
        let mut peer = h.open("web-01", 11).await;
        assert_eq!(peer.command().await.command_id, first.id.to_string());
        peer.no_command(Duration::from_millis(300)).await;

        // Its end sends the next one at once.
        peer.send(result(first.id, CommandStatus::Succeeded, 0)).await;
        let next = peer.command().await;
        assert_eq!(next.command_id, second.id.to_string());
        assert_eq!(state(&store, first.id).await, State::Succeeded);
        peer.send(result(second.id, CommandStatus::Failed, 100)).await;
        wait_for(&store, second.id, State::Failed).await;

        // Queued while connected: the API's dispatch call sends it.
        let third = store.enqueue(&new(web1, b"third")).await.unwrap();
        h.commands.dispatch("web-01");
        assert_eq!(peer.command().await.command_id, third.id.to_string());
        assert_eq!(h.registry.get(PeerRole::Agent, "web-01").unwrap().counters.command_results, 2);
    }

    #[sqlx::test]
    async fn reports_sent_back_to_back_take_few_database_connections(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        server(&pool, "web-01", paris).await;
        let h = Harness::start(&pool).await;
        let peer = h.open("web-01", 10).await;
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        while h.registry.get(PeerRole::Agent, "web-01").is_none() {
            assert!(tokio::time::Instant::now() < deadline, "the agent never connected");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // Each report's write waits on the server row, held here.
        let mut lock = pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM servers WHERE peer_id = 'web-01' FOR UPDATE")
            .execute(&mut *lock)
            .await
            .unwrap();
        const REPORTS: i64 = 12;
        let tx = peer.tx.clone();
        let sending = tokio::spawn(async move {
            for n in 1..=REPORTS {
                let report = PackageReport {
                    collected_at_unix_ms: 1_800_000_000_000 + n,
                    ..PackageReport::default()
                };
                let envelope = Envelope { sequence: 1 + n as u64, payload: Some(Payload::PackageReport(report)) };
                if tx.send(envelope).await.is_err() {
                    break;
                }
            }
        });
        let waiting = || async {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM pg_stat_activity
                 WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .fetch_one(&pool)
            .await
            .unwrap()
        };
        let mut most = 0;
        for _ in 0..30 {
            most = most.max(waiting().await);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(most >= 1, "no write reached the lock");
        // Two writes of the stream, and at most the last-seen writer.
        assert!(most <= 3, "{most} connections wait on one agent's reports");

        // Nothing is lost: the stream goes on once the row is free.
        lock.rollback().await.unwrap();
        sending.await.unwrap();
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        loop {
            let latest: bool = sqlx::query_scalar(
                "SELECT coalesce(packages_reported_at = to_timestamp(1800000000.012), false) FROM servers WHERE peer_id = 'web-01'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            if latest {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "the last report was never stored");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        drop(peer);
    }

    #[sqlx::test]
    async fn package_reports_replace_older_ones_only(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        server(&pool, "web-01", paris).await;
        let store = PackageStore::new(pool.clone());
        let package = |name: &str, upgradable: &str| Package {
            name: name.into(),
            version: "1.0".into(),
            arch: "amd64".into(),
            upgradable_version: upgradable.into(),
            ..Package::default()
        };
        let report = |at: i64, packages: Vec<Package>| PackageReport {
            packages,
            reboot_required: at % 2 == 0,
            collected_at_unix_ms: at,
            windows_update_source: None,
            storage: None,
            third_party: Vec::new(),
            managers: Vec::new(),
            major_upgrade: None,
            held: Vec::new(),
        };
        let stored = || async {
            sqlx::query_as::<_, (String, Option<String>)>(
                "SELECT name, upgradable_version FROM server_packages ORDER BY name",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
        };
        let first = report(1_800_000_000_000, vec![package("old", "")]);
        assert!(store.replace("web-01", &first).await.unwrap());
        // Duplicates, empty and NUL names are dropped, not fatal.
        let second = report(
            1_800_000_000_001,
            vec![package("bash", "1.1"), package("bash", ""), package("", ""), package("a\0b", ""), package("zsh", "")],
        );
        assert!(store.replace("web-01", &second).await.unwrap());
        assert_eq!(stored().await, [("bash".into(), Some("1.1".into())), ("zsh".into(), None)]);
        // Out of order or unknown: ignored.
        assert!(!store.replace("web-01", &first).await.unwrap());
        assert!(!store.replace("web-02", &second).await.unwrap());
        assert_eq!(stored().await.len(), 2);
        let flags: (Option<bool>, bool) = sqlx::query_as(
            "SELECT reboot_required, packages_reported_at = to_timestamp(1800000000.001) FROM servers",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(flags, (Some(false), true));
    }

    #[sqlx::test]
    async fn windows_update_reports_keep_their_details(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        server(&pool, "win-01", paris).await;
        let store = PackageStore::new(pool.clone());
        let pending = Package {
            name: "KB5034441".into(),
            upgradable_version: "200".into(),
            title: "2024-01 Security Update".into(),
            classification: "Security Updates".into(),
            severity: "Important".into(),
            size_bytes: 1_234_567,
            reboot_required: true,
            ..Package::default()
        };
        let installed = Package {
            name: "KB890830".into(),
            version: "1".into(),
            title: "Malicious Software Removal Tool".into(),
            classification: "Update Rollups".into(),
            ..Package::default()
        };
        // Sizes past i64 do not fit the column: dropped.
        let huge = Package {
            name: "KB1".into(),
            size_bytes: u64::MAX,
            ..Package::default()
        };
        let report = PackageReport {
            packages: vec![pending, installed, huge],
            reboot_required: true,
            collected_at_unix_ms: 1_800_000_000_000,
            windows_update_source: None,
            storage: None,
            third_party: Vec::new(),
            managers: Vec::new(),
            major_upgrade: None,
            held: Vec::new(),
        };
        assert!(store.replace("win-01", &report).await.unwrap());
        type Row = (String, String, Option<String>, Option<String>, Option<String>, Option<String>, Option<i64>, bool);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT name, version, upgradable_version, title, classification, severity,
                 size_bytes, reboot_required
             FROM server_packages ORDER BY name",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            rows,
            [
                (
                    "KB5034441".into(),
                    String::new(),
                    Some("200".into()),
                    Some("2024-01 Security Update".into()),
                    Some("Security Updates".into()),
                    Some("Important".into()),
                    Some(1_234_567),
                    true,
                ),
                (
                    "KB890830".into(),
                    "1".into(),
                    None,
                    Some("Malicious Software Removal Tool".into()),
                    Some("Update Rollups".into()),
                    None,
                    None,
                    false,
                ),
            ]
        );
    }
}
