use std::sync::Mutex;

use monitorflow_common::command::{PROCESS_CHANGE, REMOTE_PROCESSES, SERVICE_CHANGE};
use monitorflow_common::proto::v1::{
    tool_answer, ListKey, ListProcesses, ListServices, ToolChanged,
};

use super::*;

/// Records the commands it gets and says they were done.
#[derive(Default)]
struct Done(Arc<Mutex<Vec<Command>>>);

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

fn change(kind: &str) -> ToolCall {
    ToolCall {
        op: Some(tool_call::Op::Change(Command {
            command_id: "c1".into(),
            kind: kind.into(),
            payload: vec![1, 2, 3],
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
async fn a_change_reaches_the_privileged_side_only_of_its_tool_and_when_allowed() {
    let seen = Arc::default();
    let done: Arc<dyn Privileged> = Arc::new(Done(Arc::clone(&seen)));
    let runtime = tokio::runtime::Handle::current();
    let answers = tokio::task::spawn_blocking(move || {
        let ask = |tool, changes, call| {
            answer(
                &Session::new(tool, changes, done.clone(), runtime.clone()),
                call,
            )
        };
        [
            ask(Tool::Processes, true, change(PROCESS_CHANGE)),
            // Another tool's kind, or a kind of no change.
            ask(Tool::Processes, true, change(SERVICE_CHANGE)),
            ask(Tool::Processes, true, change(REMOTE_PROCESSES)),
            // A host that allows reading only.
            ask(Tool::Processes, false, change(PROCESS_CHANGE)),
            // A call this agent does not know.
            ask(Tool::Services, true, ToolCall::default()),
        ]
    })
    .await
    .unwrap();
    let codes: Vec<&str> = answers.iter().map(code_of).collect();
    assert_eq!(
        codes,
        [
            "changed",
            code::INVALID,
            code::INVALID,
            code::CHANGES_OFF,
            code::UNSUPPORTED
        ]
    );
    let Some(tool_answer::Body::Error(off)) = &answers[3].body else {
        panic!()
    };
    assert!(off.message.contains("remote.processes"), "{off:?}");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].payload, [1, 2, 3]);
}

#[test]
fn calls_and_answers_carry_their_number() {
    let framed = framed(0x0102_0304, b"call");
    assert_eq!(&framed[..4], [1, 2, 3, 4]);
    assert_eq!(unframed(&framed), Some((0x0102_0304, &b"call"[..])));
    assert_eq!(unframed(&framed[..3]), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_worker_answers_each_call_with_its_number() {
    let seen = Arc::default();
    let spawn = spawner(Arc::new(Done(Arc::clone(&seen))));
    let spec = Spec {
        session_id: String::new(),
        requested_by: "alice".into(),
        cols: 0,
        rows: 0,
        request: Vec::new(),
        max_transfer_bytes: 0,
        tool: Some(Tool::Processes),
        changes: true,
    };
    let mut terminal = tokio::task::spawn_blocking(move || spawn(&spec))
        .await
        .unwrap()
        .unwrap();
    let call = change(PROCESS_CHANGE).encode_to_vec();
    terminal.input.send(framed(7, &call)).unwrap();
    terminal.input.send(framed(8, b"\xff\xff")).unwrap();
    let mut answers = Vec::new();
    for _ in 0..2 {
        let bytes = terminal.output.recv().await.unwrap();
        let (id, answer) = unframed(&bytes).unwrap();
        answers.push((id, code_of(&ToolAnswer::decode(answer).unwrap()).to_owned()));
    }
    answers.sort();
    assert_eq!(
        answers,
        [(7, "changed".to_owned()), (8, code::INVALID.to_owned())]
    );
    // The worker stops once the session drops its side.
    drop(terminal.input);
    assert_eq!(terminal.output.recv().await, None);
    assert_eq!(seen.lock().unwrap().len(), 1);

    // Only tool sessions have a worker.
    let spawn = spawner(Arc::new(Done::default()));
    let not_a_tool = Spec {
        tool: None,
        ..spec_of(Tool::Services)
    };
    assert!(
        tokio::task::spawn_blocking(move || spawn(&not_a_tool).is_err())
            .await
            .unwrap()
    );
}

fn spec_of(tool: Tool) -> Spec {
    Spec {
        session_id: String::new(),
        requested_by: String::new(),
        cols: 0,
        rows: 0,
        request: Vec::new(),
        max_transfer_bytes: 0,
        tool: Some(tool),
        changes: false,
    }
}

#[tokio::test]
async fn changes_are_reported_and_never_run_from_the_queue() {
    let cases = [
        (false, false, CommandAcceptance::Disabled),
        (false, true, CommandAcceptance::Disabled),
        (true, false, CommandAcceptance::Unsupported),
        (true, true, CommandAcceptance::Accepted),
    ];
    for (changes, privileged, acceptance) in cases {
        let handler = ChangeHandler::new(Tool::Services, changes, privileged);
        assert_eq!(handler.acceptance(), acceptance, "{changes} {privileged}");
        let output = handler.run(b"").await;
        assert!(output.rejected, "{output:?}");
        assert!(output.error.unwrap().contains("services session"));
    }
}

/// The update service, faked: keeps each request, answers `reply`.
struct FakeService {
    requests: Mutex<Vec<Request>>,
    reply: Reply,
}

#[async_trait::async_trait]
impl UpdateService for FakeService {
    async fn call(&self, request: &Request) -> Result<Reply, crate::packages::PackageError> {
        self.requests.lock().unwrap().push(request.clone());
        Ok(self.reply.clone())
    }
}

#[tokio::test]
async fn the_update_service_gets_each_tools_own_step() {
    let done = ToolAnswer {
        body: Some(tool_answer::Body::Changed(Box::new(ToolChanged {
            message: "done".into(),
            ..ToolChanged::default()
        }))),
    };
    let cases = [
        (reply(&done), "changed"),
        (
            Reply::Error("invalid request: unknown variant `process_change`".into()),
            code::UNSUPPORTED,
        ),
        (
            Reply::Error("the signed command expired".into()),
            code::FAILED,
        ),
        (Reply::Tool("not base64".into()), code::FAILED),
    ];
    for (answer, expected) in cases {
        let service = Arc::new(FakeService {
            requests: Mutex::default(),
            reply: answer,
        });
        let privileged = UpdateServiceChange {
            service: service.clone(),
        };
        let command = Command {
            kind: SERVICE_CHANGE.into(),
            ..Command::default()
        };
        let answer = privileged.change(&command).await;
        assert_eq!(code_of(&answer), expected);
        assert_eq!(
            *service.requests.lock().unwrap(),
            [Request::signed(&command, Step::ServiceChange, None)]
        );
    }
    for tool in Tool::ALL {
        assert!(step(tool).tool_change());
    }
}

#[cfg(unix)]
mod sudo {
    use std::path::{Path, PathBuf};

    use monitorflow_common::command::REGISTRY_CHANGE;
    use monitorflow_sensors::testing::write_executable;
    use tempfile::TempDir;

    use super::*;
    use crate::helper_trust::tests::{Ca, Host, NOW};
    use crate::helper_trust::HelperRequest;

    /// A fake `sudo` that refuses `-l` unless `rule`, and a fake helper
    /// that keeps its stdin and prints `answer.bin`.
    struct Fakes {
        dir: TempDir,
    }

    impl Fakes {
        fn new(rule: bool) -> Self {
            let dir = TempDir::new().unwrap();
            let path = |name: &str| dir.path().join(name).display().to_string();
            write_executable(
                &dir.path().join("sudo"),
                &format!(
                    "#!/bin/sh\n[ \"$1\" = -n ] || exit 1\nshift\n\
                     [ {rule} = true ] || {{ echo 'sudo: a password is required' >&2; exit 1; }}\n\
                     [ \"$1\" = -l ] && exit 0\nexec \"$@\"\n"
                ),
                0o755,
            );
            write_executable(
                &dir.path().join("monitorflow-agent"),
                &format!(
                    "#!/bin/sh\n[ \"$1\" = remote-change ] || exit 9\ncat > '{}'\n\
                     cat '{}' 2>/dev/null || {{ echo 'it broke' >&2; exit 1; }}\n",
                    path("stdin"),
                    path("answer.bin"),
                ),
                0o755,
            );
            Self { dir }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        fn sudo(&self) -> Sudo {
            Sudo {
                tools: crate::packages::exec::Tools {
                    sudo: self.path("sudo"),
                    agent: self.path("monitorflow-agent"),
                    ..Default::default()
                },
            }
        }

        fn config(&self, processes: &str, services: &str) -> PathBuf {
            let path = self.path("agent.toml");
            std::fs::write(
                &path,
                format!(
                    "upstream_url = \"https://mf.example:7443\"\n\n[remote]\n\
                     processes = \"{processes}\"\nservices = \"{services}\"\n"
                ),
            )
            .unwrap();
            path
        }
    }

    #[tokio::test]
    async fn sudo_runs_the_one_helper_line_with_the_signed_command() {
        let fakes = Fakes::new(true);
        assert!(fakes.sudo().tools.sudo_allows(&HELPER_ARGS).await);
        let command = Command {
            command_id: "c-1".into(),
            kind: PROCESS_CHANGE.into(),
            payload: vec![4, 2],
            ..Command::default()
        };
        // The helper's answer comes back as it printed it.
        let done = ToolAnswer {
            body: Some(tool_answer::Body::Changed(Box::new(ToolChanged {
                message: "ended 3 processes".into(),
                ..ToolChanged::default()
            }))),
        };
        std::fs::write(fakes.path("answer.bin"), done.encode_to_vec()).unwrap();
        assert_eq!(fakes.sudo().change(&command).await, done);
        let stdin = std::fs::read(fakes.path("stdin")).unwrap();
        let sent = HelperRequest::read(&mut stdin.as_slice()).unwrap();
        assert_eq!(sent.command, Some(command.clone()));
        // A helper that answers nothing fails with its last word.
        std::fs::remove_file(fakes.path("answer.bin")).unwrap();
        let broke = fakes.sudo().change(&command).await;
        let Some(tool_answer::Body::Error(error)) = &broke.body else {
            panic!("{broke:?}")
        };
        assert_eq!(error.code, code::FAILED);
        assert!(error.message.contains("it broke"), "{error:?}");
        // Without the sudo line: unsupported, and how to fix it.
        let old = Fakes::new(false);
        assert!(!old.sudo().tools.sudo_allows(&HELPER_ARGS).await);
        let refused = old.sudo().change(&command).await;
        assert_eq!(refused, error_answer(code::UNSUPPORTED, OLD_SUDO_RULES));
    }

    fn error_answer(code: &str, message: &str) -> ToolAnswer {
        error(code, message)
    }

    fn signed(ca: &Ca, id: &str, kind: &str) -> Command {
        ca.sign(Command {
            command_id: id.into(),
            kind: kind.into(),
            payload: vec![1],
            issued_at_unix_ms: NOW - 1_000,
            expires_at_unix_ms: NOW + 60_000,
            agent_id: "web-01".into(),
            signature: Vec::new(),
        })
    }

    #[test]
    fn the_helper_needs_the_tools_consent_then_a_signed_change_of_its_kind() {
        let fakes = Fakes::new(true);
        let ca = Ca::new();
        let host = Host::pinned(&ca);
        let authorized = |config: &Path, command: &Command| {
            let input = HelperRequest::of(command).framed();
            helper::authorized(config, &mut input.as_slice(), |_| host.place.clone(), NOW)
        };
        let codes = |result: Result<(Tool, Command), ToolAnswer>| match result {
            Ok((tool, _)) => tool.name().to_owned(),
            Err(answer) => code_of(&answer).to_owned(),
        };
        let end = signed(&ca, "c-1", PROCESS_CHANGE);
        let stop = signed(&ca, "c-2", SERVICE_CHANGE);
        let config = fakes.config("change", "read");
        assert_eq!(codes(authorized(&config, &end)), "processes");
        // Once only.
        assert_eq!(codes(authorized(&config, &end)), code::INVALID);
        // Reading only refuses, and leaves the command unused.
        assert_eq!(codes(authorized(&config, &stop)), code::CHANGES_OFF);
        let config = fakes.config("read", "change");
        assert_eq!(codes(authorized(&config, &stop)), "services");
        // The registry is Windows' only; other kinds, other authorities
        // and unsigned commands are refused.
        let registry = signed(&ca, "c-3", REGISTRY_CHANGE);
        let session = signed(&ca, "c-4", REMOTE_PROCESSES);
        let other = signed(&Ca::new(), "c-5", SERVICE_CHANGE);
        let mut unsigned = signed(&ca, "c-6", SERVICE_CHANGE);
        unsigned.signature.clear();
        for command in [&registry, &session, &other, &unsigned] {
            assert_eq!(
                codes(authorized(&config, command)),
                code::INVALID,
                "{}",
                command.command_id
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_processes_session_lists_processes() {
    let runtime = tokio::runtime::Handle::current();
    let (processes, services) = tokio::task::spawn_blocking(move || {
        let list = ToolCall {
            op: Some(tool_call::Op::ListProcesses(ListProcesses {})),
        };
        let ask = |tool| {
            let session = Session::new(tool, false, Arc::new(Done::default()), runtime.clone());
            answer(&session, list.clone())
        };
        (ask(Tool::Processes), ask(Tool::Services))
    })
    .await
    .unwrap();
    assert_eq!(code_of(&services), code::INVALID);
    #[cfg(any(target_os = "linux", windows))]
    {
        let Some(tool_answer::Body::Processes(list)) = &processes.body else {
            panic!("{processes:?}")
        };
        let me = list.processes.iter().find(|p| p.pid == std::process::id());
        assert!(me.is_some_and(|me| !me.command_line.is_empty()), "{me:?}");
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    assert_eq!(code_of(&processes), code::FAILED);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_services_session_lists_services() {
    let runtime = tokio::runtime::Handle::current();
    let (services, registry) = tokio::task::spawn_blocking(move || {
        let list = ToolCall {
            op: Some(tool_call::Op::ListServices(ListServices {})),
        };
        let ask = |tool| {
            let session = Session::new(tool, false, Arc::new(Done::default()), runtime.clone());
            answer(&session, list.clone())
        };
        (ask(Tool::Services), ask(Tool::Registry))
    })
    .await
    .unwrap();
    assert_eq!(code_of(&registry), code::INVALID);
    if cfg!(windows) || std::path::Path::new("/run/systemd/system").exists() {
        let Some(tool_answer::Body::Services(list)) = &services.body else {
            panic!("{services:?}")
        };
        assert!(!list.services.is_empty());
        assert!(!list.account.is_empty());
    } else {
        // Linux without systemd.
        assert_eq!(code_of(&services), code::UNSUPPORTED);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_registry_session_reads_keys_and_only_on_windows() {
    let runtime = tokio::runtime::Handle::current();
    let (registry, services) = tokio::task::spawn_blocking(move || {
        let read = ToolCall {
            op: Some(tool_call::Op::ListKey(ListKey {
                key: r"HKLM\SOFTWARE".into(),
            })),
        };
        let ask = |tool| {
            let session = Session::new(tool, false, Arc::new(Done::default()), runtime.clone());
            answer(&session, read.clone())
        };
        (ask(Tool::Registry), ask(Tool::Services))
    })
    .await
    .unwrap();
    assert_eq!(code_of(&services), code::INVALID);
    if cfg!(windows) {
        let Some(tool_answer::Body::Key(key)) = &registry.body else {
            panic!("{registry:?}")
        };
        assert_eq!(key.path, r"HKLM\SOFTWARE");
        assert!(key
            .subkeys
            .iter()
            .any(|k| k.eq_ignore_ascii_case("Microsoft")));
    } else {
        assert_eq!(code_of(&registry), code::UNSUPPORTED);
    }
}
