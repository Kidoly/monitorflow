//! `monitorflow-agent remote-access terminal on|off` (ADR-0190): allows
//! or refuses remote terminals on this host, `[remote] terminal` in the
//! configuration file. The Linux installer's `MF_REMOTE_TERMINAL` and the
//! MSI's `REMOTE_TERMINAL` run it. `remote-access desktop on|off` does the
//! same for remote desktops on Windows, `[remote] desktop`, which the
//! MSI's `REMOTE_DESKTOP` runs, and `remote-access files on|off` for the
//! Files tab (ADR-0198), `[remote] files`, which the installer's
//! `MF_REMOTE_FILES` and the MSI's `REMOTE_FILES` run.
//! `remote-access processes|services|registry off|read|change` sets the
//! consent of each tool of ADR-0241, `[remote] processes`, `services` and
//! `registry`, which the installer's `MF_REMOTE_PROCESSES` and
//! `MF_REMOTE_SERVICES` and the MSI's `REMOTE_PROCESSES`,
//! `REMOTE_SERVICES` and `REMOTE_REGISTRY` run.
//!
//! The file belongs to root (Linux) or to administrators (Windows), so
//! only they can run it: the agent's user cannot, and neither can the
//! central server. It leaves every other line, comments included, as it
//! was, and writes the file in place, so it keeps its owner and access
//! list, only when the result still loads. The agent reads the file at
//! start, so it must restart for the change to apply.

use std::path::Path;

use monitorflow_common::config::{AgentConfig, ToolAccess};
use monitorflow_common::remote_tools::Tool;

use crate::ai_commands::{edit_key, write_key};
pub use crate::ai_commands::{AiCommandsError as RemoteAccessError, Outcome};

/// `text` with `remote.terminal` set to `on`.
pub fn edit(text: &str, on: bool, path: &Path) -> Result<String, RemoteAccessError> {
    edit_key(text, "remote", "terminal", Some(toml_edit::value(on)), path)
}

/// Sets `remote.terminal` to `on` in the configuration file at `path`.
pub fn set(path: &Path, on: bool) -> Result<(Outcome, AgentConfig), RemoteAccessError> {
    write_key(path, "remote", "terminal", Some(toml_edit::value(on)))
}

/// Sets `remote.desktop` to `on` in the configuration file at `path`.
pub fn set_desktop(path: &Path, on: bool) -> Result<(Outcome, AgentConfig), RemoteAccessError> {
    write_key(path, "remote", "desktop", Some(toml_edit::value(on)))
}

/// Sets `remote.files` to `on` in the configuration file at `path`.
pub fn set_files(path: &Path, on: bool) -> Result<(Outcome, AgentConfig), RemoteAccessError> {
    write_key(path, "remote", "files", Some(toml_edit::value(on)))
}

/// Sets the key of `tool` (`remote.processes`, `remote.services` or
/// `remote.registry`) to `access` in the configuration file at `path`.
pub fn set_tool(
    path: &Path,
    tool: Tool,
    access: ToolAccess,
) -> Result<(Outcome, AgentConfig), RemoteAccessError> {
    write_key(
        path,
        "remote",
        tool.name(),
        Some(toml_edit::value(access.as_str())),
    )
}

/// Sets `remote.terminal_user` to `user` in the configuration file at
/// `path`, or removes it with `None`: terminals then run as the agent's
/// user. The configuration's checks refuse a name that is not a plain
/// account name.
pub fn set_user(
    path: &Path,
    user: Option<&str>,
) -> Result<(Outcome, AgentConfig), RemoteAccessError> {
    write_key(path, "remote", "terminal_user", user.map(toml_edit::value))
}

#[cfg(test)]
mod tests {
    use monitorflow_common::config::{self, Env};

    use super::*;

    const WRITTEN: &str = "# Written by the installer.\nupstream_url = \"https://relay:7443\"\n";

    fn load(text: &str) -> AgentConfig {
        config::parse_with_env(text, Path::new("agent.toml"), &Env::new()).unwrap()
    }

    #[test]
    fn allows_files_apart_from_terminals() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.toml");
        std::fs::write(&path, WRITTEN).unwrap();
        let (outcome, config) = set_files(&path, true).unwrap();
        assert_eq!(outcome, Outcome::Changed);
        assert!(config.remote.files && !config.remote.terminal);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(WRITTEN), "{text}");
        assert!(text.contains("[remote]\nfiles = true"), "{text}");
        assert_eq!(set_files(&path, true).unwrap().0, Outcome::Unchanged);
        let (_, config) = set_files(&path, false).unwrap();
        assert!(!config.remote.files);
    }

    #[test]
    fn sets_each_tool_apart_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.toml");
        std::fs::write(&path, WRITTEN).unwrap();
        let (outcome, config) = set_tool(&path, Tool::Processes, ToolAccess::Read).unwrap();
        assert_eq!(outcome, Outcome::Changed);
        assert_eq!(config.remote.processes, ToolAccess::Read);
        assert_eq!(config.remote.services, ToolAccess::Off);
        let (_, config) = set_tool(&path, Tool::Services, ToolAccess::Change).unwrap();
        assert_eq!(config.remote.processes, ToolAccess::Read);
        assert_eq!(config.remote.services, ToolAccess::Change);
        assert!(!config.remote.files && !config.remote.terminal);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(WRITTEN), "{text}");
        assert!(
            text.contains("[remote]\nprocesses = \"read\"\nservices = \"change\""),
            "{text}"
        );
        assert_eq!(
            set_tool(&path, Tool::Services, ToolAccess::Change)
                .unwrap()
                .0,
            Outcome::Unchanged
        );
        let (_, config) = set_tool(&path, Tool::Processes, ToolAccess::Off).unwrap();
        assert_eq!(config.remote.processes, ToolAccess::Off);
        let (_, config) = set_tool(&path, Tool::Registry, ToolAccess::Change).unwrap();
        assert_eq!(config.remote.registry, ToolAccess::Change);
    }

    #[test]
    fn allows_terminals_and_takes_them_back_keeping_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.toml");
        std::fs::write(&path, WRITTEN).unwrap();
        assert!(!load(WRITTEN).remote.terminal);
        let (outcome, config) = set(&path, true).unwrap();
        assert_eq!(outcome, Outcome::Changed);
        assert!(config.remote.terminal);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(WRITTEN), "{text}");
        assert!(text.contains("[remote]\nterminal = true"), "{text}");
        assert_eq!(set(&path, true).unwrap().0, Outcome::Unchanged);
        assert_eq!(set(&path, false).unwrap().0, Outcome::Changed);
        assert!(
            !load(&std::fs::read_to_string(&path).unwrap())
                .remote
                .terminal
        );
    }

    #[test]
    fn allows_desktops_apart_from_terminals() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.toml");
        std::fs::write(&path, WRITTEN).unwrap();
        let (outcome, config) = set_desktop(&path, true).unwrap();
        assert_eq!(outcome, Outcome::Changed);
        assert!(config.remote.desktop && !config.remote.terminal);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(WRITTEN), "{text}");
        assert!(text.contains("[remote]\ndesktop = true"), "{text}");
        assert_eq!(set_desktop(&path, true).unwrap().0, Outcome::Unchanged);
        let (_, config) = set(&path, true).unwrap();
        assert!(config.remote.desktop && config.remote.terminal);
        assert_eq!(set_desktop(&path, false).unwrap().0, Outcome::Changed);
        let config = load(&std::fs::read_to_string(&path).unwrap());
        assert!(!config.remote.desktop && config.remote.terminal);
    }

    #[test]
    fn chooses_the_account_and_refuses_what_is_not_a_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.toml");
        std::fs::write(&path, WRITTEN).unwrap();
        let (outcome, config) = set_user(&path, Some("ops")).unwrap();
        assert_eq!(outcome, Outcome::Changed);
        assert_eq!(config.remote.terminal_user.as_deref(), Some("ops"));
        assert_eq!(set_user(&path, Some("ops")).unwrap().0, Outcome::Unchanged);
        assert!(set_user(&path, Some("-oops")).is_err());
        assert_eq!(
            load(&std::fs::read_to_string(&path).unwrap())
                .remote
                .terminal_user
                .as_deref(),
            Some("ops")
        );
        assert_eq!(set_user(&path, None).unwrap().0, Outcome::Changed);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(load(&text).remote.terminal_user, None);
        assert!(text.starts_with(WRITTEN), "{text}");
    }

    #[test]
    fn edits_an_existing_table_and_refuses_what_it_cannot() {
        let text =
            format!("{WRITTEN}\n[remote] # here\nterminal = false\n\n[log]\nformat = \"json\"\n");
        let edited = edit(&text, true, Path::new("agent.toml")).unwrap();
        assert_eq!(edited, text.replace("terminal = false", "terminal = true"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.toml");
        assert!(matches!(
            set(&path, true),
            Err(RemoteAccessError::Read { .. })
        ));
        for text in ["upstream_url = ", "remote = 1\n"] {
            std::fs::write(&path, text).unwrap();
            assert!(set(&path, true).is_err(), "{text}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }
}
