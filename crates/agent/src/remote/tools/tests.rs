use std::sync::Mutex;

use monitorflow_common::command::{PROCESS_CHANGE, REMOTE_PROCESSES, SERVICE_CHANGE};
use monitorflow_common::proto::v1::{tool_answer, ToolChanged};

use super::*;

/// Records the commands it gets and says they were done.
#[derive(Default)]
struct Done(Arc<Mutex<Vec<Command>>>);

#[async_trait::async_trait]
impl Privileged for Done {
    async fn change(&self, command: &Command) -> ToolAnswer {
        self.0.lock().unwrap().push(command.clone());
        ToolAnswer {
            body: Some(tool_answer::Body::Changed(ToolChanged {
                message: "done".into(),
            })),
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
        None => "none",
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_reaches_the_privileged_side_only_of_its_tool_and_when_allowed() {
    let seen = Arc::default();
    let done = Done(Arc::clone(&seen));
    let runtime = tokio::runtime::Handle::current();
    let answers = tokio::task::spawn_blocking(move || {
        let ask = |tool, changes, call| answer(tool, changes, &done, &runtime, call);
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
