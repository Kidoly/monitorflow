//! Runs package tools: privileged ones through `sudo -n` with the fixed
//! command lines of ADR-0031, ADR-0032 and ADR-0036, so sudoers rules can
//! name them (`deploy/sudoers/monitorflow-agent`), reads as the agent's own
//! user, and the package managers as the root helper itself.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use super::PackageError;
use crate::os::OsFamily;

/// Time allowed to an unprivileged read like `dpkg-query`.
pub const READ_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Where the tools are. [`Default`] is the real system; tests point them at
/// fakes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tools {
    pub sudo: PathBuf,
    pub apt_get: PathBuf,
    pub dpkg_query: PathBuf,
    pub dnf: PathBuf,
    pub rpm: PathBuf,
    pub shutdown: PathBuf,
    /// This binary, as sudoers names it, for the `sources` and `packages`
    /// root helpers.
    pub agent: PathBuf,
    /// Exists when a Debian-family host needs a reboot.
    pub reboot_required_file: PathBuf,
    /// Flatpak, when installed (ADR-0138).
    pub flatpak: PathBuf,
    /// The snap command, for the root helper's refreshes (ADR-0138).
    pub snap: PathBuf,
    /// snapd's REST API, which the agent reads as its own user (ADR-0138).
    pub snapd_socket: PathBuf,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            sudo: "/usr/bin/sudo".into(),
            apt_get: "/usr/bin/apt-get".into(),
            dpkg_query: "/usr/bin/dpkg-query".into(),
            dnf: "/usr/bin/dnf".into(),
            rpm: "/usr/bin/rpm".into(),
            shutdown: "/usr/sbin/shutdown".into(),
            agent: "/usr/bin/monitorflow-agent".into(),
            reboot_required_file: "/var/run/reboot-required".into(),
            flatpak: "/usr/bin/flatpak".into(),
            snap: "/usr/bin/snap".into(),
            snapd_socket: "/run/snapd.socket".into(),
        }
    }
}

/// What a finished process left.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Run {
    /// The command line, for the command's output.
    pub line: String,
    /// -1 when killed by a signal.
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Run {
    pub fn success(&self) -> bool {
        self.code == 0
    }
}

impl Tools {
    /// Whether `family`'s package tools are on this host: an image-based
    /// system can belong to a family and have none (ADR-0063).
    pub fn package_manager(&self, family: OsFamily) -> bool {
        match family {
            OsFamily::Debian => self.apt_get.exists() && self.dpkg_query.exists(),
            OsFamily::Rhel => self.dnf.exists() && self.rpm.exists(),
            OsFamily::Linux => false,
            // The update service, whatever the paths here (ADR-0049).
            #[cfg(windows)]
            OsFamily::Windows => true,
        }
    }

    /// Runs `program args` as root: `sudo -n [env…] program args`. Sudo
    /// passes `env` only where sudoers keeps those variables. No timeout:
    /// the command dispatcher bounds the whole command, and dropping the
    /// future kills the process.
    pub async fn privileged(
        &self,
        env: &[(&str, &str)],
        program: &Path,
        args: &[&str],
    ) -> Result<Run, PackageError> {
        self.privileged_with_input(env, program, args, None).await
    }

    /// [`Self::privileged`] with `input` written to the program's stdin,
    /// which is then closed.
    pub async fn privileged_with_input(
        &self,
        env: &[(&str, &str)],
        program: &Path,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> Result<Run, PackageError> {
        let mut argv: Vec<String> = vec!["-n".into()];
        argv.extend(env.iter().map(|(k, v)| format!("{k}={v}")));
        argv.push(program.display().to_string());
        argv.extend(args.iter().map(|a| a.to_string()));
        let line = format!("sudo {}", argv.join(" "));
        run(&self.sudo, &argv, &[], line, None, input).await
    }

    /// Runs `program args` as the current user with `env` added: the root
    /// helper running a package manager. No timeout, as for
    /// [`Self::privileged`]. On Linux the program gets only `PATH` and
    /// `env`, as under sudo, whatever the helper's own environment holds,
    /// and runs from `/`: dnf reads a name ending in `.rpm` as a file in
    /// its working directory, which sudo keeps from the caller.
    pub async fn direct(
        &self,
        env: &[(&str, &str)],
        program: &Path,
        args: &[String],
    ) -> Result<Run, PackageError> {
        let line = format!("{} {}", program.display(), args.join(" "));
        run_with(program, args, env, line, None, None, cfg!(unix)).await
    }

    /// Runs `program args` as the agent's user, in the C locale, within
    /// [`READ_TIMEOUT`].
    pub async fn read(&self, program: &Path, args: &[&str]) -> Result<Run, PackageError> {
        let line = format!("{} {}", program.display(), args.join(" "));
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        run(
            program,
            &args,
            &[("LC_ALL", "C")],
            line,
            Some(READ_TIMEOUT),
            None,
        )
        .await
    }
}

#[cfg(unix)]
impl Tools {
    /// Whether sudo's rules let this user run the agent's root helper
    /// `args`: `sudo -n -l` with its exact line.
    pub async fn sudo_allows(&self, args: &[&str]) -> bool {
        let agent = self.agent.display().to_string();
        let mut argv = vec!["-n", "-l", agent.as_str()];
        argv.extend(args);
        match self.read(&self.sudo, &argv).await {
            Ok(run) => run.success(),
            Err(error) => {
                tracing::debug!(%error, helper = ?args, "cannot ask sudo about a root helper");
                false
            }
        }
    }

    /// Runs the agent's root helper `args` through sudo, with `command`
    /// as the central server signed it on its stdin, which the helper
    /// checks itself (ADR-0108), and makes the command's output of what
    /// it printed. When it fails, the error is its last line on stderr,
    /// or `old_rules` when sudo refused to run it, and the exit code at
    /// least 1.
    pub async fn run_helper(
        &self,
        args: &[&str],
        command: &monitorflow_common::proto::v1::Command,
        old_rules: Option<&str>,
    ) -> crate::commands::Output {
        let request = crate::helper_trust::HelperRequest::of(command).framed();
        let run = self
            .privileged_with_input(&[], &self.agent, args, Some(&request))
            .await;
        let mut output = crate::commands::Output::default();
        match run {
            Ok(run) => {
                tracing::info!(exit_code = run.code, helper = ?args, "root helper finished");
                if !run.success() {
                    output.exit_code = if run.code == 0 { 1 } else { run.code };
                    let stderr = String::from_utf8_lossy(&run.stderr);
                    let refused = stderr.contains("a password is required")
                        || stderr.contains("a terminal is required");
                    output.error = Some(match old_rules {
                        Some(old_rules) if refused => old_rules.to_owned(),
                        _ => PackageError::helper(&run).to_string(),
                    });
                }
                output.stdout = run.stdout;
                output.stderr = run.stderr;
            }
            Err(error) => {
                output.exit_code = 1;
                output.error = Some(error.to_string());
            }
        }
        output
    }
}

/// The `PATH` a package manager gets from the root helper, as sudo's
/// `secure_path` gives it.
const SAFE_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

async fn run(
    program: &Path,
    args: &[String],
    env: &[(&str, &str)],
    line: String,
    limit: Option<Duration>,
    input: Option<&[u8]>,
) -> Result<Run, PackageError> {
    run_with(program, args, env, line, limit, input, false).await
}

/// [`run`], with `clean` starting `program` from an empty environment
/// holding only [`SAFE_PATH`] and `env`.
async fn run_with(
    program: &Path,
    args: &[String],
    env: &[(&str, &str)],
    line: String,
    limit: Option<Duration>,
    input: Option<&[u8]>,
    clean: bool,
) -> Result<Run, PackageError> {
    let mut command = tokio::process::Command::new(program);
    if clean {
        command.env_clear().env("PATH", SAFE_PATH).current_dir("/");
    }
    command
        .args(args)
        .envs(env.iter().copied())
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command
        .spawn()
        .map_err(|e| PackageError::Spawn(program.display().to_string(), e.to_string()))?;
    let stdin = child.stdin.take();
    let feed = async move {
        if let (Some(mut stdin), Some(input)) = (stdin, input) {
            // A program exiting without reading all of it is not an error
            // here: its exit code says what happened.
            let _ = tokio::io::AsyncWriteExt::write_all(&mut stdin, input).await;
        }
    };
    let output = async move { tokio::join!(feed, child.wait_with_output()).1 };
    let output = match limit {
        Some(limit) => tokio::time::timeout(limit, output)
            .await
            .map_err(|_| PackageError::Timeout(line.clone()))?,
        None => output.await,
    }
    .map_err(|e| PackageError::Spawn(program.display().to_string(), e.to_string()))?;
    Ok(Run {
        line,
        code: output.status.code().unwrap_or(-1),
        stdout: output.stdout,
        stderr: output.stderr,
    })
}
