//! The probes of the discovery rules (ADR-0229): which of the files and
//! sockets they name exist, whether the agent's user may use each socket,
//! and which of their read-only commands succeed. Only what the rules for
//! Linux name, compiled in; nothing else is looked at.

use std::os::unix::fs::FileTypeExt;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use monitorflow_common::proto::v1::{DiscoveredSocket, DiscoveryProbes};
use monitorflow_discovery_rules::{self as rules, Probes, System};

use super::{read_only, SEARCH_PATH};

/// Longest a command may take.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

/// Looks at what the rules for Linux name.
pub async fn run() -> DiscoveryProbes {
    probe(
        &rules::probes(rules::rules(), Some(System::Linux)),
        SEARCH_PATH,
    )
    .await
}

/// Looks at `wanted`, finding commands in `search`.
async fn probe(wanted: &Probes, search: &str) -> DiscoveryProbes {
    let files: Vec<String> = wanted.files.iter().cloned().collect();
    let sockets: Vec<String> = wanted.sockets.iter().cloned().collect();
    // A stat per path and an access(2) per socket, off the runtime.
    let (files, sockets) =
        tokio::task::spawn_blocking(move || (existing(&files), usable(&sockets)))
            .await
            .unwrap_or_default();
    let mut commands = Vec::new();
    for words in &wanted.commands {
        if succeeds(words, search).await {
            commands.push(rules::command_line(words));
        }
    }
    DiscoveryProbes {
        files,
        sockets,
        commands,
    }
}

fn existing(paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .filter(|path| Path::new(path).exists())
        .cloned()
        .collect()
}

/// The sockets among `paths`, and whether the agent's user may connect to
/// each: that takes write permission on the socket, which the kernel is
/// asked about with the agent's effective IDs. Connecting instead could
/// start a socket-activated service.
fn usable(paths: &[String]) -> Vec<DiscoveredSocket> {
    paths
        .iter()
        .filter(|path| std::fs::metadata(path).is_ok_and(|meta| meta.file_type().is_socket()))
        .map(|path| DiscoveredSocket {
            path: path.clone(),
            usable: rustix::fs::accessat(
                rustix::fs::CWD,
                path.as_str(),
                rustix::fs::Access::WRITE_OK,
                rustix::fs::AtFlags::EACCESS,
            )
            .is_ok(),
        })
        .collect()
}

/// Whether the command `words` exits with 0 within [`COMMAND_TIMEOUT`].
async fn succeeds(words: &[String], search: &str) -> bool {
    let Some((program, args)) = words.split_first() else {
        return false;
    };
    let mut command = read_only(program, search);
    command.args(args).stdout(Stdio::null());
    match tokio::time::timeout(COMMAND_TIMEOUT, command.status()).await {
        Ok(Ok(status)) => status.success(),
        Ok(Err(error)) => {
            tracing::debug!(%error, %program, "cannot run a discovery command");
            false
        }
        Err(_) => {
            tracing::debug!(%program, "a discovery command timed out");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn wanted(files: &[&str], sockets: &[&str], commands: &[&[&str]]) -> Probes {
        let owned = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect();
        Probes {
            files: owned(files),
            sockets: owned(sockets),
            commands: commands
                .iter()
                .map(|c| c.iter().map(|s| (*s).to_owned()).collect())
                .collect(),
        }
    }

    #[tokio::test]
    async fn files_and_sockets_that_exist_and_whether_a_socket_is_usable() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
        std::fs::write(at("version"), "8.3").unwrap();
        let _open = std::os::unix::net::UnixListener::bind(at("open.sock")).unwrap();
        let _closed = std::os::unix::net::UnixListener::bind(at("closed.sock")).unwrap();
        std::fs::set_permissions(at("closed.sock"), std::fs::Permissions::from_mode(0o000))
            .unwrap();
        let found = probe(
            &wanted(
                &[&at("version"), &at("missing")],
                // A plain file is not a socket.
                &[&at("open.sock"), &at("closed.sock"), &at("version")],
                &[],
            ),
            SEARCH_PATH,
        )
        .await;
        assert_eq!(found.files, [at("version")]);
        let sockets: Vec<(&str, bool)> = found
            .sockets
            .iter()
            .map(|s| (s.path.as_str(), s.usable))
            .collect();
        // Root may use any socket.
        let root = rustix::process::geteuid().is_root();
        assert_eq!(
            sockets,
            [
                (at("closed.sock").as_str(), root),
                (at("open.sock").as_str(), true)
            ]
        );
    }

    #[tokio::test]
    async fn commands_count_when_they_exit_with_zero() {
        let dir = tempfile::tempdir().unwrap();
        for (name, code) in [("docker", 0), ("podman", 3)] {
            let path = dir.path().join(name);
            // Only `LC_ALL=C` and `PATH` reach the command.
            let script = format!(
                "#!/bin/sh\n[ \"$LC_ALL\" = C ] && [ -z \"$HOME\" ] || exit 9\nexit {code}\n"
            );
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let search = format!("{}:/usr/bin:/bin", dir.path().display());
        let found = probe(
            &wanted(
                &[],
                &[],
                &[
                    &["docker", "ps", "--quiet"],
                    &["podman", "ps", "--quiet"],
                    &["absent", "ps"],
                ],
            ),
            &search,
        )
        .await;
        assert_eq!(found.commands, ["docker ps --quiet"]);
    }
}
