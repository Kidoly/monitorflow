//! Ending a process and what it started, as root (ADR-0241): the
//! `remote-change` helper's side of `process_change` on Linux.
//!
//! The process must still be the one the list showed (same ID, same
//! start), and its tree is [`tree`]. Nothing ends if one of them is
//! protected: the first processes of the system, kernel threads, and
//! what runs in the agent's unit or a protected service's
//! ([`monitorflow_common::remote_tools::protected`]). Each gets
//! `SIGTERM` through a pidfd opened while it was checked, so an ID used
//! again is never signalled; those left after 5 seconds get `SIGKILL`.

use std::fs;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::time::{Duration, Instant};

use monitorflow_common::proto::v1::{ProcessEnd, ToolAnswer};
use monitorflow_common::remote_tools::{code, error, protected};
use rustix::process::{Pid, PidfdFlags, Signal};

use super::linux::{parse_stat, snapshot};
use super::{ended, tree};

/// How long processes have to end after `SIGTERM`.
const GRACE: Duration = Duration::from_secs(5);
/// How long they have after `SIGKILL`.
const KILLED: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(100);

/// The protected unit `/proc/<pid>/cgroup` puts a process in, if any.
pub fn protected_unit(cgroup: &str) -> Option<&str> {
    cgroup
        .lines()
        .filter_map(|line| line.rsplit_once(':').map(|(_, path)| path))
        .flat_map(|path| path.split('/'))
        .find(|unit| protected::linux_service(unit))
}

/// Whether process `pid`, started `start_ticks` after boot, still runs:
/// a zombie has ended.
fn alive(root: &Path, pid: u32, start_ticks: u64) -> bool {
    let Ok(text) = fs::read_to_string(root.join(pid.to_string()).join("stat")) else {
        return false;
    };
    parse_stat(&text).is_some_and(|(_, stat)| {
        stat.start_ticks == start_ticks && !matches!(stat.state, 'Z' | 'X')
    })
}

/// One process of the tree, held by a pidfd once checked.
struct Held {
    pid: u32,
    start_ticks: u64,
    fd: Option<OwnedFd>,
}

impl Held {
    fn signal(&self, signal: Signal) {
        let sent = match &self.fd {
            Some(fd) => rustix::process::pidfd_send_signal(fd, signal),
            // Kernels before 5.3: by ID, checked just before.
            None => match Pid::from_raw(self.pid as i32) {
                Some(pid) => rustix::process::kill_process(pid, signal),
                None => Ok(()),
            },
        };
        if let Err(e) = sent {
            tracing::debug!(pid = self.pid, %e, "cannot signal a process");
        }
    }
}

/// Ends the process `request` names and what it started, under `root`
/// (`/proc`), as root.
pub fn end_at(root: &Path, request: &ProcessEnd) -> ToolAnswer {
    let pid = request.pid;
    if protected::process_id(pid, false) {
        return error(
            code::PROTECTED,
            format!("process {pid} cannot be ended: the system needs it"),
        );
    }
    let snapshot = match snapshot(root) {
        Ok(snapshot) => snapshot,
        Err(e) => return error(code::FAILED, format!("cannot read the processes: {e}")),
    };
    let tree = match tree(&snapshot.processes, pid, request.started_at_ms) {
        Ok(tree) => tree,
        // A kernel thread is left out of the list but has a directory.
        Err(_)
            if root.join(pid.to_string()).exists()
                && !snapshot.processes.iter().any(|p| p.pid == pid) =>
        {
            return error(
                code::PROTECTED,
                format!("process {pid} is a kernel thread and cannot be ended"),
            )
        }
        Err(refused) => return refused,
    };
    let mut held = Vec::with_capacity(tree.len());
    for process in &tree {
        let dir = root.join(process.pid.to_string());
        let cgroup = fs::read_to_string(dir.join("cgroup")).unwrap_or_default();
        if let Some(unit) = protected_unit(&cgroup) {
            return error(
                code::PROTECTED,
                format!(
                    "{} ({}) runs in {unit}, which must keep running; nothing was ended",
                    process.name, process.pid
                ),
            );
        }
        let Some(start_ticks) = fs::read_to_string(dir.join("stat"))
            .ok()
            .and_then(|text| parse_stat(&text))
            .map(|(_, stat)| stat.start_ticks)
        else {
            continue;
        };
        let fd = Pid::from_raw(process.pid as i32)
            .and_then(|p| rustix::process::pidfd_open(p, PidfdFlags::empty()).ok());
        // Opened, the pidfd names this process for good, if it is still
        // the one checked.
        if alive(root, process.pid, start_ticks) {
            held.push(Held {
                pid: process.pid,
                start_ticks,
                fd,
            });
        }
    }
    let all: Vec<&Held> = held.iter().collect();
    for process in &all {
        process.signal(Signal::TERM);
    }
    let left = wait(root, &all, GRACE);
    for process in &left {
        process.signal(Signal::KILL);
    }
    let still = wait(root, &left, KILLED).len();
    let first = tree[0];
    if still > 0 {
        return error(
            code::FAILED,
            format!(
                "{still} of the {} processes of {} ({}) still run after SIGKILL",
                tree.len(),
                first.name,
                first.pid
            ),
        );
    }
    ended(&tree)
}

/// Waits at most `limit` for `processes` to end; returns those left.
fn wait<'a>(root: &Path, processes: &[&'a Held], limit: Duration) -> Vec<&'a Held> {
    let until = Instant::now() + limit;
    loop {
        let left: Vec<&Held> = processes
            .iter()
            .copied()
            .filter(|p| alive(root, p.pid, p.start_ticks))
            .collect();
        if left.is_empty() || Instant::now() >= until {
            return left;
        }
        std::thread::sleep(POLL);
    }
}
