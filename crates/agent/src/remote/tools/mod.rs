//! Tool sessions (ADR-0241): the Processes, Services and Registry tabs.
//!
//! The session puts each call's parts back together and gives it whole to
//! the session's worker ([`spawner`]), which answers it in a thread of
//! its own, as the agent's account: reading needs nothing more. A change is a command the
//! central server signed; the agent checks that it is of the session's
//! tool and that the host allows the tool to change, then passes it as
//! it is to the privileged side ([`Privileged`]), which checks it again:
//! the `remote-change` root helper through sudo on Linux, the update
//! service on Windows.
//!
//! The commands of those changes are also reported in `Hello`
//! ([`ChangeHandler`]), so the central server shows the tab's actions
//! where they can run, but they never run from the command queue.

#[cfg(test)]
mod tests;

use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use monitorflow_common::proto::v1::{tool_call, Command, CommandAcceptance, ToolAnswer, ToolCall};
use monitorflow_common::remote_tools::{code, error, Tool, MAX_CALLS};
use prost::Message;
use tokio::sync::mpsc;

use super::{Control, Spawner, Spec, Terminal};
use crate::commands::{Handler, Output};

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

/// Answers one call of a session of `tool`; `changes` is whether the
/// host allows the tool to change. Runs in the call's thread.
pub fn answer(
    tool: Tool,
    changes: bool,
    privileged: &dyn Privileged,
    runtime: &tokio::runtime::Handle,
    call: ToolCall,
) -> ToolAnswer {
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
            if !changes {
                return error(code::CHANGES_OFF, changes_off(tool));
            }
            runtime.block_on(privileged.change(&command))
        }
        None => error(
            code::UNSUPPORTED,
            "this agent does not know this request; it updates by itself",
        ),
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
        let (input, calls) = std::sync::mpsc::channel::<Vec<u8>>();
        let (answers, output) = mpsc::channel(MAX_CALLS * 2);
        let worker = Worker {
            tool,
            changes: spec.changes,
            privileged: privileged.clone(),
            runtime,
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
    tool: Tool,
    changes: bool,
    privileged: Arc<dyn Privileged>,
    runtime: tokio::runtime::Handle,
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
                .name(format!("{}-call", self.tool.name()))
                .spawn(move || {
                    let answer = match call {
                        Ok(call) => answer(
                            worker.tool,
                            worker.changes,
                            worker.privileged.as_ref(),
                            &worker.runtime,
                            call,
                        ),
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

/// Until the privileged side comes (ADR-0241, stage 3): every change is
/// refused, and the change kinds report `unsupported`.
pub struct Unavailable;

#[async_trait::async_trait]
impl Privileged for Unavailable {
    async fn change(&self, _command: &Command) -> ToolAnswer {
        error(
            code::UNSUPPORTED,
            "this agent cannot change anything yet; it updates by itself",
        )
    }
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
