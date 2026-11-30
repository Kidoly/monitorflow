//! The real server and relays, run as child processes the way an operator
//! runs them: a configuration file, `user add` for the administrator, then
//! the REST API for sites and tokens.

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{bail, Context};
use rustix::process::{kill_process, Pid, Signal};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};

/// Where the server stores data and how it is reached.
#[derive(Debug, Clone)]
pub struct ServerPorts {
    pub grpc: SocketAddr,
    pub enroll: SocketAddr,
    pub api: SocketAddr,
    pub mirror: SocketAddr,
}

impl ServerPorts {
    pub fn free() -> anyhow::Result<Self> {
        Ok(Self {
            grpc: free_addr()?,
            enroll: free_addr()?,
            api: free_addr()?,
            mirror: free_addr()?,
        })
    }

    pub fn grpc_url(&self) -> String {
        format!("https://{}", self.grpc)
    }

    pub fn enroll_url(&self) -> String {
        format!("https://{}", self.enroll)
    }

    pub fn api_url(&self) -> String {
        format!("http://{}", self.api)
    }
}

/// A free loopback port. Another process could take it before we bind it,
/// which nothing else on a test host does in practice.
pub fn free_addr() -> anyhow::Result<SocketAddr> {
    Ok(TcpListener::bind("127.0.0.1:0")?.local_addr()?)
}

/// A child process with its output in a log file.
pub struct Process {
    name: String,
    child: Child,
}

impl Process {
    fn spawn(name: &str, mut command: Command, log: &Path) -> anyhow::Result<Self> {
        let out = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .with_context(|| format!("opening {}", log.display()))?;
        let child = command
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(out.try_clone()?)
            .stderr(out)
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("starting the {name}"))?;
        Ok(Self {
            name: name.to_owned(),
            child,
        })
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    /// SIGTERM, then SIGKILL after `grace`.
    pub async fn stop(&mut self, grace: Duration) -> anyhow::Result<()> {
        if let Some(pid) = self.pid().and_then(|p| Pid::from_raw(p as i32)) {
            let _ = kill_process(pid, Signal::TERM);
        }
        match tokio::time::timeout(grace, self.child.wait()).await {
            Ok(status) => {
                let status = status?;
                if !status.success() {
                    tracing::warn!(name = %self.name, %status, "stopped with an error status");
                }
            }
            Err(_) => {
                tracing::warn!(name = %self.name, "did not stop in time; killing it");
                self.child.kill().await?;
            }
        }
        Ok(())
    }

    pub fn check_running(&mut self) -> anyhow::Result<()> {
        if let Some(status) = self.child.try_wait()? {
            bail!("the {} exited: {status}", self.name);
        }
        Ok(())
    }
}

/// `command` run by `wrapper`, its program and arguments after the
/// wrapper's; its environment, without what the wrapper resets.
pub fn wrapped(wrapper: &[String], command: Command) -> Command {
    let Some((program, args)) = wrapper.split_first() else {
        return command;
    };
    let inner = command.as_std();
    let mut outer = Command::new(program);
    outer
        .args(args)
        .arg(inner.get_program())
        .args(inner.get_args());
    for (key, value) in inner.get_envs() {
        match value {
            Some(value) => outer.env(key, value),
            None => outer.env_remove(key),
        };
    }
    outer
}

/// The first child of `pid`, from `/proc`.
fn first_child(pid: u32) -> Option<u32> {
    let children = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).ok()?;
    children.split_whitespace().next()?.parse().ok()
}

/// The central server under test.
pub struct Server {
    pub binary: PathBuf,
    pub config: PathBuf,
    pub ports: ServerPorts,
    pub log: PathBuf,
    pub process: Option<Process>,
    /// Runs the server inside the cgroup of a limited server side, like
    /// `sudo systemd-run --scope ...`; empty to run it directly.
    pub wrapper: Vec<String>,
}

impl Server {
    /// Writes the configuration in `dir`.
    pub fn prepare(
        binary: &Path,
        dir: &Path,
        database_url: &str,
        victoriametrics_url: &str,
        victorialogs_url: &str,
        storage_tls_dir: Option<&Path>,
    ) -> anyhow::Result<Self> {
        let ports = ServerPorts::free()?;
        let storage_tls = storage_tls_dir
            .map(|dir| format!("storage_tls_dir = \"{}\"\n", dir.display()))
            .unwrap_or_default();
        let data = dir.join("server");
        std::fs::create_dir_all(&data)?;
        let config = dir.join("server.toml");
        std::fs::write(
            &config,
            format!(
                r#"grpc_listen_addr = "{grpc}"
enroll_listen_addr = "{enroll}"
api_listen_addr = "{api}"
mirror_listen_addr = "{mirror}"
api_cookie_secure = false
database_url = "{database_url}"
victoriametrics_url = "{victoriametrics_url}"
victorialogs_url = "{victorialogs_url}"
{storage_tls}data_dir = "{data}"
server_names = ["127.0.0.1"]

[tls]
ca_cert = "{data}/tls/ca.pem"
cert = "{data}/tls/cert.pem"
key = "{data}/tls/key.pem"

[auto_update]
enabled = false
"#,
                grpc = ports.grpc,
                enroll = ports.enroll,
                api = ports.api,
                mirror = ports.mirror,
                data = data.display(),
            ),
        )?;
        Ok(Self {
            binary: binary.to_owned(),
            config,
            ports,
            log: dir.join("server.log"),
            process: None,
            wrapper: Vec::new(),
        })
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.binary);
        command.arg("--config").arg(&self.config);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("MONITORFLOW_") {
                command.env_remove(key);
            }
        }
        command
    }

    /// Starts the server and waits until its API says it is ready.
    pub async fn start(&mut self) -> anyhow::Result<()> {
        let process = Process::spawn("server", wrapped(&self.wrapper, self.command()), &self.log)?;
        self.process = Some(process);
        let ready = format!("{}/api/health/ready", self.ports.api_url());
        let client = reqwest::Client::new();
        for _ in 0..600 {
            if let Some(process) = &mut self.process {
                process.check_running()?;
            }
            if let Ok(response) = client.get(&ready).send().await {
                if response.status().is_success() {
                    return Ok(());
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!(
            "the server was not ready within a minute; see {}",
            self.log.display()
        )
    }

    pub async fn stop(&mut self) -> anyhow::Result<()> {
        if let Some(mut process) = self.process.take() {
            process.stop(Duration::from_secs(30)).await?;
        }
        Ok(())
    }

    /// The server's own process: under a wrapper, the last of the chain
    /// of its first children.
    pub fn pid(&self) -> Option<u32> {
        let mut pid = self.process.as_ref().and_then(Process::pid)?;
        if self.wrapper.is_empty() {
            return Some(pid);
        }
        while let Some(child) = first_child(pid) {
            pid = child;
        }
        Some(pid)
    }

    /// A password for the run's administrator that nobody can guess: a
    /// held run leaves the API up on loopback, which every user of the
    /// machine reaches.
    pub fn admin_password() -> anyhow::Result<String> {
        use std::io::Read;
        let mut bytes = [0u8; 16];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut random| random.read_exact(&mut bytes))
            .context("reading /dev/urandom")?;
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        Ok(format!("loadtest-{hex}"))
    }

    /// `user add`: an administrator of everything, password on stdin.
    pub async fn add_admin(&self, username: &str, password: &str) -> anyhow::Result<()> {
        let mut child = self
            .command()
            .args(["user", "add", "--username", username, "--role", "admin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("starting user add")?;
        let mut stdin = child.stdin.take().context("user add stdin")?;
        stdin.write_all(format!("{password}\n").as_bytes()).await?;
        drop(stdin);
        let output = child.wait_with_output().await?;
        if !output.status.success() {
            bail!(
                "user add failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        Ok(())
    }

    /// `token create` for relay `id` of site `site`, valid a day. Through
    /// the command line, as the relays listen on `127.0.0.1`, which the API
    /// refuses as a relay's name (ADR-0105).
    pub async fn relay_token(&self, id: &str, site: &str) -> anyhow::Result<String> {
        let output = self
            .command()
            .args(["token", "create", "--role", "relay", "--id", id])
            .args(["--site", site, "--ttl", "1d", "--server-name", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await
            .context("running token create")?;
        if !output.status.success() {
            bail!(
                "token create failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    }
}

/// A relay, enrolled with a single-use token.
pub struct Relay {
    pub listen: SocketAddr,
    pub process: Process,
}

impl Relay {
    pub async fn start(
        binary: &Path,
        dir: &Path,
        id: &str,
        token: &str,
        server: &ServerPorts,
    ) -> anyhow::Result<Self> {
        let listen = free_addr()?;
        let data = dir.join(id);
        std::fs::create_dir_all(&data)?;
        let config = dir.join(format!("{id}.toml"));
        std::fs::write(
            &config,
            format!(
                r#"listen_addr = "{listen}"
upstream_url = "{upstream}"
enroll_url = "{enroll}"
data_dir = "{data}"
enrollment_token = "{token}"
mirror_listen_addr = "{mirror}"
"#,
                upstream = server.grpc_url(),
                enroll = server.enroll_url(),
                data = data.display(),
                mirror = free_addr()?,
            ),
        )?;
        let mut command = Command::new(binary);
        command.arg("--config").arg(&config);
        let process = Process::spawn(id, command, &dir.join(format!("{id}.log")))?;
        Ok(Self { listen, process })
    }

    pub fn url(&self) -> String {
        format!("https://{}", self.listen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_admin_password_is_random() {
        let first = Server::admin_password().unwrap();
        let second = Server::admin_password().unwrap();
        assert_ne!(first, second);
        assert_eq!(first.len(), "loadtest-".len() + 32);
    }

    #[test]
    fn a_wrapper_runs_the_command_after_its_own_arguments() {
        let mut command = Command::new("/bin/server");
        command.arg("--config").arg("s.toml").env("NO_COLOR", "1");
        let wrapper: Vec<String> = ["sudo", "systemd-run", "--scope", "--"]
            .map(String::from)
            .to_vec();
        let outer = wrapped(&wrapper, command);
        let std = outer.as_std();
        assert_eq!(std.get_program(), "sudo");
        let args: Vec<_> = std.get_args().collect();
        assert_eq!(
            args,
            [
                "systemd-run",
                "--scope",
                "--",
                "/bin/server",
                "--config",
                "s.toml"
            ]
        );
        assert!(std
            .get_envs()
            .any(|(k, v)| k == "NO_COLOR" && v == Some("1".as_ref())));
        // No wrapper: the command as it is.
        let plain = wrapped(&[], Command::new("/bin/server"));
        assert_eq!(plain.as_std().get_program(), "/bin/server");
    }
}
