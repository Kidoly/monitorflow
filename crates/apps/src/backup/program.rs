//! The programs the agent runs to read a backup tool (ADR-0242): `restic`,
//! `borg` and `veeamconfig`. The central server never names
//! one, as it never names a script (ADR-0024): each is looked for in
//! [`DIRS`], checked like a script, and run with fixed arguments, without
//! a shell, with an environment of its own, in a process group killed at
//! the deadline. Secrets go in the environment, which only the agent's
//! user and root can read, never in arguments, which `ps` shows to all.

use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::time::Instant;

use crate::{Failure, Reason};

/// Where programs are looked for, in order: where the tools' packages and
/// releases put them.
pub const DIRS: [&str; 2] = ["/usr/bin", "/usr/local/bin"];
const PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
/// Standard output read, at most.
pub const MAX_STDOUT: usize = 16 << 20;
/// Standard error kept for the message, at most.
const MAX_STDERR: usize = 64 << 10;

/// What a run printed and how it ended.
#[derive(Debug)]
pub struct Output {
    /// The exit code; `None` when a signal ended it.
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

/// The program `name` from [`DIRS`], owned by one of `owners`:
/// `not_installed` when there is none, `permission` when the one found
/// fails the checks of [`check`].
pub fn find(name: &str, owners: &[u32]) -> Result<PathBuf, Failure> {
    for dir in DIRS {
        let path = Path::new(dir).join(name);
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            _ => return check(&path, owners).map_err(|why| Failure::new(Reason::Permission, why)),
        }
    }
    Err(Failure::new(
        Reason::NotInstalled,
        format!("{name} is not installed in {}", DIRS.join(" or ")),
    ))
}

/// `path`, symlinks resolved, when it is a regular executable file owned
/// by one of `owners` and not writable by group or other, in a folder of
/// the same kind, starting with `#!` or an ELF header so nothing falls
/// back to a shell (ADR-0024).
pub fn check(path: &Path, owners: &[u32]) -> Result<PathBuf, String> {
    let shown = path.display();
    let resolved = std::fs::canonicalize(path).map_err(|e| format!("{shown}: {e}"))?;
    let meta = std::fs::metadata(&resolved).map_err(|e| format!("{shown}: {e}"))?;
    let refuse = |why: String| Err(format!("{} {why}", resolved.display()));
    if !meta.is_file() {
        return refuse("is not a regular file".into());
    }
    if !owners.contains(&meta.uid()) {
        return refuse(format!(
            "is owned by uid {}, neither root nor the agent",
            meta.uid()
        ));
    }
    if meta.mode() & 0o022 != 0 {
        return refuse("is writable by group or other".into());
    }
    if meta.mode() & 0o111 == 0 {
        return refuse("is not executable".into());
    }
    if let Some(dir) = resolved.parent() {
        let meta = std::fs::metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        if !owners.contains(&meta.uid()) || meta.mode() & 0o022 != 0 {
            return Err(format!(
                "{} is owned by neither root nor the agent, or is writable by group or other",
                dir.display()
            ));
        }
    }
    let mut magic = [0u8; 4];
    let read = std::fs::File::open(&resolved)
        .and_then(|mut f| io::Read::read(&mut f, &mut magic))
        .map_err(|e| format!("{shown}: {e}"))?;
    if !(magic[..read].starts_with(b"#!") || magic[..read] == *b"\x7fELF") {
        return refuse("does not start with `#!` nor is an ELF binary".into());
    }
    Ok(resolved)
}

/// Root and the agent's own user, as for scripts.
pub fn owners() -> Vec<u32> {
    vec![0, rustix::process::geteuid().as_raw()]
}

/// Kills a process group when dropped: at the deadline, when the
/// collection is cancelled, and after a normal exit, so nothing the
/// program started (restic's `ssh`) outlives the run.
struct Group(Option<rustix::process::Pid>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            // ESRCH when the group is already gone.
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
    }
}

/// Runs `path` with `args` and `env` until `cutoff`.
pub async fn run(
    path: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    cutoff: Instant,
) -> Result<Output, Failure> {
    run_named(path, None, args, env, cutoff).await
}

/// [`run`], the program told it was started as `name`: for one that
/// [`find`] resolved from a link and that acts by the name it was started
/// as (`veeamconfig`, a link to `veeamworker`).
pub async fn run_named(
    path: &Path,
    name: Option<&str>,
    args: &[&str],
    env: &[(&str, &str)],
    cutoff: Instant,
) -> Result<Output, Failure> {
    let mut command = tokio::process::Command::new(path);
    if let Some(name) = name {
        command.arg0(name);
    }
    command
        .args(args)
        .env_clear()
        .env("PATH", PATH)
        .env("LC_ALL", "C")
        .envs(env.iter().copied())
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    let mut child = command.spawn().map_err(|e| {
        let reason = match e.kind() {
            io::ErrorKind::NotFound => Reason::NotInstalled,
            _ => Reason::Permission,
        };
        Failure::new(reason, format!("cannot run {}: {e}", path.display()))
    })?;
    // The child leads its own group, whose ID is its PID.
    let _group = Group(
        child
            .id()
            .and_then(|id| rustix::process::Pid::from_raw(id as i32)),
    );
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let work = async {
        let (out, err) = tokio::join!(
            drain(&mut stdout, MAX_STDOUT + 1),
            drain(&mut stderr, MAX_STDERR)
        );
        let (out, err) = (out?, err?);
        Ok::<_, io::Error>((child.wait().await?, out, err))
    };
    let (status, stdout, stderr) = match tokio::time::timeout_at(cutoff, work).await {
        Err(_) => {
            return Err(Failure::new(
                Reason::Timeout,
                "no answer before the check's timeout",
            ))
        }
        Ok(Err(e)) => {
            return Err(Failure::new(
                Reason::Protocol,
                format!("cannot read its output: {e}"),
            ))
        }
        Ok(Ok(done)) => done,
    };
    if stdout.len() > MAX_STDOUT {
        return Err(Failure::new(
            Reason::Protocol,
            format!("it wrote more than {} MiB", MAX_STDOUT >> 20),
        ));
    }
    Ok(Output {
        code: status.code(),
        stdout,
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
}

/// Reads `reader` to its end, keeping the first `keep` bytes, so a
/// program writing more never blocks on a full pipe.
async fn drain(reader: &mut (impl AsyncRead + Unpin), keep: usize) -> io::Result<Vec<u8>> {
    let mut kept = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            return Ok(kept);
        }
        let room = keep.saturating_sub(kept.len());
        kept.extend_from_slice(&buf[..n.min(room)]);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn me() -> Vec<u32> {
        vec![rustix::process::geteuid().as_raw()]
    }

    fn install(dir: &Path, body: &str, mode: u32) -> PathBuf {
        let path = dir.join("tool");
        monitorflow_sensors::testing::write_executable(&path, body, mode);
        path
    }

    fn folder() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }

    fn soon(secs: u64) -> Instant {
        Instant::now() + Duration::from_secs(secs)
    }

    #[test]
    fn programs_are_checked_like_scripts() {
        let dir = folder();
        let ok = install(dir.path(), "#!/bin/sh\necho hi\n", 0o755);
        assert_eq!(check(&ok, &me()), Ok(std::fs::canonicalize(&ok).unwrap()));
        assert!(check(&ok, &[0])
            .unwrap_err()
            .contains("neither root nor the agent"));
        let writable = install(dir.path(), "#!/bin/sh\n", 0o775);
        assert!(check(&writable, &me()).unwrap_err().contains("writable"));
        let plain = install(dir.path(), "echo hi\n", 0o755);
        assert!(check(&plain, &me()).unwrap_err().contains("ELF"));
        let lonely = install(dir.path(), "#!/bin/sh\n", 0o644);
        assert!(check(&lonely, &me())
            .unwrap_err()
            .contains("not executable"));
        let missing = find("monitorflow-no-such-tool", &me()).unwrap_err();
        assert_eq!(missing.reason, Reason::NotInstalled);
        assert!(missing.error.contains("/usr/bin or /usr/local/bin"));
    }

    #[tokio::test]
    async fn runs_with_its_own_environment_only() {
        let dir = folder();
        let tool = install(
            dir.path(),
            "#!/bin/sh\necho \"$1 $SECRET ${HOME:-nohome} $PATH\"\necho oops >&2\nexit 3\n",
            0o755,
        );
        let out = run(&tool, &["snapshots"], &[("SECRET", "s3cr3t")], soon(5))
            .await
            .unwrap();
        assert_eq!(out.code, Some(3));
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(
            text.starts_with("snapshots s3cr3t nohome /usr/local/sbin:"),
            "{text}"
        );
        assert_eq!(out.stderr, "oops\n");
    }

    #[tokio::test]
    async fn a_program_can_be_told_its_name() {
        // A shell with `-c` and nothing after names itself `$0`.
        let sh = Path::new("/bin/sh");
        let out = run_named(
            sh,
            Some("veeamconfig"),
            &["-c", "echo \"$0\""],
            &[],
            soon(5),
        )
        .await
        .unwrap();
        assert_eq!(String::from_utf8(out.stdout).unwrap(), "veeamconfig\n");
        let out = run(sh, &["-c", "echo \"$0\""], &[], soon(5)).await.unwrap();
        assert_eq!(String::from_utf8(out.stdout).unwrap(), "/bin/sh\n");
    }

    #[tokio::test]
    async fn a_program_that_hangs_times_out() {
        let dir = folder();
        let tool = install(dir.path(), "#!/bin/sh\nsleep 30\n", 0o755);
        let started = std::time::Instant::now();
        let failure = run(&tool, &[], &[], soon(1)).await.unwrap_err();
        assert_eq!(failure.reason, Reason::Timeout);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// What a program started, like restic's `ssh`, stops with it.
    #[tokio::test]
    async fn the_whole_group_stops_at_the_deadline() {
        let dir = folder();
        let pid_file = dir.path().join("child.pid");
        let body = format!(
            "#!/bin/sh\nsleep 30 &\necho $! > {}\nwait\n",
            pid_file.display()
        );
        let tool = install(dir.path(), &body, 0o755);
        let failure = run(&tool, &[], &[], soon(1)).await.unwrap_err();
        assert_eq!(failure.reason, Reason::Timeout);
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        // Gone, or a zombie waiting for whoever reaps orphans.
        let gone = || match std::fs::read_to_string(format!("/proc/{}/stat", pid.trim())) {
            Err(_) => true,
            Ok(stat) => stat
                .rsplit_once(')')
                .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')),
        };
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !gone() && std::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(gone(), "sleep {} outlived the check", pid.trim());
    }

    #[tokio::test]
    async fn too_much_output_is_refused_without_blocking() {
        let dir = folder();
        let tool = install(
            dir.path(),
            "#!/bin/sh\nhead -c 17000000 /dev/zero\nhead -c 100000 /dev/zero >&2\n",
            0o755,
        );
        let failure = run(&tool, &[], &[], soon(20)).await.unwrap_err();
        assert_eq!(failure.reason, Reason::Protocol);
        assert!(failure.error.contains("16 MiB"));
    }
}
