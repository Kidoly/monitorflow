//! The Processes, Services and Registry tabs of a server's page
//! (ADR-0241): what the agent, its root helper, the Windows update
//! service and the central server agree on.

use crate::command;
use crate::config::{AgentRemoteConfig, ToolAccess};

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
}
