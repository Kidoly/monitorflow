//! Remote terminals and desktops end to end (ADR-0190): the server's hub
//! and the agent's sessions over a real mTLS stream, with PostgreSQL, a
//! real shell on a pseudo-terminal, and a fake RDP service behind the
//! central server's RDCleanPath proxy. Files sessions too (ADR-0198), with
//! the agent's own files worker, and the sessions of the Processes,
//! Services and Registry tabs (ADR-0241).

// The real server only builds on Unix (ADR-0047).
#![cfg(unix)]

#[path = "support/rdp_client.rs"]
mod rdp_client;
mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use monitorflow_agent::backoff::Backoff;
use monitorflow_agent::commands::{self, Dispatcher, DispatcherSettings, Handlers, Journal};
use monitorflow_agent::os::{HostInfo, OsFamily};
use monitorflow_agent::remote::{self, Allowed, RemoteSessionHandler, Spawners};
use monitorflow_agent::shutdown::{self, Trigger};
use monitorflow_agent::stream::{Agent, StreamSettings};
use monitorflow_common::command::{REMOTE_DESKTOP, REMOTE_FILES, REMOTE_SESSION};
use monitorflow_common::proto::v1::Command;
use monitorflow_common::remote_tools::Tool;
use monitorflow_common::time::Timestamp;
use monitorflow_common::tls;
use monitorflow_server::commands::{CommandStore, Commands, DispatcherSettings as ServerDispatch};
use monitorflow_server::grpc::{self, AgentStreamService, DbInventory, DbRelayPolicy};
use monitorflow_server::remote::desktop::{
    self,
    ironrdp_rdcleanpath::{RDCleanPath, RDCleanPathPdu},
};
use monitorflow_server::remote::rdp::sample;
use monitorflow_server::remote::{token_hash, FromBrowser, RemoteHub, ToBrowser};
use serde_json::{json, Value};
use sqlx::PgPool;
use support::{agent_config, record, Pki};
use tempfile::TempDir;
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(15);
const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

struct Setup {
    _pki: Pki,
    _data: TempDir,
    pool: PgPool,
    hub: RemoteHub,
    registry: grpc::Registry,
    server_id: Uuid,
    /// The changes the tool sessions' privileged side got.
    changes: Arc<Mutex<Vec<Command>>>,
    remote: remote::Remote,
    announced: Arc<Mutex<Vec<String>>>,
    trigger: Trigger,
}

impl Setup {
    async fn start(pool: &PgPool, allowed: bool) -> Self {
        let allowed = Allowed {
            terminal: allowed,
            ..Allowed::default()
        };
        let unused = remote::desktop::connector("127.0.0.1:9".parse().unwrap());
        Self::start_with(pool, allowed, unused).await
    }

    /// The agent with `allowed`, reaching its RDP service with `desktop`.
    async fn start_with(pool: &PgPool, allowed: Allowed, desktop: remote::Spawner) -> Self {
        let site: Uuid =
            sqlx::query_scalar("INSERT INTO sites (name) VALUES ('paris') RETURNING id")
                .fetch_one(pool)
                .await
                .unwrap();
        let server_id: Uuid = sqlx::query_scalar(
            "INSERT INTO servers (peer_id, site_id, hostname, os_family)
             VALUES ('web-01', $1, 'web-01', 'debian') RETURNING id",
        )
        .bind(site)
        .fetch_one(pool)
        .await
        .unwrap();
        let pki = Pki::new();
        let ca = pki.ca.clone();
        let hub_slot: Arc<Mutex<Option<RemoteHub>>> = Arc::default();
        let slot = hub_slot.clone();
        let registry_slot: Arc<Mutex<Option<grpc::Registry>>> = Arc::default();
        let registry_kept = registry_slot.clone();
        let upstream = pki
            .serve_service(|registry| {
                let settings = ServerDispatch {
                    poll_interval: Duration::from_millis(100),
                    ..ServerDispatch::default()
                };
                let commands = Commands::spawn(
                    CommandStore::new(pool.clone()),
                    registry.clone(),
                    ca.clone(),
                    settings,
                );
                let hub =
                    RemoteHub::new(pool.clone(), registry.clone(), ca, Some(commands.clone()));
                *slot.lock().unwrap() = Some(hub.clone());
                *registry_kept.lock().unwrap() = Some(registry.clone());
                AgentStreamService::new(
                    registry,
                    Arc::new(DbRelayPolicy::new(pool.clone())),
                    grpc::StreamSettings {
                        heartbeat_timeout: TIMEOUT,
                        ..grpc::StreamSettings::default()
                    },
                )
                .with_inventory(Arc::new(DbInventory::new(pool.clone())))
                .with_commands(commands)
                .with_remote(hub)
            })
            .await;
        let hub = hub_slot.lock().unwrap().clone().unwrap();
        let registry = registry_slot.lock().unwrap().clone().unwrap();
        let data = TempDir::new().unwrap();
        let config = agent_config(data.path().into(), &upstream.url, "https://localhost:1");
        let (identity, issued) = pki.agent_identity_valid_for(&config, "web-01", None);
        record(pool, "web-01", &issued).await;

        let announced: Arc<Mutex<Vec<String>>> = Arc::default();
        let said = announced.clone();
        let (_, proof) = watch::channel(identity.clone());
        let changes: Arc<Mutex<Vec<Command>>> = Arc::default();
        let privileged = tools::Recorder {
            ca: tls::load_certs(&config.tls_paths().ca_cert).unwrap(),
            changes: changes.clone(),
        };
        let (remote, remote_end) = remote::link(
            allowed,
            Box::new(proof),
            Spawners {
                terminal: remote::platform_spawner(None),
                desktop,
                files: remote::files::worker_at(env!("CARGO_BIN_EXE_monitorflow-agent").into()),
                tools: remote::tools::spawner(Arc::new(privileged)),
            },
            Arc::new(move |m| said.lock().unwrap().push(m)),
        );
        let mut handlers = Handlers::default();
        handlers.register(
            REMOTE_SESSION,
            Arc::new(RemoteSessionHandler::new(remote.clone())),
        );
        handlers.register(
            REMOTE_DESKTOP,
            Arc::new(RemoteSessionHandler::desktop(remote.clone())),
        );
        handlers.register(
            REMOTE_FILES,
            Arc::new(RemoteSessionHandler::files(remote.clone())),
        );
        for tool in Tool::ALL {
            handlers.register(
                tool.session_kind(),
                Arc::new(RemoteSessionHandler::tool(remote.clone(), tool)),
            );
        }
        let dispatcher = Dispatcher::new(
            "web-01",
            tls::load_certs(&config.tls_paths().ca_cert).unwrap(),
            handlers,
            Journal::in_dir(data.path()),
            DispatcherSettings::default(),
        );
        let (stream_end, dispatcher_end) = commands::link();
        let (trigger, stop) = shutdown::channel();
        tokio::spawn(dispatcher.run(dispatcher_end, stop.clone()));
        let settings = StreamSettings {
            heartbeat_interval: Duration::from_millis(200),
            backoff: Backoff::new(Duration::from_millis(20), Duration::from_millis(200)),
            ..StreamSettings::from_config(&config)
        };
        let host = HostInfo {
            hostname: "web-01".into(),
            os_family: OsFamily::Debian,
            os_version: "debian 12".into(),
            package_manager: true,
            hardware: Default::default(),
        };
        let agent = Agent::new(settings, identity, host)
            .with_commands(stream_end)
            .with_remote(remote_end);
        tokio::spawn(async move { agent.run(stop).await.unwrap() });
        Self {
            _pki: pki,
            _data: data,
            pool: pool.clone(),
            hub,
            registry,
            server_id,
            changes,
            remote,
            announced,
            trigger,
        }
    }

    /// A session asked by alice, as `POST /api/servers/{id}/remote-sessions` stores it.
    async fn session(&self) -> Uuid {
        self.session_of("terminal").await
    }

    async fn session_of(&self, kind: &str) -> Uuid {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO remote_sessions (id, server_id, kind, username, token_sha256,
                 token_expires_at, recorded, idle_timeout_seconds)
             VALUES ($1, $2, $4, 'alice', $3, now() + interval '1 minute', $4 = 'terminal', 900)",
        )
        .bind(id)
        .bind(self.server_id)
        .bind(token_hash(TOKEN))
        .bind(kind)
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    /// Runs the session as a browser would; returns its two ends.
    async fn run(
        &self,
        id: Uuid,
    ) -> (
        mpsc::Sender<FromBrowser>,
        mpsc::Receiver<ToBrowser>,
        tokio::task::JoinHandle<String>,
    ) {
        let attached = self.hub.attach(id, TOKEN, 100, 30).await.unwrap();
        let (from_tx, from_rx) = mpsc::channel(16);
        let (to_tx, to_rx) = mpsc::channel(64);
        let hub = self.hub.clone();
        let task = tokio::spawn(async move { hub.run(attached, from_rx, to_tx).await });
        (from_tx, to_rx, task)
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        self.trigger.fire();
    }
}

async fn next(to: &mut mpsc::Receiver<ToBrowser>) -> ToBrowser {
    tokio::time::timeout(TIMEOUT, to.recv())
        .await
        .expect("the session answers")
        .expect("the session runs")
}

db_tests! {
    #[sqlx::test(migrations = "../server/migrations")]
    async fn a_terminal_runs_through_the_stream_sealed_audited_and_recorded(pool: PgPool) {
        let s = Setup::start(&pool, true).await;
        let id = s.session().await;
        let (from, mut to, task) = s.run(id).await;
        assert_eq!(next(&mut to).await, ToBrowser::Waiting);
        assert_eq!(next(&mut to).await, ToBrowser::Opened);
        assert_eq!(s.remote.open_sessions(), 1);
        assert_eq!(s.hub.local_sessions(), 1);

        from.send(FromBrowser::Input(b"echo mf-$((40+2)) $MONITORFLOW_REMOTE_USER\r".to_vec()))
            .await
            .unwrap();
        let mut seen = String::new();
        while !seen.contains("mf-42 alice") {
            match next(&mut to).await {
                ToBrowser::Output(bytes) => seen.push_str(&String::from_utf8_lossy(&bytes)),
                other => panic!("{other:?} before the output; seen {seen:?}"),
            }
        }
        from.send(FromBrowser::Close).await.unwrap();
        let reason = tokio::time::timeout(TIMEOUT, task).await.unwrap().unwrap();
        assert_eq!(reason, "closed by alice");

        let row: (Option<Timestamp>, Option<String>, i64, i64) = sqlx::query_as(
            "SELECT opened_at, close_reason, bytes_in, bytes_out FROM remote_sessions WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(row.0.is_some());
        assert_eq!(row.1.as_deref(), Some("closed by alice"));
        assert!(row.2 > 0 && row.3 > 0, "{row:?}");
        let recorded: Vec<Vec<u8>> =
            sqlx::query_scalar("SELECT output FROM remote_session_recordings WHERE session_id = $1 ORDER BY seq")
                .bind(id)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert!(String::from_utf8_lossy(&recorded.concat()).contains("mf-42 alice"));
        let actions: Vec<String> = sqlx::query_scalar(
            "SELECT action FROM audit_log WHERE action LIKE 'remote_session.%' ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(actions, ["remote_session.open", "remote_session.close"]);
        // The agent reports the command's result on its own stream once the
        // session has ended, which can land after the hub is done: wait for it.
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        loop {
            let command: String = sqlx::query_scalar(
                "SELECT c.state FROM commands c JOIN remote_sessions r ON r.command_id = c.id WHERE r.id = $1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
            if command == "succeeded" {
                break;
            }
            assert_eq!(command, "running", "the command can only end in success");
            assert!(tokio::time::Instant::now() < deadline, "the command stayed running");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        // The agent ends its side too, and says so on the host.
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        while s.remote.open_sessions() > 0 {
            assert!(tokio::time::Instant::now() < deadline, "the agent kept the session");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(s.hub.local_sessions(), 0);
        let said = s.announced.lock().unwrap().clone();
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[0].contains("alice") && said[0].contains("recorded"), "{said:?}");
    }

    #[sqlx::test(migrations = "../server/migrations")]
    async fn a_host_that_did_not_allow_terminals_refuses_and_the_browser_hears_why(pool: PgPool) {
        let s = Setup::start(&pool, false).await;
        let id = s.session().await;
        let (_from, mut to, task) = s.run(id).await;
        assert_eq!(next(&mut to).await, ToBrowser::Waiting);
        let reason = tokio::time::timeout(TIMEOUT, task).await.unwrap().unwrap();
        assert!(reason.contains("remote.terminal"), "{reason}");
        assert_eq!(next(&mut to).await, ToBrowser::Closed(reason));
        assert_eq!(s.remote.open_sessions(), 0);
        assert!(s.announced.lock().unwrap().is_empty());
    }
}

mod rdp {
    //! A fake RDP service: it answers the X.224 request choosing TLS, does
    //! TLS with a certificate of its own, as Windows does, then reads the
    //! client's first PDU and answers with the PDUs it was given.

    use std::net::SocketAddr;
    use std::sync::Arc;

    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::oneshot;

    /// An X.224 connection request asking for TLS and CredSSP, as IronRDP
    /// sends it.
    pub const REQUEST: [u8; 19] = [3, 0, 0, 19, 14, 0xe0, 0, 0, 0, 0, 0, 1, 0, 8, 0, 3, 0, 0, 0];
    /// The service's confirm: TLS.
    pub const CONFIRM: [u8; 19] = [
        3, 0, 0, 19, 14, 0xd0, 0, 0, 0x12, 0x34, 0, 2, 0, 8, 0, 1, 0, 0, 0,
    ];

    pub struct Service {
        pub address: SocketAddr,
        pub certificate: Vec<u8>,
        /// The X.224 request and the client's first PDU through TLS.
        pub seen: oneshot::Receiver<(Vec<u8>, Vec<u8>)>,
    }

    /// Fast-path PDUs of `total` bytes in all, which no recorder decodes:
    /// for a desktop that is not recorded.
    pub fn burst(total: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(total);
        while out.len() < total {
            let length = (total - out.len()).clamp(4, 0x4000);
            out.extend_from_slice(&[0, 0x80 | (length >> 8) as u8, length as u8]);
            out.extend((3..length).map(|n| (n % 251) as u8));
        }
        out
    }

    /// Answers the client's first PDU with `answer`, then keeps the
    /// connection open.
    pub async fn start(answer: Vec<u8>) -> Service {
        start_with(vec![answer]).await
    }

    /// Answers the client's `n`-th PDU with `answers[n]`, then keeps the
    /// connection open.
    pub async fn start_with(answers: Vec<Vec<u8>>) -> Service {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let cert = rcgen::CertificateParams::new(vec!["web-01".to_owned()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let certificate = cert.der().to_vec();
        let config =
            rustls::ServerConfig::builder_with_provider(monitorflow_common::tls::provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(certificate.clone())],
                    PrivateKeyDer::Pkcs8(key.serialize_der().into()),
                )
                .unwrap();
        let (seen_tx, seen) = oneshot::channel();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = vec![0u8; REQUEST.len()];
            socket.read_exact(&mut request).await.unwrap();
            socket.write_all(&CONFIRM).await.unwrap();
            let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
            let mut tls = acceptor.accept(socket).await.unwrap();
            let mut seen_tx = Some(seen_tx);
            for answer in answers {
                // One TPKT: its header gives its length.
                let mut pdu = vec![0u8; 4];
                if tls.read_exact(&mut pdu).await.is_err() {
                    return;
                }
                pdu.resize(usize::from(u16::from_be_bytes([pdu[2], pdu[3]])), 0);
                tls.read_exact(&mut pdu[4..]).await.unwrap();
                if let Some(seen) = seen_tx.take() {
                    let _ = seen.send((request.clone(), pdu));
                }
                tls.write_all(&answer).await.unwrap();
                tls.flush().await.unwrap();
            }
            // Until the client goes.
            let mut rest = Vec::new();
            let _ = tls.read_to_end(&mut rest).await;
        });
        Service {
            address,
            certificate,
            seen,
        }
    }
}

/// The browser's side of a desktop: its RDCleanPath request, then RDP in
/// the clear.
struct Browser {
    to_server: mpsc::Sender<Vec<u8>>,
    from_server: mpsc::Receiver<Vec<u8>>,
    task: tokio::task::JoinHandle<Result<String, desktop::DesktopError>>,
}

impl Setup {
    fn desktop(&self, id: Uuid) -> Browser {
        let first =
            RDCleanPathPdu::new_request(rdp::REQUEST.to_vec(), "web-01".into(), TOKEN.into(), None)
                .unwrap()
                .to_der()
                .unwrap();
        let (to_server, from_browser) = mpsc::channel(64);
        let (to_browser, from_server) = mpsc::channel(64);
        let hub = self.hub.clone();
        let task =
            tokio::spawn(
                async move { desktop::run(hub, id, &first, from_browser, to_browser).await },
            );
        Browser {
            to_server,
            from_server,
            task,
        }
    }
}

async fn received(browser: &mut Browser) -> Vec<u8> {
    tokio::time::timeout(TIMEOUT, browser.from_server.recv())
        .await
        .expect("the proxy answers")
        .expect("the proxy runs")
}

db_tests! {
    #[sqlx::test(migrations = "../server/migrations")]
    async fn a_desktop_reaches_the_rdp_service_through_the_tunnel_at_the_browsers_pace(pool: PgPool) {
        // More than the agent's window and than every buffer on the way.
        const BURST: usize = 4 * 1024 * 1024;
        let burst = rdp::burst(BURST);
        let service = rdp::start(burst.clone()).await;
        let allowed = Allowed { desktop: true, ..Allowed::default() };
        let s = Setup::start_with(&pool, allowed, remote::desktop::connector(service.address)).await;
        let id = s.session_of("desktop").await;
        // A terminal's hello cannot take a desktop's token.
        assert!(s.hub.attach(id, TOKEN, 80, 24).await.is_err());
        let mut browser = s.desktop(id);

        let answer = RDCleanPathPdu::from_der(&received(&mut browser).await).unwrap();
        let RDCleanPath::Response { x224_connection_response, server_cert_chain, server_addr } =
            answer.into_enum().unwrap()
        else {
            panic!("not a response");
        };
        assert_eq!(x224_connection_response.as_bytes(), rdp::CONFIRM);
        assert_eq!(server_cert_chain[0].as_bytes(), service.certificate.as_slice());
        assert_eq!(server_addr, "127.0.0.1:3389");

        // The proxy passes whole PDUs: this one in two halves.
        let initial = sample::connect_initial(&["cliprdr"], false);
        let (half, rest) = initial.split_at(10);
        browser.to_server.send(half.to_vec()).await.unwrap();
        browser.to_server.send(rest.to_vec()).await.unwrap();
        let (request, first) = tokio::time::timeout(TIMEOUT, service.seen).await.unwrap().unwrap();
        assert_eq!(request, rdp::REQUEST);
        assert_eq!(first, initial);
        // A slow browser: the agent waits for it instead of flooding.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut got = Vec::with_capacity(BURST);
        while got.len() < BURST {
            got.extend(received(&mut browser).await);
        }
        assert!(got == burst, "the browser got other bytes than the service sent");

        drop(browser.to_server);
        let reason = tokio::time::timeout(TIMEOUT, browser.task).await.unwrap().unwrap().unwrap();
        assert_eq!(reason, "closed by alice");
        let row: (String, bool, Option<String>, i64, i64) = sqlx::query_as(
            "SELECT kind, recorded, close_reason, bytes_in, bytes_out FROM remote_sessions WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((row.0.as_str(), row.1, row.2.as_deref()), ("desktop", false, Some("closed by alice")));
        assert!(row.3 > 0 && row.4 > BURST as i64, "{row:?}");
        let recorded: i64 = sqlx::query_scalar("SELECT count(*) FROM remote_session_recordings")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(recorded, 0);
        let audit: Vec<(String, String)> = sqlx::query_as(
            "SELECT action, details->>'kind' FROM audit_log WHERE action LIKE 'remote_session.%' ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(audit, [("remote_session.open".into(), "desktop".into()),
                           ("remote_session.close".into(), "desktop".into())]);
        let command: (String, String) = sqlx::query_as(
            "SELECT c.kind, c.state FROM commands c JOIN remote_sessions r ON r.command_id = c.id WHERE r.id = $1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(command, ("remote_desktop".into(), "succeeded".into()));

        let deadline = tokio::time::Instant::now() + TIMEOUT;
        while s.remote.open_sessions() > 0 {
            assert!(tokio::time::Instant::now() < deadline, "the agent kept the session");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let said = s.announced.lock().unwrap().clone();
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[0].contains("alice opened a remote desktop") && !said[0].contains("recorded"), "{said:?}");
    }

    #[sqlx::test(migrations = "../server/migrations")]
    async fn a_recorded_desktop_keeps_pictures_of_its_screen(pool: PgPool) {
        let mut answer = sample::connect_response(1);
        answer.extend(sample::demand_active(64, 48));
        answer.extend(sample::bitmap(4, 8, 2, 2, [200, 100, 50]));
        let service = rdp::start(answer.clone()).await;
        let allowed = Allowed { desktop: true, ..Allowed::default() };
        let s = Setup::start_with(&pool, allowed, remote::desktop::connector(service.address)).await;
        let id = s.session_of("desktop").await;
        sqlx::query("UPDATE remote_sessions SET recorded = true WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        let mut browser = s.desktop(id);
        received(&mut browser).await;
        browser.to_server.send(sample::connect_initial(&["cliprdr"], false)).await.unwrap();
        let mut got = Vec::new();
        while got.len() < answer.len() {
            got.extend(received(&mut browser).await);
        }
        assert!(got == answer, "the browser got other bytes than the service sent");
        drop(browser.to_server);
        let reason = tokio::time::timeout(TIMEOUT, browser.task).await.unwrap().unwrap().unwrap();
        assert_eq!(reason, "closed by alice");
        // The whole screen first; what the service painted then, in the
        // same picture or, a moment after, in one of its own.
        let frames: Vec<(i32, i32, i32, i32, i32, Vec<u8>)> = sqlx::query_as(
            "SELECT x, y, width, height, screen_width, image FROM remote_desktop_frames
             WHERE session_id = $1 ORDER BY seq",
        )
        .bind(id)
        .fetch_all(&pool)
        .await
        .unwrap();
        let parts: Vec<_> = frames.iter().map(|f| (f.0, f.1, f.2, f.3, f.4)).collect();
        assert!(
            parts == [(0, 0, 64, 48, 64)] || parts == [(0, 0, 64, 48, 64), (4, 8, 2, 2, 64)],
            "{parts:?}"
        );
        assert!(frames.iter().all(|f| f.5.starts_with(b"\x89PNG")));
    }

    #[sqlx::test(migrations = "../server/migrations")]
    async fn the_clipboard_passes_where_allowed_and_is_audited(pool: PgPool) {
        let mut first = sample::connect_response(1);
        first.extend(sample::clipboard_offers_text());
        let second = sample::clipboard_text("hello");
        let allowed = Allowed { desktop: true, ..Allowed::default() };
        // A service per session, in turn.
        let mut services = Vec::new();
        for _ in 0..2 {
            services.push(rdp::start_with(vec![first.clone(), second.clone()]).await.address);
        }
        let next = Arc::new(Mutex::new(services));
        let spawner: remote::Spawner = Arc::new(move |spec| {
            let address = next.lock().unwrap().remove(0);
            remote::desktop::connector(address)(spec)
        });
        let s = Setup::start_with(&pool, allowed, spawner).await;
        for clipboard in [true, false] {
            let id = s.session_of("desktop").await;
            sqlx::query("UPDATE remote_sessions SET clipboard = $2 WHERE id = $1")
                .bind(id)
                .bind(clipboard)
                .execute(&pool)
                .await
                .unwrap();
            let mut browser = s.desktop(id);
            received(&mut browser).await;
            browser.to_server.send(sample::connect_initial(&["cliprdr"], false)).await.unwrap();
            // Without the clipboard, the offer does not reach the browser.
            let expected = if clipboard { first.clone() } else { sample::connect_response(1) };
            let mut got = Vec::new();
            while got.len() < expected.len() {
                got.extend(received(&mut browser).await);
            }
            assert!(got == expected, "clipboard {clipboard}");
            browser.to_server.send(sample::clipboard_asks_text()).await.unwrap();
            if clipboard {
                assert_eq!(received(&mut browser).await, second);
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
            drop(browser.to_server);
            tokio::time::timeout(TIMEOUT, browser.task).await.unwrap().unwrap().unwrap();
            let audited: Vec<Value> = sqlx::query_scalar(
                "SELECT details FROM audit_log WHERE action = 'remote_session.clipboard'
                 AND details->>'session_id' = $1",
            )
            .bind(id.to_string())
            .fetch_all(&pool)
            .await
            .unwrap();
            if clipboard {
                assert_eq!(audited.len(), 1);
                assert_eq!(
                    (&audited[0]["direction"], &audited[0]["format"], &audited[0]["bytes"]),
                    (&json!("from_server"), &json!("text"), &json!(12))
                );
            } else {
                assert!(audited.is_empty());
            }
        }
    }

    #[sqlx::test(migrations = "../server/migrations")]
    async fn a_recorded_desktop_refuses_a_screen_it_cannot_read(pool: PgPool) {
        let service = rdp::start(sample::connect_response(0)).await;
        let allowed = Allowed { desktop: true, ..Allowed::default() };
        let s = Setup::start_with(&pool, allowed, remote::desktop::connector(service.address)).await;
        let id = s.session_of("desktop").await;
        sqlx::query("UPDATE remote_sessions SET recorded = true WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        let mut browser = s.desktop(id);
        received(&mut browser).await;
        // The graphics pipeline would bring the screen in a form the
        // recording cannot read.
        browser.to_server.send(sample::connect_initial(&[], true)).await.unwrap();
        let reason = tokio::time::timeout(TIMEOUT, browser.task).await.unwrap().unwrap().unwrap();
        assert!(reason.contains("graphics mode the recording cannot read"), "{reason}");
        let close: String = sqlx::query_scalar("SELECT close_reason FROM remote_sessions WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(close, reason);
    }

    #[sqlx::test(migrations = "../server/migrations")]
    async fn a_desktop_needs_the_hosts_consent_and_its_token(pool: PgPool) {
        // Terminals allowed, desktops not: the browser gets an RDCleanPath error.
        let service = rdp::start(Vec::new()).await;
        let terminal_only = Allowed { terminal: true, ..Allowed::default() };
        let s = Setup::start_with(&pool, terminal_only, remote::desktop::connector(service.address)).await;
        let id = s.session_of("desktop").await;
        let mut browser = s.desktop(id);
        let answer = RDCleanPathPdu::from_der(&received(&mut browser).await).unwrap();
        assert!(answer.error.is_some(), "{answer:?}");
        let reason = tokio::time::timeout(TIMEOUT, browser.task).await.unwrap().unwrap().unwrap();
        assert!(reason.contains("remote.desktop"), "{reason}");
        assert!(s.announced.lock().unwrap().is_empty());

        // A wrong token: refused before anything runs.
        let id = s.session_of("desktop").await;
        sqlx::query("UPDATE remote_sessions SET token_sha256 = sha256('other'::bytea) WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        let mut browser = s.desktop(id);
        let answer = RDCleanPathPdu::from_der(&received(&mut browser).await).unwrap();
        assert_eq!(answer.error.unwrap().http_status_code, Some(401));
        assert!(tokio::time::timeout(TIMEOUT, browser.task).await.unwrap().unwrap().is_err());
    }

    #[sqlx::test(migrations = "../server/migrations")]
    async fn a_desktop_ends_with_why_when_no_service_listens(pool: PgPool) {
        // Allowed, but nothing listens where the agent looks.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let nowhere = closed.local_addr().unwrap();
        drop(closed);
        let allowed = Allowed { desktop: true, ..Allowed::default() };
        let s = Setup::start_with(&pool, allowed, remote::desktop::connector(nowhere)).await;
        let id = s.session_of("desktop").await;
        let mut browser = s.desktop(id);
        let answer = RDCleanPathPdu::from_der(&received(&mut browser).await).unwrap();
        assert!(answer.error.is_some(), "{answer:?}");
        let reason = tokio::time::timeout(TIMEOUT, browser.task).await.unwrap().unwrap().unwrap();
        assert!(reason.contains("cannot reach the remote desktop service"), "{reason}");
    }
}

/// A picture of a desktop's recording: its place, the screen's size and
/// the PNG.
type Picture = (i32, i32, i32, i32, i32, i32, Vec<u8>);

/// A real RDP service through the proxy, as the web client reaches it:
/// `MF_RDP_PORT` on loopback, with the account `rdp_client` reads.
/// `MF_RDP_SAVE_TO` keeps the first whole picture there, to look at.
#[sqlx::test(migrations = "../server/migrations")]
#[ignore = "needs an RDP service on 127.0.0.1:MF_RDP_PORT, and DATABASE_URL"]
async fn a_real_rdp_service_is_recorded_through_the_proxy(pool: PgPool) {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], rdp_client::port()));
    let allowed = Allowed {
        desktop: true,
        ..Allowed::default()
    };
    let s = Setup::start_with(&pool, allowed, remote::desktop::connector(address)).await;
    let id = s.session_of("desktop").await;
    sqlx::query("UPDATE remote_sessions SET recorded = true WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let (to_server, from_browser) = mpsc::channel::<Vec<u8>>(64);
    let (to_browser, mut from_server) = mpsc::channel::<Vec<u8>>(64);
    let (first_tx, first_rx) = tokio::sync::oneshot::channel::<Vec<u8>>();
    let hub = s.hub.clone();
    let task = tokio::spawn(async move {
        let first = first_rx.await.unwrap();
        desktop::run(hub, id, &first, from_browser, to_browser).await
    });
    // The browser's WebSocket as a stream for the client: the proxy's
    // first answer to the RDCleanPath request, then RDP both ways.
    let (client, browser) = tokio::io::duplex(64 * 1024);
    let (answer_tx, answer_rx) = tokio::sync::oneshot::channel::<Vec<u8>>();
    let (mut browser_read, mut browser_write) = tokio::io::split(browser);
    tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        let Some(answer) = from_server.recv().await else {
            return;
        };
        let _ = answer_tx.send(answer);
        while let Some(bytes) = from_server.recv().await {
            if browser_write.write_all(&bytes).await.is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let mut buffer = vec![0u8; 16 * 1024];
        while let Ok(n) = browser_read.read(&mut buffer).await {
            if n == 0 || to_server.send(buffer[..n].to_vec()).await.is_err() {
                break;
            }
        }
    });
    let request = |x224: Vec<u8>| async move {
        let pdu = RDCleanPathPdu::new_request(x224, "web-01".into(), TOKEN.into(), None)
            .unwrap()
            .to_der()
            .unwrap();
        first_tx.send(pdu).unwrap();
        let answer = answer_rx.await.map_err(|_| "the proxy closed".to_owned())?;
        match RDCleanPathPdu::from_der(&answer).unwrap().into_enum() {
            Ok(RDCleanPath::Response {
                x224_connection_response,
                server_cert_chain,
                ..
            }) => Ok((
                x224_connection_response.as_bytes().to_vec(),
                server_cert_chain[0].as_bytes().to_vec(),
            )),
            other => Err(format!("the proxy refused: {other:?}")),
        }
    };
    let account = rdp_client::Account::from_env();
    let screen = tokio::time::timeout(
        rdp_client::TIMEOUT,
        rdp_client::through_cleanpath(request, client, &account),
    )
    .await
    .expect("the first picture within the time")
    .expect("connected and drawn");
    eprintln!(
        "first picture: {} by {}, {} pixels lit",
        screen.width, screen.height, screen.lit
    );
    // A second for the recorder's next picture, then the end.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    s.hub.close(id, "alice").await.unwrap();
    let reason = tokio::time::timeout(TIMEOUT, task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(reason, "closed by alice");
    let frames: Vec<Picture> = sqlx::query_as(
        "SELECT x, y, width, height, screen_width, screen_height, image
         FROM remote_desktop_frames WHERE session_id = $1 ORDER BY seq",
    )
    .bind(id)
    .fetch_all(&pool)
    .await
    .unwrap();
    for f in &frames {
        eprintln!(
            "picture at {},{} of {} by {} on {} by {}: {} bytes",
            f.0,
            f.1,
            f.2,
            f.3,
            f.4,
            f.5,
            f.6.len()
        );
    }
    let whole = frames
        .iter()
        .find(|f| f.0 == 0 && f.1 == 0 && (f.2, f.3) == (f.4, f.5));
    let whole = whole.expect("a picture of the whole screen");
    assert_eq!(
        (whole.4, whole.5),
        (i32::from(screen.width), i32::from(screen.height))
    );
    if let Ok(dir) = std::env::var("MF_RDP_SAVE_TO") {
        let last = frames
            .iter()
            .rev()
            .find(|f| f.0 == 0 && f.1 == 0 && (f.2, f.3) == (f.4, f.5))
            .unwrap();
        std::fs::write(std::path::Path::new(&dir).join("first.png"), &whole.6).unwrap();
        std::fs::write(std::path::Path::new(&dir).join("last.png"), &last.6).unwrap();
    }
}

mod files {
    //! Files sessions through the hub's operations, as the API calls them.

    use monitorflow_common::redact::Secret;
    use monitorflow_common::remote_files::{code, System};
    use monitorflow_server::api::auth::CSRF_HEADER;
    use monitorflow_server::api::users::{self, GrantScope};
    use monitorflow_server::api::{self, ApiSettings, ApiState, Role};
    use monitorflow_server::remote::files::{FilesError, Opener};

    use super::*;

    async fn opener(s: &Setup, max_bytes: u64) -> Opener {
        let user_id: Uuid = sqlx::query_scalar(
            "INSERT INTO users (username, password_hash) VALUES ('alice', '$argon2id$x') RETURNING id",
        )
        .fetch_one(&s.pool)
        .await
        .unwrap();
        Opener {
            server_id: s.server_id,
            peer_id: "web-01".into(),
            hostname: "web-01".into(),
            system: System::Linux,
            user_id,
            username: "alice".into(),
            idle_timeout_seconds: 900,
            max_bytes,
        }
    }

    async fn files_setup(pool: &PgPool, files: bool) -> Setup {
        let allowed = Allowed {
            files,
            ..Allowed::default()
        };
        let unused = remote::desktop::connector("127.0.0.1:9".parse().unwrap());
        Setup::start_with(pool, allowed, unused).await
    }

    async fn audited(pool: &PgPool) -> Vec<(String, Value)> {
        sqlx::query_as(
            "SELECT action, details FROM audit_log
             WHERE action LIKE 'remote_files.%' ORDER BY id",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    }

    db_tests! {
        #[sqlx::test(migrations = "../server/migrations")]
        async fn files_are_listed_moved_sent_and_fetched_sealed_and_audited(pool: PgPool) {
            let s = files_setup(&pool, true).await;
            let dir = TempDir::new().unwrap();
            let root = dir.path().to_str().unwrap().to_owned();
            let big: Vec<u8> = (0..700_000).map(|i| (i % 253) as u8).collect();
            std::fs::write(dir.path().join("big.bin"), &big).unwrap();
            let opener = opener(&s, 1 << 20).await;
            let files = s.hub.files(opener.clone()).await.unwrap();
            // The same person on the same server shares the session.
            let again = s.hub.files(opener.clone()).await.unwrap();
            assert_eq!(files.id(), again.id());

            let roots = tokio::time::timeout(TIMEOUT, files.roots()).await.unwrap().unwrap();
            assert_eq!(roots.system, "linux");
            let listing = files.list(&root).await.unwrap();
            assert_eq!(listing.entries[0].name, "big.bin");

            // A download, read as the caller asks, a window at a time.
            let big_path = format!("{root}/big.bin");
            let mut download = files.download(&big_path).await.unwrap();
            assert_eq!(download.start().size, big.len() as u64);
            let mut received = Vec::new();
            while let Some(chunk) = download.chunk().await.unwrap() {
                received.extend(chunk);
            }
            assert_eq!(received, big);

            // An upload lands whole, through the agent's temporary file.
            let sent = format!("{root}/sub/sent.bin");
            files.create_folder(&format!("{root}/sub")).await.unwrap();
            let mut upload = files.upload(&sent, big.len() as u64, false).await.unwrap();
            for part in big.chunks(100_000) {
                upload.write(part).await.unwrap();
            }
            assert_eq!(upload.finish().await.unwrap().size, big.len() as u64);
            assert_eq!(std::fs::read(&sent).unwrap(), big);

            // Renaming, moving, a refused change, deleting.
            let renamed = format!("{root}/sub/renamed.bin");
            files.rename(&sent, &renamed, false).await.unwrap();
            files.rename(&renamed, &format!("{root}/moved.bin"), false).await.unwrap();
            let refused = files.rename(&format!("{root}/moved.bin"), &big_path, false).await;
            assert!(matches!(&refused, Err(FilesError::Agent(e)) if e.code == code::EXISTS), "{refused:?}");
            let deleted = files.delete(&format!("{root}/sub"), true).await.unwrap();
            assert_eq!(deleted.entries, 1);

            // Paths are checked here before they reach the agent.
            assert!(matches!(files.list("relative").await, Err(FilesError::Invalid(_))));
            assert!(matches!(files.list(&format!("{root}/../etc")).await, Err(FilesError::Invalid(_))));
            // Past the largest transfer, refused before the agent hears of it.
            assert!(matches!(files.upload(&sent, 2 << 20, false).await, Err(FilesError::TooLarge(_))));

            let actions: Vec<String> = audited(&pool).await.into_iter().map(|(a, _)| a).collect();
            assert_eq!(
                actions,
                [
                    "remote_files.download",
                    "remote_files.create_folder",
                    "remote_files.upload",
                    "remote_files.rename",
                    "remote_files.move",
                    // Refused, and audited with why.
                    "remote_files.rename",
                    "remote_files.delete",
                ]
            );
            let details = audited(&pool).await;
            assert_eq!(details[0].1["path"], json!(big_path));
            assert_eq!(details[0].1["size"], json!(big.len()));
            assert_eq!(details[0].1["kind"], json!("files"));
            assert_eq!(details[5].1["outcome"], json!("exists"));
            // Never what the files hold.
            assert!(!details.iter().any(|(_, d)| d.to_string().contains("chunk")));

            let row: (String, bool, Option<Timestamp>, i64, i64) = sqlx::query_as(
                "SELECT kind, recorded, opened_at, bytes_in, bytes_out FROM remote_sessions WHERE id = $1",
            )
            .bind(files.id())
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(row.0, "files");
            assert!(!row.1 && row.2.is_some());
            assert_eq!(s.remote.open_sessions(), 1);
            let said = s.announced.lock().unwrap().clone();
            assert!(said[0].contains("alice opened a file transfer session"), "{said:?}");
        }

        #[sqlx::test(migrations = "../server/migrations")]
        async fn the_api_streams_files_both_ways_over_http(pool: PgPool) {
            let s = files_setup(&pool, true).await;
            // Its Hello writes what it reports; this agent's test stream
            // reports nothing, so the API is told after it.
            let deadline = tokio::time::Instant::now() + TIMEOUT;
            while s.registry.live(monitorflow_common::tls::PeerRole::Agent, "web-01").is_none() {
                assert!(tokio::time::Instant::now() < deadline, "the agent never connected");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            sqlx::query("UPDATE servers SET command_kinds = '{\"remote_files\": \"accepted\"}', kind = 'agent' WHERE id = $1")
                .bind(s.server_id)
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("UPDATE remote_access_settings SET files_max_bytes = 2097152")
                .execute(&pool)
                .await
                .unwrap();
            users::create_user_with(&pool, "root", &Secret::new("correct horse battery"), Role::Administrator, GrantScope::Global, "test")
                .await
                .unwrap();
            let state = ApiState::new(pool.clone(), s.registry.clone(), ApiSettings::default())
                .with_remote(s.hub.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, api::router(state)).await });
            let http = reqwest::Client::new();
            let login = http
                .post(format!("{base}/api/auth/login"))
                .header(CSRF_HEADER, "1")
                .json(&json!({"username": "root", "password": "correct horse battery"}))
                .send()
                .await
                .unwrap();
            assert!(login.status().is_success(), "{}", login.status());
            let cookie = login.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
            let files = format!("{base}/api/servers/{}/files", s.server_id);

            let dir = TempDir::new().unwrap();
            let root = dir.path().to_str().unwrap().to_owned();
            let big: Vec<u8> = (0..1_500_000).map(|i| (i % 241) as u8).collect();
            // Sent as the page sends it: the raw body, with its length.
            let sent = http
                .put(format!("{files}/content"))
                .query(&[("path", format!("{root}/big.bin"))])
                .header("cookie", &cookie)
                .header(CSRF_HEADER, "1")
                .body(big.clone())
                .send()
                .await
                .unwrap();
            assert_eq!(sent.status(), reqwest::StatusCode::CREATED, "{:?}", sent.text().await);
            assert_eq!(std::fs::read(dir.path().join("big.bin")).unwrap(), big);
            // Fetched back, streamed, with its name and size.
            let fetched = http
                .get(format!("{files}/content"))
                .query(&[("path", format!("{root}/big.bin"))])
                .header("cookie", &cookie)
                .send()
                .await
                .unwrap();
            assert_eq!(fetched.status(), reqwest::StatusCode::OK);
            assert_eq!(fetched.headers()["content-length"], big.len().to_string().as_str());
            assert!(fetched.headers()["content-disposition"].to_str().unwrap().contains("big.bin"));
            assert_eq!(fetched.bytes().await.unwrap().to_vec(), big);
            // The same name again without overwrite; then too large.
            let again = http
                .put(format!("{files}/content"))
                .query(&[("path", format!("{root}/big.bin"))])
                .header("cookie", &cookie)
                .header(CSRF_HEADER, "1")
                .body(vec![1u8; 10])
                .send()
                .await
                .unwrap();
            assert_eq!(again.status(), reqwest::StatusCode::CONFLICT);
            assert_eq!(again.json::<Value>().await.unwrap()["code"], "exists");
            let too_large = http
                .put(format!("{files}/content"))
                .query(&[("path", format!("{root}/huge.bin"))])
                .header("cookie", &cookie)
                .header(CSRF_HEADER, "1")
                .body(vec![0u8; 3 << 20])
                .send()
                .await
                .unwrap();
            assert_eq!(too_large.status(), reqwest::StatusCode::PAYLOAD_TOO_LARGE);
            assert!(!dir.path().join("huge.bin").exists());
            // A listing, a folder, a move, a deletion.
            let listing: Value = http.get(&files).query(&[("path", &root)]).header("cookie", &cookie)
                .send().await.unwrap().json().await.unwrap();
            assert_eq!(listing["entries"][0]["path"], json!(format!("{root}/big.bin")));
            let created = http.post(format!("{files}/folders")).header("cookie", &cookie).header(CSRF_HEADER, "1")
                .json(&json!({"path": format!("{root}/sub")})).send().await.unwrap();
            assert_eq!(created.status(), reqwest::StatusCode::CREATED);
            let moved = http.post(format!("{files}/move")).header("cookie", &cookie).header(CSRF_HEADER, "1")
                .json(&json!({"from": format!("{root}/big.bin"), "to": format!("{root}/sub/big.bin")}))
                .send().await.unwrap();
            assert_eq!(moved.status(), reqwest::StatusCode::OK);
            let not_empty = http.delete(&files).query(&[("path", format!("{root}/sub"))])
                .header("cookie", &cookie).header(CSRF_HEADER, "1").send().await.unwrap();
            assert_eq!(not_empty.json::<Value>().await.unwrap()["code"], "not_empty");
            let deleted: Value = http.delete(&files).query(&[("path", format!("{root}/sub")), ("recursive", "true".into())])
                .header("cookie", &cookie).header(CSRF_HEADER, "1").send().await.unwrap().json().await.unwrap();
            assert_eq!(deleted["size"], json!(big.len()));
            let actions: Vec<String> = audited(&pool).await.into_iter().map(|(a, _)| a).collect();
            assert_eq!(
                actions,
                [
                    "remote_files.upload",
                    "remote_files.download",
                    "remote_files.create_folder",
                    "remote_files.move",
                    "remote_files.delete",
                    "remote_files.delete",
                ]
            );
        }

        #[sqlx::test(migrations = "../server/migrations")]
        async fn a_host_that_did_not_allow_files_refuses_them(pool: PgPool) {
            let s = files_setup(&pool, false).await;
            let opener = opener(&s, 1 << 20).await;
            let files = s.hub.files(opener).await.unwrap();
            let refused = tokio::time::timeout(TIMEOUT, files.roots()).await.unwrap();
            match refused {
                Err(FilesError::Closed(reason)) => assert!(reason.contains("remote.files"), "{reason}"),
                other => panic!("{other:?}"),
            }
            assert_eq!(s.remote.open_sessions(), 0);
            assert!(audited(&pool).await.is_empty());
        }
    }
}

mod tools {
    //! Tool sessions through the hub, as the API calls them (ADR-0241).

    use monitorflow_common::config::ToolAccess;
    use monitorflow_common::proto::v1::{tool_answer, Command, ToolAnswer, ToolChanged};
    use monitorflow_common::remote_tools::{code, error, Tool, CHANGE_LIFETIME_MS};
    use monitorflow_server::remote::tools::{Opener, ToolsError};
    use rustls::pki_types::CertificateDer;

    use super::*;

    /// The privileged side: checks each change's signature as the
    /// helpers do, and keeps it.
    pub struct Recorder {
        pub ca: Vec<CertificateDer<'static>>,
        pub changes: Arc<Mutex<Vec<Command>>>,
    }

    #[async_trait::async_trait]
    impl remote::tools::Privileged for Recorder {
        async fn change(&self, command: &Command) -> ToolAnswer {
            if let Err(e) = monitorflow_common::command::verify(command, &self.ca) {
                return error(code::INVALID, e.to_string());
            }
            self.changes.lock().unwrap().push(command.clone());
            ToolAnswer {
                body: Some(tool_answer::Body::Changed(Box::new(ToolChanged {
                    message: "done".into(),
                    ..ToolChanged::default()
                }))),
            }
        }
    }

    fn opener(s: &Setup, user_id: Uuid, tool: Tool) -> Opener {
        Opener {
            server_id: s.server_id,
            peer_id: "web-01".into(),
            hostname: "web-01".into(),
            user_id,
            username: "alice".into(),
            idle_timeout_seconds: 900,
            tool,
        }
    }

    db_tests! {
        #[sqlx::test(migrations = "../server/migrations")]
        async fn a_change_crosses_a_tool_session_signed_in_parts_and_audited(pool: PgPool) {
            let allowed = Allowed { processes: ToolAccess::Change, ..Allowed::default() };
            let unused = remote::desktop::connector("127.0.0.1:9".parse().unwrap());
            let s = Setup::start_with(&pool, allowed, unused).await;
            let alice: Uuid = sqlx::query_scalar(
                "INSERT INTO users (username, password_hash) VALUES ('alice', '$argon2id$x') RETURNING id",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            let processes = opener(&s, alice, Tool::Processes);
            let session = s.hub.tool(processes.clone()).await.unwrap();
            // The same person on the same server shares the tool's session.
            assert_eq!(session.id(), s.hub.tool(processes.clone()).await.unwrap().id());

            // A change larger than a part crosses in several.
            let payload: Vec<u8> = (0..10_000).map(|i| i as u8).collect();
            let done = tokio::time::timeout(TIMEOUT, session.change(payload.clone())).await.unwrap();
            assert_eq!(done.as_ref().unwrap().message, "done");
            session.record("remote_processes.end", json!({ "pid": 42 }), &done).await.unwrap();
            let changes = s.changes.lock().unwrap().clone();
            assert_eq!(changes.len(), 1);
            let change = &changes[0];
            assert_eq!(change.kind, Tool::Processes.change_kind());
            assert_eq!(change.agent_id, "web-01");
            assert_eq!(change.payload, payload);
            assert_eq!(change.expires_at_unix_ms - change.issued_at_unix_ms, CHANGE_LIFETIME_MS);

            let (action, details): (String, Value) = sqlx::query_as(
                "SELECT action, details FROM audit_log WHERE action = 'remote_processes.end'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(action, "remote_processes.end");
            assert_eq!(details["outcome"], "done");
            assert_eq!(details["kind"], "processes");
            assert_eq!(details["session_id"], json!(session.id()));
            let (kind, recorded): (String, bool) =
                sqlx::query_as("SELECT kind, recorded FROM remote_sessions WHERE id = $1")
                    .bind(session.id())
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!((kind.as_str(), recorded), ("processes", false));

            // The processes consent opens no services session.
            let services = s.hub.tool(opener(&s, alice, Tool::Services)).await.unwrap();
            let refused = tokio::time::timeout(TIMEOUT, services.change(vec![1])).await.unwrap();
            let Err(ToolsError::Closed(why)) = &refused else { panic!("{refused:?}") };
            assert!(why.contains("remote.services"), "{why}");
            // Nothing went out: nothing to audit.
            services.record("remote_services.stop", json!({}), &refused).await.unwrap();
            let audited: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM audit_log WHERE action = 'remote_services.stop'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(audited, 0);
            assert_eq!(s.changes.lock().unwrap().len(), 1);
        }
    }
}

mod processes {
    //! The Processes tab's routes over HTTP, through a real agent's
    //! session (ADR-0241).

    use monitorflow_common::config::ToolAccess;
    use monitorflow_common::proto::v1::ProcessEnd;
    use monitorflow_common::redact::Secret;
    use monitorflow_server::api::auth::CSRF_HEADER;
    use monitorflow_server::api::users::{self, GrantScope};
    use monitorflow_server::api::{self, ApiSettings, ApiState, Role};
    use prost::Message;

    use super::*;

    db_tests! {
        #[sqlx::test(migrations = "../server/migrations")]
        async fn the_api_lists_processes_and_ends_one_signed_and_audited(pool: PgPool) {
            let allowed = Allowed { processes: ToolAccess::Change, ..Allowed::default() };
            let unused = remote::desktop::connector("127.0.0.1:9".parse().unwrap());
            let s = Setup::start_with(&pool, allowed, unused).await;
            let deadline = tokio::time::Instant::now() + TIMEOUT;
            while s.registry.live(monitorflow_common::tls::PeerRole::Agent, "web-01").is_none() {
                assert!(tokio::time::Instant::now() < deadline, "the agent never connected");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            // What the agent's Hello would report.
            sqlx::query(
                "UPDATE servers SET kind = 'agent', command_kinds =
                     '{\"remote_processes\": \"accepted\", \"process_change\": \"accepted\"}'
                 WHERE id = $1",
            )
            .bind(s.server_id)
            .execute(&pool)
            .await
            .unwrap();
            users::create_user_with(&pool, "root", &Secret::new("correct horse battery"), Role::Administrator, GrantScope::Global, "test")
                .await
                .unwrap();
            let state = ApiState::new(pool.clone(), s.registry.clone(), ApiSettings::default())
                .with_remote(s.hub.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, api::router(state)).await });
            let http = reqwest::Client::new();
            let login = http
                .post(format!("{base}/api/auth/login"))
                .header(CSRF_HEADER, "1")
                .json(&json!({"username": "root", "password": "correct horse battery"}))
                .send()
                .await
                .unwrap();
            assert!(login.status().is_success(), "{}", login.status());
            let cookie = login.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
            let processes = format!("{base}/api/servers/{}/processes", s.server_id);

            // This test's own process is in the list, read through the agent.
            let listed = http.get(&processes).header("cookie", &cookie).send().await.unwrap();
            assert_eq!(listed.status(), reqwest::StatusCode::OK);
            let listed: Value = listed.json().await.unwrap();
            assert_eq!(listed["can_end"], true);
            assert!(listed["processors"].as_u64().unwrap() > 0);
            let me = listed["processes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["pid"] == std::process::id())
                .cloned()
                .expect("this process");
            assert!(me["command_line"].is_string(), "{me}");

            // Ending it reaches the privileged side as a signed command.
            let end = |pid: Value| {
                http.post(format!("{processes}/end"))
                    .header("cookie", &cookie)
                    .header(CSRF_HEADER, "1")
                    .json(&json!({"pid": pid, "started_at_ms": me["started_at_ms"]}))
                    .send()
            };
            let ended = end(me["pid"].clone()).await.unwrap();
            assert_eq!(ended.status(), reqwest::StatusCode::OK, "{:?}", ended.text().await);
            let change = s.changes.lock().unwrap()[0].clone();
            assert_eq!(change.kind, "process_change");
            let payload = ProcessEnd::decode(change.payload.as_slice()).unwrap();
            assert_eq!(payload.pid, std::process::id());
            assert_eq!(Some(payload.started_at_ms), me["started_at_ms"].as_i64());
            let (details,): (Value,) = sqlx::query_as(
                "SELECT details FROM audit_log WHERE action = 'remote_processes.end'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(details["outcome"], "done");
            assert_eq!(details["pid"], std::process::id());
            assert!(details.get("command_line").is_none());

            // Process 1 is refused before anything is sent.
            let init = end(json!(1)).await.unwrap();
            assert_eq!(init.status(), reqwest::StatusCode::CONFLICT);
            assert_eq!(init.json::<Value>().await.unwrap()["code"], "protected");
            assert_eq!(s.changes.lock().unwrap().len(), 1);
        }
    }
}

mod services {
    //! The Services tab's routes over HTTP, through a real agent's
    //! session (ADR-0241).

    use monitorflow_common::config::ToolAccess;
    use monitorflow_common::proto::v1::ServiceChange;
    use monitorflow_common::redact::Secret;
    use monitorflow_server::api::auth::CSRF_HEADER;
    use monitorflow_server::api::users::{self, GrantScope};
    use monitorflow_server::api::{self, ApiSettings, ApiState, Role};
    use prost::Message;

    use super::*;

    db_tests! {
        #[sqlx::test(migrations = "../server/migrations")]
        async fn the_api_lists_services_and_restarts_one_signed_and_audited(pool: PgPool) {
            let allowed = Allowed { services: ToolAccess::Change, ..Allowed::default() };
            let unused = remote::desktop::connector("127.0.0.1:9".parse().unwrap());
            let s = Setup::start_with(&pool, allowed, unused).await;
            let deadline = tokio::time::Instant::now() + TIMEOUT;
            while s.registry.live(monitorflow_common::tls::PeerRole::Agent, "web-01").is_none() {
                assert!(tokio::time::Instant::now() < deadline, "the agent never connected");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            // What the agent's Hello would report, on Linux.
            sqlx::query(
                "UPDATE servers SET kind = 'agent', os_family = 'debian', command_kinds =
                     '{\"remote_services\": \"accepted\", \"service_change\": \"accepted\"}'
                 WHERE id = $1",
            )
            .bind(s.server_id)
            .execute(&pool)
            .await
            .unwrap();
            users::create_user_with(&pool, "root", &Secret::new("correct horse battery"), Role::Administrator, GrantScope::Global, "test")
                .await
                .unwrap();
            let state = ApiState::new(pool.clone(), s.registry.clone(), ApiSettings::default())
                .with_remote(s.hub.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, api::router(state)).await });
            let http = reqwest::Client::new();
            let login = http
                .post(format!("{base}/api/auth/login"))
                .header(CSRF_HEADER, "1")
                .json(&json!({"username": "root", "password": "correct horse battery"}))
                .send()
                .await
                .unwrap();
            assert!(login.status().is_success(), "{}", login.status());
            let cookie = login.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
            let services = format!("{base}/api/servers/{}/services", s.server_id);

            // The machine's own services, read through the agent where it
            // runs systemd.
            let listed = http.get(&services).header("cookie", &cookie).send().await.unwrap();
            if std::path::Path::new("/run/systemd/system").exists() {
                assert_eq!(listed.status(), reqwest::StatusCode::OK);
                let listed: Value = listed.json().await.unwrap();
                assert_eq!(listed["can_change"], true);
                let all = listed["services"].as_array().unwrap();
                assert!(!all.is_empty());
                assert!(all.iter().all(|s| s["name"].as_str().unwrap().ends_with(".service")));
            } else {
                assert_eq!(listed.status(), reqwest::StatusCode::CONFLICT);
                assert_eq!(listed.json::<Value>().await.unwrap()["code"], "unsupported");
            }

            // A restart reaches the privileged side as a signed command.
            let act = |name: &str, action: &str| {
                http.post(format!("{services}/actions"))
                    .header("cookie", &cookie)
                    .header(CSRF_HEADER, "1")
                    .json(&json!({"name": name, "action": action}))
                    .send()
            };
            let done = act("nginx.service", "restart").await.unwrap();
            assert_eq!(done.status(), reqwest::StatusCode::OK, "{:?}", done.text().await);
            let change = s.changes.lock().unwrap()[0].clone();
            assert_eq!(change.kind, "service_change");
            let payload = ServiceChange::decode(change.payload.as_slice()).unwrap();
            assert_eq!((payload.name.as_str(), payload.action.as_str()), ("nginx.service", "restart"));
            let (details,): (Value,) = sqlx::query_as(
                "SELECT details FROM audit_log WHERE action = 'remote_services.restart'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(details["outcome"], "done");
            assert_eq!(details["name"], "nginx.service");

            // The agent's own unit keeps running: refused before anything
            // is sent; starting it is not refused.
            let stop = act("monitorflow-agent.service", "stop").await.unwrap();
            assert_eq!(stop.status(), reqwest::StatusCode::CONFLICT);
            assert_eq!(stop.json::<Value>().await.unwrap()["code"], "protected");
            assert_eq!(s.changes.lock().unwrap().len(), 1);
            let start = act("monitorflow-agent.service", "start").await.unwrap();
            assert_eq!(start.status(), reqwest::StatusCode::OK);
            assert_eq!(s.changes.lock().unwrap().len(), 2);
        }
    }
}
