//! `monitorflow-agent remote-files` (ADR-0198): the root helper that
//! starts a files session's worker as the account the host's
//! administrator chose for terminals, `remote.terminal_user`.
//!
//! The agent runs it through an exact sudo rule, the signed `remote_files`
//! command first on its stdin, the session's requests after it. Like
//! `remote-shell` (ADR-0190), it believes nothing the agent's user says:
//! it checks the command against its own copy of the certificate
//! authority, for this machine, unexpired and never used, and reads the
//! account from `agent.toml`, which root owns. Then it becomes
//! `runuser -u <account> -- monitorflow-agent remote-files-worker`, with
//! the same stdin and stdout.

use std::convert::Infallible;
use std::io::{self, Read};
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use monitorflow_common::command::REMOTE_FILES;
use monitorflow_common::config::{valid_terminal_user, AgentConfig};
use monitorflow_common::proto::v1::RemoteSessionOpen;
use monitorflow_common::remote_files::{FILES, MAX_TRANSFER_BYTES};
use prost::Message;

use crate::helper_trust::{authorize, HelperRequest, Place};

/// Where `runuser` is, on Debian, Ubuntu, RHEL and Rocky.
const RUNUSER: [&str; 2] = ["/usr/sbin/runuser", "/sbin/runuser"];
/// The agent's binary, as the sudo rule names it.
const AGENT: &str = "/usr/bin/monitorflow-agent";
/// How the agent starts this helper: `sudo` and these, exactly as the
/// sudo rule allows.
pub const HELPER: [&str; 3] = ["-n", AGENT, "remote-files"];

/// The account the configuration names, once it allows files.
pub fn account(config: &AgentConfig) -> Result<String, String> {
    if !config.remote.files {
        return Err("file transfers are not allowed on this server (remote.files)".into());
    }
    match &config.remote.terminal_user {
        Some(user) if valid_terminal_user(user) => Ok(user.clone()),
        Some(_) => Err("remote.terminal_user is not a valid account name".into()),
        None => Err(
            "remote.terminal_user is not set: files are seen as the agent's user, without this helper"
                .into(),
        ),
    }
}

/// The session's largest transfer, from the signed command's payload.
pub fn max_transfer(payload: &[u8]) -> Result<u64, String> {
    let open = RemoteSessionOpen::decode(payload).map_err(|e| e.to_string())?;
    if open.kind != FILES {
        return Err(format!("a {} session is not a files session", open.kind));
    }
    Ok(open.max_transfer_bytes.min(MAX_TRANSFER_BYTES))
}

/// `runuser -u <user> -- monitorflow-agent remote-files-worker`.
pub fn worker(runuser: &Path, user: &str, max_bytes: u64) -> Command {
    let mut command = Command::new(runuser);
    command
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .args(["-u", user, "--", AGENT, "remote-files-worker"])
        .arg(format!("--max-transfer-bytes={max_bytes}"));
    command
}

/// Reads stdin without a buffer, so the requests after the signed
/// command stay on the pipe for the worker.
struct Unbuffered;

impl Read for Unbuffered {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        Ok(rustix::io::read(io::stdin().as_fd(), buf)?)
    }
}

/// Checks the request on stdin and becomes the worker as the account.
/// Returns only when something refused it.
pub fn run(config_path: &Path, now_unix_ms: i64) -> Result<Infallible, String> {
    let request = HelperRequest::read(&mut Unbuffered).map_err(|e| e.to_string())?;
    let config: AgentConfig =
        monitorflow_common::config::load(config_path).map_err(|e| e.to_string())?;
    let user = account(&config)?;
    let place = Place::agent(&config.tls_paths());
    let command =
        authorize(&place, &request, REMOTE_FILES, now_unix_ms).map_err(|e| e.to_string())?;
    let max_bytes = max_transfer(&command.payload)?;
    let runuser = RUNUSER
        .iter()
        .map(Path::new)
        .find(|p| p.exists())
        .ok_or("runuser is not installed (util-linux)")?;
    let error = worker(runuser, &user, max_bytes).exec();
    Err(format!("cannot start the files worker as {user}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(files: bool, user: Option<&str>) -> AgentConfig {
        let mut config = AgentConfig::default();
        config.remote.files = files;
        config.remote.terminal_user = user.map(Into::into);
        config
    }

    #[test]
    fn the_account_comes_from_the_hosts_configuration_only() {
        assert_eq!(account(&config(true, Some("ops"))).unwrap(), "ops");
        assert!(account(&config(false, Some("ops")))
            .unwrap_err()
            .contains("remote.files"));
        assert!(account(&config(true, None))
            .unwrap_err()
            .contains("not set"));
        assert!(account(&config(true, Some("-c id"))).is_err());
        // The terminal's consent is not the files' consent.
        let mut terminal_only = config(false, Some("ops"));
        terminal_only.remote.terminal = true;
        assert!(account(&terminal_only).is_err());
    }

    #[test]
    fn only_a_files_session_starts_the_worker_within_the_bounds() {
        let open = |kind: &str, max| {
            RemoteSessionOpen {
                kind: kind.into(),
                max_transfer_bytes: max,
                ..RemoteSessionOpen::default()
            }
            .encode_to_vec()
        };
        assert_eq!(max_transfer(&open(FILES, 1 << 30)).unwrap(), 1 << 30);
        assert_eq!(
            max_transfer(&open(FILES, u64::MAX)).unwrap(),
            MAX_TRANSFER_BYTES
        );
        assert!(max_transfer(&open("terminal", 1 << 30)).is_err());
        assert!(max_transfer(b"\xff\xff").is_err());
    }

    #[test]
    fn the_worker_runs_as_that_account_with_a_clean_environment() {
        let command = worker(Path::new("/usr/sbin/runuser"), "ops", 1024);
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args,
            [
                "-u",
                "ops",
                "--",
                AGENT,
                "remote-files-worker",
                "--max-transfer-bytes=1024"
            ]
        );
        let env: Vec<_> = command
            .get_envs()
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        assert_eq!(env, ["PATH"]);
    }
}
