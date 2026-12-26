//! The Processes, Services and Registry tabs of a server's page
//! (ADR-0241): what the agent, its root helper, the Windows update
//! service and the central server agree on.
//!
//! A call or an answer crosses a session in parts ([`parts`],
//! [`Assembler`]) of at most [`MAX_CHUNK`] bytes, so that each sealed
//! frame fits in a PostgreSQL notification between central server
//! instances (ADR-0190).

use std::collections::HashMap;

use crate::command;
use crate::config::{AgentRemoteConfig, ToolAccess};
use crate::proto::v1::{tool_answer, ToolAnswer, ToolError, ToolPart};
use crate::remote::MAX_CHUNK;

pub mod protected;
pub mod registry;

/// The largest call or answer either side takes, whole.
pub const MAX_MESSAGE: usize = 8 * 1024 * 1024;
/// Calls one session runs at once.
pub const MAX_CALLS: usize = 4;
/// How long a signed change lives, from when the central server signs it.
pub const CHANGE_LIFETIME_MS: i64 = 2 * 60 * 1000;
/// Processes in one list; the least busy are left out.
pub const MAX_PROCESSES: usize = 5_000;
/// Bytes of a process's command line in a list.
pub const MAX_COMMAND_LINE: usize = 4 * 1024;
/// Services in one list; the last by name are left out.
pub const MAX_SERVICES: usize = 5_000;

/// Bytes Linux keeps of a process's name (`TASK_COMM_LEN` less its NUL).
const COMM_LEN: usize = 15;

/// A process's name in full: Linux cuts `name` at 15 bytes, and the
/// program or the script its command line starts with has the rest
/// (`monitorflow-age` runs `/usr/bin/monitorflow-agent run`). Only that
/// file name is taken, when it starts with `name`: never an argument,
/// which may hold a secret. The central server does it too, for agents
/// older than this.
pub fn full_name(name: &str, command_line: &str) -> String {
    if name.len() != COMM_LEN {
        return name.to_owned();
    }
    command_line
        .split_whitespace()
        .take(2)
        .enumerate()
        // The program, or the script after its interpreter, by its path.
        .filter(|(i, word)| *i == 0 || word.starts_with('/'))
        .filter_map(|(_, word)| word.rsplit('/').next())
        // `name: what it does`, as daemons title themselves.
        .map(|file| file.trim_end_matches(':'))
        .find(|file| {
            file.len() > COMM_LEN
                && file.starts_with(name)
                && file
                    .chars()
                    .all(|c| c.is_alphanumeric() || "-_.+@".contains(c))
        })
        .unwrap_or(name)
        .to_owned()
}

/// The Services tab's words, the same on Linux and Windows (ADR-0241).
pub mod service {
    /// `ServiceChange.action`.
    pub mod action {
        pub const START: &str = "start";
        pub const STOP: &str = "stop";
        pub const RESTART: &str = "restart";
        /// Start at boot.
        pub const ENABLE: &str = "enable";
        /// Not at boot.
        pub const DISABLE: &str = "disable";
        pub const ALL: [&str; 5] = [START, STOP, RESTART, ENABLE, DISABLE];

        /// Whether `action` stops a service or keeps it from starting at
        /// boot: refused on the protected ones.
        pub fn stops(action: &str) -> bool {
            matches!(action, STOP | RESTART | DISABLE)
        }

        /// What `action` did, after the service's name: "nginx.service
        /// restarted".
        pub fn done(action: &str) -> &'static str {
            match action {
                START => "started",
                STOP => "stopped",
                RESTART => "restarted",
                ENABLE => "set to start at boot",
                DISABLE => "set not to start at boot",
                _ => "changed",
            }
        }
    }

    /// `ServiceInfo.state`.
    pub mod state {
        pub const RUNNING: &str = "running";
        pub const STOPPED: &str = "stopped";
        pub const FAILED: &str = "failed";
        pub const STARTING: &str = "starting";
        pub const STOPPING: &str = "stopping";
        pub const PAUSED: &str = "paused";
        pub const OTHER: &str = "other";
    }

    /// `ServiceInfo.start`: whether it starts at boot.
    pub mod start {
        /// systemd `enabled`, Windows automatic.
        pub const AUTOMATIC: &str = "automatic";
        /// Windows automatic, delayed.
        pub const DELAYED: &str = "delayed";
        /// systemd `disabled`, Windows manual: started by hand or by
        /// another service.
        pub const MANUAL: &str = "manual";
        /// systemd `masked`, Windows disabled: never starts.
        pub const DISABLED: &str = "disabled";
        /// systemd `static`, `indirect`, `generated`...: started by
        /// another unit, which `enable` and `disable` do not change.
        pub const STATIC: &str = "static";
    }
}

/// `ToolError.code`, also the API's `code` for the same failures.
pub mod code {
    /// The call or its payload is not valid.
    pub const INVALID: &str = "invalid";
    /// What the call names does not exist (any more).
    pub const NOT_FOUND: &str = "not_found";
    /// It is on a list of what must not move (ADR-0241).
    pub const PROTECTED: &str = "protected";
    /// The process ID now names another process.
    pub const CHANGED: &str = "changed";
    pub const PERMISSION_DENIED: &str = "permission_denied";
    /// The host allows this tool to read, not to change.
    pub const CHANGES_OFF: &str = "changes_off";
    /// The update service is busy with updates.
    pub const BUSY: &str = "busy";
    /// This system, or this agent, cannot do it.
    pub const UNSUPPORTED: &str = "unsupported";
    pub const FAILED: &str = "failed";
}

/// An answer that says why a call failed.
pub fn error(code: &str, message: impl Into<String>) -> ToolAnswer {
    ToolAnswer {
        body: Some(tool_answer::Body::Error(ToolError {
            code: code.to_owned(),
            message: message.into(),
        })),
    }
}

/// `message`, encoded as call or answer `id`, in parts of at most
/// [`MAX_CHUNK`] bytes; an empty message is one empty part.
pub fn parts(id: u32, message: &[u8]) -> Vec<ToolPart> {
    if message.is_empty() {
        return vec![ToolPart {
            id,
            part: Vec::new(),
            last: true,
        }];
    }
    let count = message.len().div_ceil(MAX_CHUNK);
    message
        .chunks(MAX_CHUNK)
        .enumerate()
        .map(|(i, chunk)| ToolPart {
            id,
            part: chunk.to_vec(),
            last: i + 1 == count,
        })
        .collect()
}

/// Why parts were refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PartError {
    #[error("a call or answer is larger than {MAX_MESSAGE} bytes")]
    TooLarge,
    #[error("more than {MAX_CALLS} calls are under way")]
    TooMany,
    #[error("a part is larger than {MAX_CHUNK} bytes")]
    PartTooLarge,
}

/// Puts parts back together, at most [`MAX_CALLS`] messages at once and
/// each at most [`MAX_MESSAGE`] bytes.
#[derive(Debug, Default)]
pub struct Assembler {
    open: HashMap<u32, Vec<u8>>,
}

impl Assembler {
    /// Takes `part`; returns its message once whole. A refused part
    /// drops what its message had.
    pub fn push(&mut self, part: ToolPart) -> Result<Option<(u32, Vec<u8>)>, PartError> {
        if part.part.len() > MAX_CHUNK {
            self.open.remove(&part.id);
            return Err(PartError::PartTooLarge);
        }
        if !self.open.contains_key(&part.id) && self.open.len() >= MAX_CALLS {
            return Err(PartError::TooMany);
        }
        let message = self.open.entry(part.id).or_default();
        if message.len() + part.part.len() > MAX_MESSAGE {
            self.open.remove(&part.id);
            return Err(PartError::TooLarge);
        }
        message.extend_from_slice(&part.part);
        if !part.last {
            return Ok(None);
        }
        Ok(self.open.remove(&part.id).map(|message| (part.id, message)))
    }

    /// Forgets message `id`, whole or not.
    pub fn forget(&mut self, id: u32) {
        self.open.remove(&id);
    }
}

/// One tool of a server's page, with a consent of its own on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    Processes,
    Services,
    Registry,
}

impl Tool {
    pub const ALL: [Tool; 3] = [Tool::Processes, Tool::Services, Tool::Registry];

    /// The session's kind (`RemoteSessionOpen.kind`), the key of
    /// `[remote]` in `agent.toml` and the word of `remote-access`.
    pub fn name(self) -> &'static str {
        match self {
            Tool::Processes => "processes",
            Tool::Services => "services",
            Tool::Registry => "registry",
        }
    }

    /// The tool whose session kind is `name`.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.name() == name)
    }

    /// The command kind that opens its sessions.
    pub fn session_kind(self) -> &'static str {
        match self {
            Tool::Processes => command::REMOTE_PROCESSES,
            Tool::Services => command::REMOTE_SERVICES,
            Tool::Registry => command::REMOTE_REGISTRY,
        }
    }

    /// The command kind of its signed changes.
    pub fn change_kind(self) -> &'static str {
        match self {
            Tool::Processes => command::PROCESS_CHANGE,
            Tool::Services => command::SERVICE_CHANGE,
            Tool::Registry => command::REGISTRY_CHANGE,
        }
    }

    /// The tool whose changes have the command kind `kind`.
    pub fn of_change(kind: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.change_kind() == kind)
    }

    /// What the host's administrator allowed for it.
    pub fn access(self, remote: &AgentRemoteConfig) -> ToolAccess {
        match self {
            Tool::Processes => remote.processes,
            Tool::Services => remote.services,
            Tool::Registry => remote.registry,
        }
    }

    /// Whether it exists on Linux; the registry does not.
    pub fn on_linux(self) -> bool {
        self != Tool::Registry
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_tool_has_its_own_kinds_and_key() {
        let mut kinds = std::collections::BTreeSet::new();
        for tool in Tool::ALL {
            assert_eq!(Tool::named(tool.name()), Some(tool));
            assert_eq!(Tool::of_change(tool.change_kind()), Some(tool));
            assert!(kinds.insert(tool.session_kind()));
            assert!(kinds.insert(tool.change_kind()));
            assert!(kinds.insert(tool.name()));
        }
        // A session kind is never another tool's, nor a change kind.
        assert_eq!(Tool::named("files"), None);
        assert_eq!(Tool::of_change(command::REMOTE_PROCESSES), None);
    }

    #[test]
    fn names_linux_cut_are_completed_from_the_program_alone() {
        let full = |line| full_name("monitorflow-age", line);
        assert_eq!(full("/usr/bin/monitorflow-agent run"), "monitorflow-agent");
        assert_eq!(full("monitorflow-agent: worker"), "monitorflow-agent");
        assert_eq!(
            full_name(
                "unattended-upgr",
                "/usr/bin/python3 /usr/bin/unattended-upgrade-shutdown --wait"
            ),
            "unattended-upgrade-shutdown"
        );
        // Never an argument, nor something that is no file name.
        for line in [
            "",
            "/usr/bin/other",
            "/bin/sh -c /opt/monitorflow-agent",
            "/bin/sh monitorflow-agent-secret",
            "monitorflow-agent=secret",
            "/usr/bin/monitorflow-age",
        ] {
            assert_eq!(full(line), "monitorflow-age", "{line}");
        }
        // Not cut: kept, whatever runs it. Windows names never are.
        assert_eq!(full_name("nginx", "/usr/sbin/nginx-debug"), "nginx");
        assert_eq!(
            full_name("SearchIndex.exe", r"C:\Windows\SearchIndex.exe -x"),
            "SearchIndex.exe"
        );
    }

    #[test]
    fn the_access_is_the_tools_own_key() {
        let remote = AgentRemoteConfig {
            processes: ToolAccess::Read,
            services: ToolAccess::Change,
            ..AgentRemoteConfig::default()
        };
        assert_eq!(Tool::Processes.access(&remote), ToolAccess::Read);
        assert_eq!(Tool::Services.access(&remote), ToolAccess::Change);
        assert_eq!(Tool::Registry.access(&remote), ToolAccess::Off);
        assert!(!Tool::Registry.on_linux() && Tool::Services.on_linux());
    }

    #[test]
    fn messages_cross_in_parts_and_come_back_whole() {
        let message: Vec<u8> = (0..(MAX_CHUNK * 2 + 10)).map(|i| i as u8).collect();
        let parts = parts(7, &message);
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|p| p.id == 7 && p.part.len() <= MAX_CHUNK));
        assert_eq!(parts.iter().filter(|p| p.last).count(), 1);
        let mut assembler = Assembler::default();
        let mut whole = None;
        for part in parts {
            whole = assembler.push(part).unwrap();
        }
        assert_eq!(whole, Some((7, message)));
        // An empty message is one part.
        let empty = super::parts(8, &[]);
        assert_eq!(empty.len(), 1);
        assert_eq!(assembler.push(empty[0].clone()), Ok(Some((8, Vec::new()))));
    }

    #[test]
    fn the_assembler_bounds_sizes_and_calls() {
        let mut assembler = Assembler::default();
        let part = |id, len, last| ToolPart {
            id,
            part: vec![0; len],
            last,
        };
        assert_eq!(
            assembler.push(part(1, MAX_CHUNK + 1, true)),
            Err(PartError::PartTooLarge)
        );
        for id in 0..MAX_CALLS as u32 {
            assert_eq!(assembler.push(part(id, 1, false)), Ok(None));
        }
        assert_eq!(assembler.push(part(99, 1, true)), Err(PartError::TooMany));
        assembler.forget(0);
        assert_eq!(assembler.push(part(99, 1, true)), Ok(Some((99, vec![0]))));
        // One message past the largest is dropped whole.
        let mut big = Assembler::default();
        for _ in 0..MAX_MESSAGE / MAX_CHUNK {
            assert_eq!(big.push(part(5, MAX_CHUNK, false)), Ok(None));
        }
        assert_eq!(big.push(part(5, 1, true)), Err(PartError::TooLarge));
        assert_eq!(big.push(part(5, 1, true)), Ok(Some((5, vec![0]))));
    }
}
