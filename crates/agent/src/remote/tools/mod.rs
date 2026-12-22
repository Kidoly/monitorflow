//! Tool sessions (ADR-0241): the Processes, Services and Registry tabs.
//!
//! The session puts each call's parts back together and gives it whole to
//! the session's worker ([`spawner`]), which answers it in a thread of
//! its own, as the agent's account: reading needs nothing more. A change is a command the
//! central server signed; the agent checks that it is of the session's
//! tool and that the host allows the tool to change, then passes it as
//! it is to the privileged side ([`Privileged`]), which checks it again:
//! the `remote-change` root helper through sudo on Linux ([`Sudo`]), the
//! update service on Windows ([`UpdateServiceChange`]).
//!
//! The commands of those changes are also reported in `Hello`
//! ([`ChangeHandler`]), so the central server shows the tab's actions
//! where they can run, but they never run from the command queue.

#[cfg(unix)]
pub mod helper;
pub mod processes;
pub mod registry;
pub mod services;
#[cfg(test)]
mod tests;

use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use monitorflow_common::proto::v1::{
    tool_answer, tool_call, Command, CommandAcceptance, ToolAnswer, ToolCall,
};
use monitorflow_common::remote_tools::{code, error, Tool, MAX_CALLS};
use prost::Message;
use tokio::sync::mpsc;

use super::{Control, Spawner, Spec, Terminal};
use crate::commands::{Handler, Output};
use crate::packages::windows_update::client::UpdateService;
use crate::packages::windows_update::{Reply, Request, Step};

/// The longest a change may take on the privileged side: a service
/// waits 90 seconds for its job, the update service a minute for its
/// turn.
const CHANGE_WAIT: Duration = Duration::from_secs(3 * 60);

/// Where changes are done, as root or LocalSystem, from the command the
/// central server signed.
#[async_trait::async_trait]
pub trait Privileged: Send + Sync {
    async fn change(&self, command: &Command) -> ToolAnswer;
}

/// Why a tool's changes are refused on a host that allows it to read.
pub fn changes_off(tool: Tool) -> String {
    let name = tool.name();
    #[cfg(unix)]
    return format!(
        "this server allows the {name} tab to read, not to change (remote.{name}); run the \
         installer with MF_REMOTE_{upper}=change, or `monitorflow-agent remote-access {name} \
         change` as root, to allow changes",
        upper = name.to_uppercase()
    );
    #[cfg(windows)]
    return format!(
        "this server allows the {name} tab to read, not to change (remote.{name}); run \
         `monitorflow-agent.exe remote-access {name} change` as an administrator and restart \
         the MonitorFlowAgent service, or install with REMOTE_{upper}=change, to allow changes",
        upper = name.to_uppercase()
    );
}

/// What the calls of one session share.
pub struct Session {
    pub tool: Tool,
    /// Whether the host allows the tool to change.
    pub changes: bool,
    pub privileged: Arc<dyn Privileged>,
    pub runtime: tokio::runtime::Handle,
    /// What the session's previous list of processes saw.
    pub processes: processes::Lister,
}

impl Session {
    pub fn new(
        tool: Tool,
        changes: bool,
        privileged: Arc<dyn Privileged>,
        runtime: tokio::runtime::Handle,
    ) -> Self {
        Self {
            tool,
            changes,
            privileged,
            runtime,
            processes: processes::Lister::default(),
        }
    }
}

/// Why a session refuses a call of another tool.
fn not_this_tool(tool: Tool) -> ToolAnswer {
    error(
        code::INVALID,
        format!("a {} session does not answer this request", tool.name()),
    )
}

/// Answers one call of `session`. Runs in the call's thread.
pub fn answer(session: &Session, call: ToolCall) -> ToolAnswer {
    let tool = session.tool;
    match call.op {
        Some(tool_call::Op::Change(command)) => {
            // The kind is signed: a session of one tool never changes
            // what another tool shows.
            if Tool::of_change(&command.kind) != Some(tool) {
                return error(
                    code::INVALID,
                    format!(
                        "a {} session does not run `{}` commands",
                        tool.name(),
                        command.kind.escape_debug()
                    ),
                );
            }
            if !session.changes {
                return error(code::CHANGES_OFF, changes_off(tool));
            }
            session
                .runtime
                .block_on(session.privileged.change(&command))
        }
        Some(tool_call::Op::ListProcesses(_)) => {
            if tool != Tool::Processes {
                return not_this_tool(tool);
            }
            match session.processes.list(processes::snapshot) {
                Ok(list) => ToolAnswer {
                    body: Some(tool_answer::Body::Processes(list)),
                },
                Err(e) => error(code::FAILED, format!("cannot list the processes: {e}")),
            }
        }
        Some(tool_call::Op::ListServices(_)) => {
            if tool != Tool::Services {
                return not_this_tool(tool);
            }
            services::list(&session.runtime)
        }
        Some(tool_call::Op::ListKey(request)) => {
            if tool != Tool::Registry {
                return not_this_tool(tool);
            }
            registry::list(&request)
        }
        None => error(
            code::UNSUPPORTED,
            "this agent does not know this request; it updates by itself",
        ),
    }
}

/// Applies a change of `tool` described by `payload`, the signed
/// command's, once the privileged side checked the command and the
/// host's consent: the `remote-change` helper as root on Linux, the
/// update service as LocalSystem on Windows.
pub fn apply(tool: Tool, payload: &[u8]) -> ToolAnswer {
    match tool {
        #[cfg(target_os = "linux")]
        Tool::Processes => match monitorflow_common::proto::v1::ProcessEnd::decode(payload) {
            Ok(request) => processes::end_linux::end_at(std::path::Path::new("/proc"), &request),
            Err(_) => error(code::INVALID, "the request does not decode"),
        },
        #[cfg(windows)]
        Tool::Processes => match monitorflow_common::proto::v1::ProcessEnd::decode(payload) {
            Ok(request) => processes::end_windows::end(&request),
            Err(_) => error(code::INVALID, "the request does not decode"),
        },
        #[cfg(target_os = "linux")]
        Tool::Services => match monitorflow_common::proto::v1::ServiceChange::decode(payload) {
            Ok(request) => services::change_linux::change(&request),
            Err(_) => error(code::INVALID, "the request does not decode"),
        },
        #[cfg(windows)]
        Tool::Services => match monitorflow_common::proto::v1::ServiceChange::decode(payload) {
            Ok(request) => services::change_windows::change(&request),
            Err(_) => error(code::INVALID, "the request does not decode"),
        },
        #[cfg(windows)]
        Tool::Registry => match monitorflow_common::proto::v1::RegistryChange::decode(payload) {
            Ok(request) => registry::change_windows::change(&request),
            Err(_) => error(code::INVALID, "the request does not decode"),
        },
        // Linux has no registry; other systems change nothing.
        #[cfg(not(windows))]
        _ => {
            let _ = payload;
            error(
                code::UNSUPPORTED,
                format!("this agent cannot change {} on this system", tool.name()),
            )
        }
    }
}

/// A call or an answer between the session and its worker: the call's
/// number, then the message.
pub fn framed(id: u32, message: &[u8]) -> Vec<u8> {
    let mut framed = Vec::with_capacity(4 + message.len());
    framed.extend_from_slice(&id.to_be_bytes());
    framed.extend_from_slice(message);
    framed
}

/// The number and message of [`framed`] bytes.
pub fn unframed(bytes: &[u8]) -> Option<(u32, &[u8])> {
    let (id, message) = bytes.split_first_chunk::<4>()?;
    Some((u32::from_be_bytes(*id), message))
}

/// Starts the worker of a tool session: a thread that answers each call
/// in a thread of its own, at most [`MAX_CALLS`] at once.
pub fn spawner(privileged: Arc<dyn Privileged>) -> Spawner {
    Arc::new(move |spec: &Spec| {
        let tool = spec
            .tool
            .ok_or_else(|| io::Error::other("not a tool session"))?;
        let runtime = tokio::runtime::Handle::try_current().map_err(io::Error::other)?;
        let (input, calls) = std::sync::mpsc::sync_channel::<Vec<u8>>(crate::remote::INPUT_QUEUE);
        let (answers, output) = mpsc::channel(MAX_CALLS * 2);
        let worker = Worker {
            session: Arc::new(Session::new(
                tool,
                spec.changes,
                privileged.clone(),
                runtime,
            )),
            answers,
            running: Arc::default(),
        };
        std::thread::Builder::new()
            .name(format!("{}-session", tool.name()))
            .spawn(move || worker.serve(calls))?;
        Ok(Terminal {
            output,
            input,
            control: Box::new(Calls),
        })
    })
}

/// Nothing to resize or kill: the worker stops once the session drops
/// its side, and calls under way end on their own.
struct Calls;

impl Control for Calls {
    fn resize(&self, _cols: u16, _rows: u16) -> io::Result<()> {
        Ok(())
    }

    fn kill(&mut self) {}
}

#[derive(Clone)]
struct Worker {
    session: Arc<Session>,
    answers: mpsc::Sender<Vec<u8>>,
    running: Arc<AtomicUsize>,
}

impl Worker {
    fn serve(self, calls: std::sync::mpsc::Receiver<Vec<u8>>) {
        for framed in calls {
            let Some((id, call)) = unframed(&framed) else {
                continue;
            };
            if self.running.fetch_add(1, Ordering::SeqCst) >= MAX_CALLS {
                self.running.fetch_sub(1, Ordering::SeqCst);
                self.reply(id, &error(code::BUSY, "too many requests at once"));
                continue;
            }
            let call = ToolCall::decode(call);
            let worker = self.clone();
            let started = std::thread::Builder::new()
                .name(format!("{}-call", self.session.tool.name()))
                .spawn(move || {
                    let answer = match call {
                        Ok(call) => answer(&worker.session, call),
                        Err(_) => error(code::INVALID, "the request does not decode"),
                    };
                    worker.reply(id, &answer);
                    worker.running.fetch_sub(1, Ordering::SeqCst);
                });
            if let Err(e) = started {
                self.running.fetch_sub(1, Ordering::SeqCst);
                self.reply(
                    id,
                    &error(code::FAILED, format!("cannot start a thread: {e}")),
                );
            }
        }
    }

    fn reply(&self, id: u32, answer: &ToolAnswer) {
        // The session ended when nobody reads.
        let _ = self
            .answers
            .blocking_send(framed(id, &answer.encode_to_vec()));
    }
}

#[cfg(unix)]
/// The root helper on Linux: `sudo -n /usr/bin/monitorflow-agent
/// remote-change`, the signed command on its stdin, the encoded answer on
/// its stdout.
pub struct Sudo {
    pub tools: crate::packages::exec::Tools,
}

#[cfg(unix)]
/// The helper's arguments, as the sudo line names them.
pub const HELPER_ARGS: [&str; 1] = ["remote-change"];

#[cfg(unix)]
/// Why changes fail where the sudo rules lack the helper.
pub const OLD_SUDO_RULES: &str = "the sudo rules on this server predate the Processes and \
     Services tabs; run the agent's install command again as root to add them";

#[cfg(unix)]
#[async_trait::async_trait]
impl Privileged for Sudo {
    async fn change(&self, command: &Command) -> ToolAnswer {
        let run = self
            .tools
            .run_helper(&HELPER_ARGS, command, Some(OLD_SUDO_RULES));
        let Ok(output) = tokio::time::timeout(CHANGE_WAIT, run).await else {
            return error(code::FAILED, "the change did not end in time");
        };
        match ToolAnswer::decode(output.stdout.as_slice()) {
            Ok(answer) if answer.body.is_some() => answer,
            _ => match output.error {
                Some(why) if why == OLD_SUDO_RULES => error(code::UNSUPPORTED, why),
                Some(why) => error(code::FAILED, why),
                None => error(code::FAILED, "the root helper answered nothing"),
            },
        }
    }
}

/// The update service on Windows, which runs as LocalSystem: one step of
/// its pipe for each kind of change.
pub struct UpdateServiceChange {
    pub service: Arc<dyn UpdateService>,
}

/// The update service step of `tool`'s changes.
pub fn step(tool: Tool) -> Step {
    match tool {
        Tool::Processes => Step::ProcessChange,
        Tool::Services => Step::ServiceChange,
        Tool::Registry => Step::RegistryChange,
    }
}

#[async_trait::async_trait]
impl Privileged for UpdateServiceChange {
    async fn change(&self, command: &Command) -> ToolAnswer {
        let Some(tool) = Tool::of_change(&command.kind) else {
            return error(code::INVALID, "not a change of a tool");
        };
        let request = Request::signed(command, step(tool), None);
        let reply = tokio::time::timeout(CHANGE_WAIT, self.service.call(&request)).await;
        match reply {
            Err(_) => error(code::FAILED, "the update service did not answer in time"),
            Ok(Err(e)) => error(code::FAILED, e.to_string()),
            Ok(Ok(Reply::Tool(answer))) => decode_reply(&answer),
            // A service older than the agent: it updates with it.
            Ok(Ok(Reply::Error(why))) if why.contains("unknown variant") => error(
                code::UNSUPPORTED,
                "the update service is too old for this tab; it updates with the agent",
            ),
            Ok(Ok(Reply::Error(why))) => error(code::FAILED, why),
            Ok(Ok(other)) => error(
                code::FAILED,
                format!("unexpected reply from the update service: {other:?}"),
            ),
        }
    }
}

/// A [`Reply::Tool`]'s answer, in base64.
fn decode_reply(answer: &str) -> ToolAnswer {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(answer)
        .ok()
        .and_then(|bytes| ToolAnswer::decode(bytes.as_slice()).ok())
        .filter(|answer| answer.body.is_some())
        .unwrap_or_else(|| error(code::FAILED, "the update service's answer does not decode"))
}

/// A [`Reply::Tool`] holding `answer`.
pub fn reply(answer: &ToolAnswer) -> Reply {
    use base64::Engine;
    Reply::Tool(base64::engine::general_purpose::STANDARD.encode(answer.encode_to_vec()))
}

/// `process_change`, `service_change` or `registry_change`: accepted
/// where the host allows the tool to change and the privileged side is
/// there (the sudo line on Linux). The command itself runs inside a
/// session of its tool only, never from the command queue.
pub struct ChangeHandler {
    tool: Tool,
    changes: bool,
    privileged: bool,
}

impl ChangeHandler {
    pub fn new(tool: Tool, changes: bool, privileged: bool) -> Self {
        Self {
            tool,
            changes,
            privileged,
        }
    }
}

#[async_trait::async_trait]
impl Handler for ChangeHandler {
    fn acceptance(&self) -> CommandAcceptance {
        if !self.changes {
            CommandAcceptance::Disabled
        } else if !self.privileged {
            CommandAcceptance::Unsupported
        } else {
            CommandAcceptance::Accepted
        }
    }

    async fn run(&self, _payload: &[u8]) -> Output {
        Output::rejected(format!(
            "`{}` commands run inside a {} session only",
            self.tool.change_kind(),
            self.tool.name()
        ))
    }
}
