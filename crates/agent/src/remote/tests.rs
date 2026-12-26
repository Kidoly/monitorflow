use std::sync::Mutex as StdMutex;

use monitorflow_common::proto::v1::RemoteResize;
use monitorflow_common::remote::ServerHandshake;
use rcgen::{CertificateParams, CertifiedIssuer, KeyPair, SanType};
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};

use super::*;
use crate::commands::Handler;

const SESSION: &str = "0b5c8a52-6c43-4a6e-8f1e-9d8a3f1c2b7e";

struct TestProof {
    cert: Vec<u8>,
    key: EcdsaKeyPair,
}

impl Proof for TestProof {
    fn certificate(&self) -> Vec<u8> {
        self.cert.clone()
    }

    fn sign(&self, message: &[u8]) -> Option<Vec<u8>> {
        self.key
            .sign(&SystemRandom::new(), message)
            .ok()
            .map(|s| s.as_ref().to_vec())
    }
}

fn proof(id: &str) -> TestProof {
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca = CertifiedIssuer::self_signed(
        params,
        KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap(),
    )
    .unwrap();
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.subject_alt_names = vec![SanType::URI(
        format!("monitorflow://agent/{id}").try_into().unwrap(),
    )];
    let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let cert = params.signed_by(&key, &ca).unwrap();
    TestProof {
        cert: cert.der().to_vec(),
        key: EcdsaKeyPair::from_pkcs8(
            &ECDSA_P256_SHA256_ASN1_SIGNING,
            &key.serialize_der(),
            &SystemRandom::new(),
        )
        .unwrap(),
    }
}

/// What the fake terminal saw.
#[derive(Default)]
struct Seen {
    specs: Vec<Spec>,
    resized: Vec<(u16, u16)>,
    killed: usize,
}

/// The test's end of the fake terminal.
struct Fake {
    seen: Arc<StdMutex<Seen>>,
    /// Every terminal's output, so none closes before the test says.
    output: Arc<StdMutex<Vec<mpsc::Sender<Vec<u8>>>>>,
    input: Arc<StdMutex<Option<std::sync::mpsc::Receiver<Vec<u8>>>>>,
}

struct FakeControl(Arc<StdMutex<Seen>>);

impl Control for FakeControl {
    fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()> {
        self.0.lock().unwrap().resized.push((cols, rows));
        Ok(())
    }

    fn kill(&mut self) {
        self.0.lock().unwrap().killed += 1;
    }
}

fn fake() -> (Fake, Spawner) {
    let fake = Fake {
        seen: Arc::default(),
        output: Arc::default(),
        input: Arc::default(),
    };
    let (seen, output, input) = (fake.seen.clone(), fake.output.clone(), fake.input.clone());
    let spawner: Spawner = Arc::new(move |spec: &Spec| {
        seen.lock().unwrap().specs.push(spec.clone());
        let (output_tx, output_rx) = mpsc::channel(16);
        let (input_tx, input_rx) = std::sync::mpsc::sync_channel(INPUT_QUEUE);
        output.lock().unwrap().push(output_tx);
        *input.lock().unwrap() = Some(input_rx);
        Ok(Terminal {
            output: output_rx,
            input: input_tx,
            control: Box::new(FakeControl(seen.clone())),
        })
    });
    (fake, spawner)
}

struct Setup {
    handler: RemoteSessionHandler,
    remote: Remote,
    end: StreamEnd,
    fake: Fake,
    announced: Arc<StdMutex<Vec<String>>>,
}

fn setup(enabled: bool) -> Setup {
    with(
        Allowed {
            terminal: enabled,
            desktop: false,
            files: false,
            ..Allowed::default()
        },
        Kind::Terminal,
    )
}

/// Sessions as `allowed` says, with the handler of `kind`; both kinds
/// start the fake.
fn with(allowed: Allowed, kind: Kind) -> Setup {
    let (fake, spawner) = fake();
    let announced: Arc<StdMutex<Vec<String>>> = Arc::default();
    let said = announced.clone();
    let (remote, end) = link(
        allowed,
        Box::new(proof("web-1")),
        Spawners {
            terminal: spawner.clone(),
            desktop: spawner.clone(),
            files: spawner.clone(),
            tools: spawner,
        },
        Arc::new(move |m| said.lock().unwrap().push(m)),
    );
    let handler = match kind {
        Kind::Terminal => RemoteSessionHandler::new(remote.clone()),
        Kind::Desktop => RemoteSessionHandler::desktop(remote.clone()),
        Kind::Files => RemoteSessionHandler::files(remote.clone()),
        Kind::Tool(tool) => RemoteSessionHandler::tool(remote.clone(), tool),
    };
    Setup {
        handler,
        remote,
        end,
        fake,
        announced,
    }
}

fn desktop(server: &ServerHandshake) -> RemoteSessionOpen {
    RemoteSessionOpen {
        kind: DESKTOP.into(),
        cols: 0,
        rows: 0,
        recorded: false,
        ..open(server)
    }
}

fn open(server: &ServerHandshake) -> RemoteSessionOpen {
    RemoteSessionOpen {
        session_id: SESSION.into(),
        kind: TERMINAL.into(),
        server_key: server.public_key().to_vec(),
        cols: 120,
        rows: 40,
        requested_by: "alice".into(),
        idle_timeout_seconds: 600,
        recorded: true,
        max_transfer_bytes: 0,
    }
}

/// Opens a session and returns the server's channel.
async fn opened(setup: &mut Setup) -> Channel {
    let server = ServerHandshake::new().unwrap();
    let output = setup.handler.run(&open(&server).encode_to_vec()).await;
    assert_eq!(output.error, None, "{output:?}");
    let frame = setup.end.up.recv().await.unwrap();
    let Some(remote_frame::Body::Opened(opened)) = frame.body else {
        panic!("{frame:?}")
    };
    server
        .finish(SESSION, "web-1", &opened, |_| Ok(()))
        .unwrap()
}

fn sealed(channel: &mut Channel, data: RemoteData) -> RemoteFrame {
    let (counter, sealed) = channel.seal(&data);
    RemoteFrame {
        session_id: SESSION.into(),
        body: Some(remote_frame::Body::Sealed(sealed)),
        counter,
    }
}

/// The next sealed frame up, opened, or the closing reason.
async fn next(setup: &mut Setup, channel: &mut Channel) -> Result<RemoteData, String> {
    let frame = setup.end.up.recv().await.unwrap();
    match frame.body {
        Some(remote_frame::Body::Sealed(sealed)) => {
            Ok(channel.open(frame.counter, &sealed).unwrap())
        }
        Some(remote_frame::Body::Closed(closed)) => Err(closed.reason),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn refused_unless_the_host_allowed_it() {
    let setup = setup(false);
    assert_eq!(setup.handler.acceptance(), CommandAcceptance::Disabled);
    let server = ServerHandshake::new().unwrap();
    let output = setup.handler.run(&open(&server).encode_to_vec()).await;
    assert!(output.rejected, "{output:?}");
    assert!(output.error.unwrap().contains("remote.terminal"));
    assert!(setup.fake.seen.lock().unwrap().specs.is_empty());
    assert!(setup.announced.lock().unwrap().is_empty());
}

#[tokio::test]
async fn refuses_what_it_cannot_open() {
    let setup = setup(true);
    assert_eq!(setup.handler.acceptance(), CommandAcceptance::Accepted);
    let server = ServerHandshake::new().unwrap();
    type Change = fn(&mut RemoteSessionOpen);
    let cases: [(&str, Change); 5] = [
        ("kind", |o| o.kind = "desktop".into()),
        ("ID", |o| o.session_id = "../x".into()),
        ("size", |o| o.cols = 0),
        ("size", |o| o.rows = 100_000),
        ("key", |o| o.server_key = vec![1; 3]),
    ];
    for (what, change) in cases {
        let mut request = open(&server);
        change(&mut request);
        let output = setup.handler.run(&request.encode_to_vec()).await;
        assert!(output.rejected, "{what}: {output:?}");
    }
    assert!(setup.handler.run(b"\xff").await.rejected);
    assert!(setup.fake.seen.lock().unwrap().specs.is_empty());
}

#[tokio::test]
async fn a_session_carries_keys_resizes_and_output_sealed() {
    let mut setup = setup(true);
    let mut channel = opened(&mut setup).await;
    assert_eq!(setup.remote.open_sessions(), 1);
    assert!(setup.end.in_use());
    let spec = Spec {
        request: Vec::new(),
        ..setup.fake.seen.lock().unwrap().specs[0].clone()
    };
    assert_eq!(
        spec,
        Spec {
            session_id: SESSION.into(),
            requested_by: "alice".into(),
            cols: 120,
            rows: 40,
            request: Vec::new(),
            max_transfer_bytes: 0,
            tool: None,
            changes: false,
        }
    );
    // The signed command, framed for the root helper.
    let request = setup.fake.seen.lock().unwrap().specs[0].request.clone();
    let framed = crate::helper_trust::HelperRequest::read(&mut request.as_slice()).unwrap();
    assert!(framed.command.is_some());
    let said = setup.announced.lock().unwrap().clone();
    assert_eq!(said.len(), 1);
    assert!(
        said[0].contains("alice") && said[0].contains("recorded"),
        "{said:?}"
    );

    setup
        .end
        .deliver(sealed(&mut channel, sealing::input(b"uptime\r".to_vec())));
    let input = setup.fake.input.lock().unwrap().take().unwrap();
    let typed = tokio::task::spawn_blocking(move || input.recv().unwrap())
        .await
        .unwrap();
    assert_eq!(typed, b"uptime\r");

    setup.end.deliver(sealed(
        &mut channel,
        RemoteData {
            body: Some(remote_data::Body::Resize(RemoteResize {
                cols: 90,
                rows: 30,
            })),
        },
    ));
    let printed = setup.fake.output.lock().unwrap()[0].clone();
    printed.send(b" 10:00 up 3 days\n".to_vec()).await.unwrap();
    assert_eq!(
        next(&mut setup, &mut channel).await.unwrap(),
        sealing::output(b" 10:00 up 3 days\n".to_vec())
    );
    assert_eq!(setup.fake.seen.lock().unwrap().resized, [(90, 30)]);

    // Closed from the web interface.
    setup
        .end
        .deliver(sealed(&mut channel, sealing::close("closed by alice")));
    assert_eq!(
        next(&mut setup, &mut channel).await.unwrap_err(),
        "closed by alice"
    );
    assert_eq!(setup.remote.open_sessions(), 0);
    assert!(!setup.end.in_use());
    assert_eq!(setup.fake.seen.lock().unwrap().killed, 1);
    let said = setup.announced.lock().unwrap().clone();
    assert!(said[1].contains("closed"), "{said:?}");
}

#[tokio::test]
async fn a_forged_or_replayed_frame_ends_the_session() {
    let mut setup = setup(true);
    let mut channel = opened(&mut setup).await;
    let frame = sealed(&mut channel, sealing::input(b"id\r".to_vec()));
    setup.end.deliver(frame.clone());
    setup.end.deliver(frame);
    let reason = next(&mut setup, &mut channel).await.unwrap_err();
    assert!(reason.contains("out of order"), "{reason}");
    assert_eq!(setup.remote.open_sessions(), 0);
}

#[tokio::test]
async fn the_session_ends_with_the_stream_or_the_shell() {
    let mut setup = setup(true);
    let mut channel = opened(&mut setup).await;
    setup.end.disconnected();
    let reason = next(&mut setup, &mut channel).await.unwrap_err();
    assert!(reason.contains("connection"), "{reason}");

    let mut setup = self::setup(true);
    let mut channel = opened(&mut setup).await;
    // The shell exits: its output closes.
    setup.fake.output.lock().unwrap().pop();
    assert_eq!(
        next(&mut setup, &mut channel).await.unwrap(),
        sealing::close("the shell exited")
    );
    assert_eq!(
        next(&mut setup, &mut channel).await.unwrap_err(),
        "the shell exited"
    );
}

#[tokio::test(start_paused = true)]
async fn the_session_closes_when_idle() {
    let mut setup = setup(true);
    let mut channel = opened(&mut setup).await;
    // 600 seconds without input.
    let closing = next(&mut setup, &mut channel).await.unwrap();
    assert_eq!(
        closing,
        sealing::close("closed after 10 minutes without input")
    );
    assert!(next(&mut setup, &mut channel).await.is_err());
}

#[tokio::test]
async fn sessions_are_bounded_and_never_opened_twice() {
    let mut setup = setup(true);
    opened(&mut setup).await;
    let server = ServerHandshake::new().unwrap();
    let output = setup.handler.run(&open(&server).encode_to_vec()).await;
    assert!(output.rejected, "{output:?}");
    assert!(output.error.unwrap().contains("already open"));
    for i in 1..MAX_SESSIONS {
        let mut request = open(&server);
        request.session_id = format!("0b5c8a52-6c43-4a6e-8f1e-9d8a3f1c2b7{i}");
        let output = setup.handler.run(&request.encode_to_vec()).await;
        assert_eq!(output.error, None, "{output:?}");
    }
    let mut request = open(&server);
    request.session_id = "0b5c8a52-6c43-4a6e-8f1e-9d8a3f1c2b70".into();
    let output = setup.handler.run(&request.encode_to_vec()).await;
    assert!(!output.rejected && output.exit_code == 1, "{output:?}");
    assert_eq!(setup.remote.open_sessions(), MAX_SESSIONS);
}

#[cfg(unix)]
#[tokio::test]
async fn a_real_shell_runs_on_a_pseudo_terminal() {
    let spec = Spec {
        session_id: SESSION.into(),
        requested_by: "alice".into(),
        cols: 100,
        rows: 30,
        request: Vec::new(),
        max_transfer_bytes: 0,
        tool: None,
        changes: false,
    };
    let mut command = std::process::Command::new("/bin/sh");
    command.arg("-i");
    let mut terminal = pty_unix::spawn_command(command, &spec, None).unwrap();
    terminal
        .input
        .send(b"stty size; echo \"$MONITORFLOW_REMOTE_USER-$((40+2))\"; [ -z \"$MONITORFLOW_ENROLLMENT_TOKEN\" ] && echo clean\n".to_vec())
        .unwrap();
    let mut seen = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !(seen.contains("alice-42") && seen.contains("clean") && seen.contains("30 100")) {
        let chunk = tokio::time::timeout_at(deadline, terminal.output.recv())
            .await
            .expect("the shell answers")
            .expect("the shell runs");
        seen.push_str(&String::from_utf8_lossy(&chunk));
    }
    terminal.control.resize(80, 24).unwrap();
    terminal.input.send(b"stty size\n".to_vec()).unwrap();
    while !seen.contains("24 80") {
        let chunk = tokio::time::timeout_at(deadline, terminal.output.recv())
            .await
            .expect("the shell answers")
            .expect("the shell runs");
        seen.push_str(&String::from_utf8_lossy(&chunk));
    }
    terminal.control.kill();
    // Once the shell is gone, its output closes.
    while tokio::time::timeout_at(deadline, terminal.output.recv())
        .await
        .expect("the output closes")
        .is_some()
    {}
}

#[cfg(unix)]
#[tokio::test]
async fn a_helper_gets_the_request_on_a_pipe_and_the_terminal_on_stdout() {
    let spec = Spec {
        session_id: SESSION.into(),
        requested_by: "alice".into(),
        cols: 90,
        rows: 20,
        request: Vec::new(),
        max_transfer_bytes: 0,
        tool: None,
        changes: false,
    };
    // What `remote-shell` does: read the request to its end, then take the
    // terminal of stdout as stdin.
    let mut command = std::process::Command::new("/bin/sh");
    command.args([
        "-c",
        "req=$(od -An -tx1 | tr -d ' \\n'); exec 0<&1; echo \"got:$req\"; stty size; exec /bin/sh -i",
    ]);
    let mut terminal = pty_unix::spawn_command(command, &spec, Some(b"\x00\x01ok")).unwrap();
    let mut seen = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !(seen.contains("got:00016f6b") && seen.contains("20 90")) {
        let chunk = tokio::time::timeout_at(deadline, terminal.output.recv())
            .await
            .expect("the helper answers")
            .expect("the helper runs");
        seen.push_str(&String::from_utf8_lossy(&chunk));
    }
    terminal
        .input
        .send(b"echo typed-$((1+1))\n".to_vec())
        .unwrap();
    while !seen.contains("typed-2") {
        let chunk = tokio::time::timeout_at(deadline, terminal.output.recv())
            .await
            .expect("the shell answers")
            .expect("the shell runs");
        seen.push_str(&String::from_utf8_lossy(&chunk));
    }
    terminal.control.kill();
}

#[tokio::test]
async fn a_desktop_needs_its_own_consent_and_its_own_command() {
    let terminal_only = Allowed {
        terminal: true,
        desktop: false,
        files: false,
        ..Allowed::default()
    };
    let setup = with(terminal_only, Kind::Desktop);
    assert_eq!(setup.handler.acceptance(), CommandAcceptance::Disabled);
    let server = ServerHandshake::new().unwrap();
    let output = setup.handler.run(&desktop(&server).encode_to_vec()).await;
    assert!(output.rejected, "{output:?}");
    assert!(output.error.unwrap().contains("remote.desktop"));

    // A desktop's consent opens no terminal, and a terminal's command no
    // desktop: the kind is signed with the command.
    let desktop_only = Allowed {
        terminal: false,
        desktop: true,
        files: false,
        ..Allowed::default()
    };
    let setup = with(desktop_only, Kind::Terminal);
    assert_eq!(setup.handler.acceptance(), CommandAcceptance::Disabled);
    assert!(
        setup
            .handler
            .run(&open(&server).encode_to_vec())
            .await
            .rejected
    );
    let both = Allowed {
        terminal: true,
        desktop: true,
        files: false,
        ..Allowed::default()
    };
    let setup = with(both, Kind::Desktop);
    assert_eq!(setup.handler.acceptance(), CommandAcceptance::Accepted);
    let output = setup.handler.run(&open(&server).encode_to_vec()).await;
    assert!(output.rejected, "{output:?}");
    let setup = with(both, Kind::Terminal);
    let output = setup.handler.run(&desktop(&server).encode_to_vec()).await;
    assert!(output.rejected, "{output:?}");
    assert!(setup.fake.seen.lock().unwrap().specs.is_empty());
}

#[tokio::test]
async fn a_desktop_waits_for_the_server_once_its_window_is_full() {
    let mut setup = with(
        Allowed {
            terminal: false,
            desktop: true,
            files: false,
            ..Allowed::default()
        },
        Kind::Desktop,
    );
    let server = ServerHandshake::new().unwrap();
    let output = setup.handler.run(&desktop(&server).encode_to_vec()).await;
    assert_eq!(output.error, None, "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("remote desktop"));
    let frame = setup.end.up.recv().await.unwrap();
    let Some(remote_frame::Body::Opened(opened)) = frame.body else {
        panic!("{frame:?}")
    };
    let mut channel = server
        .finish(SESSION, "web-1", &opened, |_| Ok(()))
        .unwrap();
    let said = setup.announced.lock().unwrap().clone();
    assert!(said[0].contains("remote desktop") && !said[0].contains("recorded"));

    // The service sends more than the window: the agent stops at it.
    let service = setup.fake.output.lock().unwrap()[0].clone();
    let total = DESKTOP_WINDOW + 5;
    tokio::spawn(async move {
        for i in 0..total {
            service.send(vec![i as u8]).await.unwrap();
        }
    });
    for i in 0..DESKTOP_WINDOW {
        assert_eq!(
            next(&mut setup, &mut channel).await.unwrap(),
            sealing::output(vec![i as u8])
        );
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(setup.end.up.try_recv().is_err(), "sent beyond the window");
    // A `delivered` beyond what was sent counts for what was sent.
    setup
        .end
        .deliver(sealed(&mut channel, sealing::delivered(u64::MAX)));
    for i in DESKTOP_WINDOW..total {
        assert_eq!(
            next(&mut setup, &mut channel).await.unwrap(),
            sealing::output(vec![i as u8])
        );
    }

    // The service closes its side.
    setup.fake.output.lock().unwrap().clear();
    assert_eq!(
        next(&mut setup, &mut channel).await.unwrap(),
        sealing::close("the remote desktop service closed the connection")
    );
}

mod files_sessions {
    use monitorflow_common::proto::v1::{
        file_request, file_response, FileRequest, FileResponse, FileSignal, FileUploadStart,
    };
    use monitorflow_common::remote_files::{code, FILES, WINDOW};

    use super::*;

    const MAX: u64 = 1 << 20;

    /// Files sessions only, with the worker in a thread of the test.
    fn setup(files: bool) -> Setup {
        let (fake, spawner) = fake();
        let (remote, end) = link(
            Allowed {
                terminal: true,
                desktop: false,
                files,
                ..Allowed::default()
            },
            Box::new(proof("web-1")),
            Spawners {
                terminal: spawner.clone(),
                desktop: spawner.clone(),
                files: crate::remote::files::in_process(),
                tools: spawner,
            },
            Arc::new(|_| {}),
        );
        Setup {
            handler: RemoteSessionHandler::files(remote.clone()),
            remote,
            end,
            fake,
            announced: Arc::default(),
        }
    }

    fn files_open(server: &ServerHandshake) -> RemoteSessionOpen {
        RemoteSessionOpen {
            kind: FILES.into(),
            cols: 0,
            rows: 0,
            recorded: false,
            max_transfer_bytes: MAX,
            ..open(server)
        }
    }

    async fn files_opened(setup: &mut Setup) -> Channel {
        let server = ServerHandshake::new().unwrap();
        let output = setup
            .handler
            .run(&files_open(&server).encode_to_vec())
            .await;
        assert_eq!(output.error, None, "{output:?}");
        let frame = setup.end.up.recv().await.unwrap();
        let Some(remote_frame::Body::Opened(opened)) = frame.body else {
            panic!("{frame:?}")
        };
        server
            .finish(SESSION, "web-1", &opened, |_| Ok(()))
            .unwrap()
    }

    fn request(channel: &mut Channel, id: u32, op: file_request::Op) -> RemoteFrame {
        sealed(
            channel,
            RemoteData {
                body: Some(remote_data::Body::FileRequest(FileRequest {
                    id,
                    op: Some(op),
                })),
            },
        )
    }

    async fn answer(setup: &mut Setup, channel: &mut Channel) -> FileResponse {
        match next(setup, channel).await.unwrap().body {
            Some(remote_data::Body::FileResponse(answer)) => answer,
            other => panic!("{other:?}"),
        }
    }

    fn path(p: &std::path::Path) -> String {
        p.to_str().unwrap().to_owned()
    }

    #[tokio::test]
    async fn files_need_their_own_consent_and_their_own_command() {
        let setup = setup(false);
        assert_eq!(setup.handler.acceptance(), CommandAcceptance::Disabled);
        let server = ServerHandshake::new().unwrap();
        let output = setup
            .handler
            .run(&files_open(&server).encode_to_vec())
            .await;
        assert!(output.rejected, "{output:?}");
        assert!(output.error.unwrap().contains("remote.files"));

        let setup = self::setup(true);
        assert_eq!(setup.handler.acceptance(), CommandAcceptance::Accepted);
        // A terminal's command does not open files, nor a files session
        // without its largest transfer.
        assert!(
            setup
                .handler
                .run(&open(&server).encode_to_vec())
                .await
                .rejected
        );
        let mut no_limit = files_open(&server);
        no_limit.max_transfer_bytes = 0;
        assert!(setup.handler.run(&no_limit.encode_to_vec()).await.rejected);
    }

    #[tokio::test]
    async fn a_files_session_lists_downloads_and_uploads_sealed() {
        let dir = tempfile::tempdir().unwrap();
        let big: Vec<u8> = (0..(WINDOW as usize + 40) * MAX_CHUNK)
            .map(|i| (i % 251) as u8)
            .collect();
        std::fs::write(dir.path().join("big.bin"), &big).unwrap();
        let mut setup = setup(true);
        let mut channel = files_opened(&mut setup).await;

        let list = request(&mut channel, 1, file_request::Op::List(path(dir.path())));
        setup.end.deliver(list);
        let listing = answer(&mut setup, &mut channel).await;
        assert_eq!(listing.id, 1);
        let Some(file_response::Body::Listing(listing)) = listing.body else {
            panic!("{listing:?}")
        };
        assert_eq!(listing.entries[0].name, "big.bin");

        // The download stops once a window is in flight.
        let file = path(&dir.path().join("big.bin"));
        let download = request(&mut channel, 2, file_request::Op::Download(file));
        setup.end.deliver(download);
        let start = answer(&mut setup, &mut channel).await;
        assert!(
            matches!(start.body, Some(file_response::Body::DownloadStart(ref s)) if s.size == big.len() as u64),
            "{start:?}"
        );
        let mut received = Vec::new();
        for _ in 0..WINDOW {
            match answer(&mut setup, &mut channel).await.body {
                Some(file_response::Body::Chunk(bytes)) => received.extend(bytes),
                other => panic!("{other:?}"),
            }
        }
        let waiting = tokio::time::timeout(Duration::from_millis(200), setup.end.up.recv()).await;
        assert!(waiting.is_err(), "sent beyond the window: {waiting:?}");
        let delivered = request(&mut channel, 2, file_request::Op::Delivered(WINDOW));
        setup.end.deliver(delivered);
        loop {
            match answer(&mut setup, &mut channel).await.body {
                Some(file_response::Body::Chunk(bytes)) => received.extend(bytes),
                Some(file_response::Body::Done(done)) => {
                    assert_eq!(done.size, big.len() as u64);
                    break;
                }
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(received, big);

        // An upload starts once the worker says so, lands whole at the end.
        let target = path(&dir.path().join("sent.txt"));
        let start = request(
            &mut channel,
            3,
            file_request::Op::UploadStart(FileUploadStart {
                path: target.clone(),
                size: 11,
                overwrite: false,
            }),
        );
        setup.end.deliver(start);
        let ready = answer(&mut setup, &mut channel).await;
        assert_eq!(ready.body, Some(file_response::Body::Delivered(0)));
        for part in [&b"hello "[..], b"world"] {
            let chunk = request(
                &mut channel,
                3,
                file_request::Op::UploadChunk(part.to_vec()),
            );
            setup.end.deliver(chunk);
        }
        assert!(!std::path::Path::new(&target).exists());
        let finish = request(
            &mut channel,
            3,
            file_request::Op::UploadFinish(FileSignal {}),
        );
        setup.end.deliver(finish);
        let done = answer(&mut setup, &mut channel).await;
        assert!(matches!(done.body, Some(file_response::Body::Done(ref d)) if d.size == 11));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "hello world");

        // The same name again is refused without overwrite.
        let again = request(
            &mut channel,
            4,
            file_request::Op::UploadStart(FileUploadStart {
                path: target,
                size: 1,
                overwrite: false,
            }),
        );
        setup.end.deliver(again);
        match answer(&mut setup, &mut channel).await.body {
            Some(file_response::Body::Error(e)) => assert_eq!(e.code, code::EXISTS),
            other => panic!("{other:?}"),
        }
        // Nothing but the two files is left in the folder.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[tokio::test]
    async fn a_cancelled_upload_leaves_nothing_and_an_oversized_one_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut setup = setup(true);
        let mut channel = files_opened(&mut setup).await;
        let target = path(&dir.path().join("x.bin"));
        let start = |size| {
            file_request::Op::UploadStart(FileUploadStart {
                path: target.clone(),
                size,
                overwrite: false,
            })
        };
        let too_large = request(&mut channel, 1, start(MAX + 1));
        setup.end.deliver(too_large);
        match answer(&mut setup, &mut channel).await.body {
            Some(file_response::Body::Error(e)) => assert_eq!(e.code, code::TOO_LARGE),
            other => panic!("{other:?}"),
        }
        let ok = request(&mut channel, 2, start(10));
        setup.end.deliver(ok);
        answer(&mut setup, &mut channel).await;
        let chunk = request(&mut channel, 2, file_request::Op::UploadChunk(vec![1; 4]));
        setup.end.deliver(chunk);
        let cancel = request(&mut channel, 2, file_request::Op::Cancel(FileSignal {}));
        setup.end.deliver(cancel);
        match answer(&mut setup, &mut channel).await.body {
            Some(file_response::Body::Error(e)) => assert_eq!(e.code, code::CANCELLED),
            other => panic!("{other:?}"),
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

mod tool_sessions {
    use monitorflow_common::command::{PROCESS_CHANGE, SERVICE_CHANGE};
    use monitorflow_common::config::ToolAccess;
    use monitorflow_common::proto::v1::{
        tool_answer, tool_call, Command, ToolAnswer, ToolCall, ToolChanged,
    };
    use monitorflow_common::remote_tools::{code, parts, Assembler, Tool};

    use super::*;
    use crate::remote::tools::{self, Privileged};

    /// Records the commands it gets and says they were done.
    struct Done(Arc<StdMutex<Vec<Command>>>);

    #[async_trait::async_trait]
    impl Privileged for Done {
        async fn change(&self, command: &Command) -> ToolAnswer {
            self.0.lock().unwrap().push(command.clone());
            ToolAnswer {
                body: Some(tool_answer::Body::Changed(Box::new(ToolChanged {
                    message: "done".into(),
                    ..ToolChanged::default()
                }))),
            }
        }
    }

    /// Processes sessions as `processes` allows, the changes recorded in
    /// `seen`.
    fn setup(processes: ToolAccess, seen: Arc<StdMutex<Vec<Command>>>) -> Setup {
        let (fake, spawner) = fake();
        let (remote, end) = link(
            Allowed {
                terminal: true,
                processes,
                ..Allowed::default()
            },
            Box::new(proof("web-1")),
            Spawners {
                terminal: spawner.clone(),
                desktop: spawner.clone(),
                files: spawner,
                tools: tools::spawner(Arc::new(Done(seen))),
            },
            Arc::new(|_| {}),
        );
        Setup {
            handler: RemoteSessionHandler::tool(remote.clone(), Tool::Processes),
            remote,
            end,
            fake,
            announced: Arc::default(),
        }
    }

    fn tool_open(server: &ServerHandshake, kind: &str) -> RemoteSessionOpen {
        RemoteSessionOpen {
            kind: kind.into(),
            cols: 0,
            rows: 0,
            recorded: false,
            ..open(server)
        }
    }

    async fn tool_opened(setup: &mut Setup) -> Channel {
        let server = ServerHandshake::new().unwrap();
        let open = tool_open(&server, "processes");
        let output = setup.handler.run(&open.encode_to_vec()).await;
        assert_eq!(output.error, None, "{output:?}");
        let frame = setup.end.up.recv().await.unwrap();
        let Some(remote_frame::Body::Opened(opened)) = frame.body else {
            panic!("{frame:?}")
        };
        server
            .finish(SESSION, "web-1", &opened, |_| Ok(()))
            .unwrap()
    }

    /// Sends `call` as number `id`, in parts, and returns its answer
    /// put back together.
    async fn call(
        setup: &mut Setup,
        channel: &mut Channel,
        id: u32,
        call: &ToolCall,
    ) -> ToolAnswer {
        for part in parts(id, &call.encode_to_vec()) {
            let data = RemoteData {
                body: Some(remote_data::Body::ToolRequest(part)),
            };
            setup.end.deliver(sealed(channel, data));
        }
        let mut answer = Assembler::default();
        loop {
            let data = next(setup, channel).await.unwrap();
            let Some(remote_data::Body::ToolResponse(part)) = data.body else {
                panic!("{data:?}")
            };
            assert!(part.part.len() <= MAX_CHUNK);
            if let Some((got, whole)) = answer.push(part).unwrap() {
                assert_eq!(got, id);
                return ToolAnswer::decode(whole.as_slice()).unwrap();
            }
        }
    }

    fn change(kind: &str, payload: usize) -> ToolCall {
        ToolCall {
            op: Some(tool_call::Op::Change(Command {
                command_id: "c1".into(),
                kind: kind.into(),
                payload: vec![7; payload],
                ..Command::default()
            })),
        }
    }

    fn code_of(answer: &ToolAnswer) -> &str {
        match &answer.body {
            Some(tool_answer::Body::Error(error)) => &error.code,
            Some(tool_answer::Body::Changed(_)) => "changed",
            Some(tool_answer::Body::Processes(_)) => "processes",
            Some(tool_answer::Body::Services(_)) => "services",
            Some(tool_answer::Body::Key(_)) => "key",
            None => "none",
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_tool_session_carries_calls_and_answers_in_parts() {
        let seen = Arc::default();
        let mut setup = setup(ToolAccess::Change, Arc::clone(&seen));
        assert_eq!(setup.handler.acceptance(), CommandAcceptance::Accepted);
        let mut channel = tool_opened(&mut setup).await;
        let spec = setup.fake.seen.lock().unwrap().specs.clone();
        assert!(spec.is_empty(), "the fake terminal never starts: {spec:?}");
        // A change larger than a part crosses in several.
        let big = change(PROCESS_CHANGE, MAX_CHUNK * 2);
        let answer = call(&mut setup, &mut channel, 1, &big).await;
        assert_eq!(code_of(&answer), "changed");
        // Another tool's change never reaches the privileged side.
        let other = change(SERVICE_CHANGE, 10);
        let answer = call(&mut setup, &mut channel, 2, &other).await;
        assert_eq!(code_of(&answer), code::INVALID);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].payload.len(), MAX_CHUNK * 2);
        // Keystrokes mean nothing here.
        let data = sealing::input(b"ls\n".to_vec());
        setup.end.deliver(sealed(&mut channel, data));
        assert_eq!(setup.remote.open_sessions(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn each_tool_needs_its_own_consent() {
        let seen: Arc<StdMutex<Vec<Command>>> = Arc::default();
        // Off: refused, naming the key and the way to allow it.
        let setup_off = setup(ToolAccess::Off, Arc::clone(&seen));
        assert_eq!(setup_off.handler.acceptance(), CommandAcceptance::Disabled);
        let server = ServerHandshake::new().unwrap();
        let open = tool_open(&server, "processes").encode_to_vec();
        let output = setup_off.handler.run(&open).await;
        assert!(output.rejected, "{output:?}");
        assert!(output.error.unwrap().contains("remote.processes"));
        // The processes consent opens no services session, nor a
        // terminal through this command.
        let setup_read = setup(ToolAccess::Read, Arc::clone(&seen));
        for kind in ["services", "terminal"] {
            let open = tool_open(&server, kind).encode_to_vec();
            assert!(setup_read.handler.run(&open).await.rejected, "{kind}");
        }
        // Reading only: the session opens, its changes are refused.
        let mut setup_read = setup_read;
        let mut channel = tool_opened(&mut setup_read).await;
        let answer = call(&mut setup_read, &mut channel, 1, &change(PROCESS_CHANGE, 3)).await;
        assert_eq!(code_of(&answer), code::CHANGES_OFF);
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn each_tool_counts_its_sessions_apart() {
        let groups: std::collections::BTreeSet<usize> = [
            Kind::Terminal,
            Kind::Files,
            Kind::Tool(Tool::Processes),
            Kind::Tool(Tool::Services),
            Kind::Tool(Tool::Registry),
        ]
        .into_iter()
        .map(Kind::group)
        .collect();
        assert_eq!(groups.len(), 5);
        assert_eq!(Kind::Desktop.group(), Kind::Terminal.group());
    }
}
