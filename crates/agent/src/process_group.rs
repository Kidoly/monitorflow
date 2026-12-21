//! Process groups of the commands the agent runs on Unix: a command that
//! leads its own group can be ended with everything it started, also when
//! the future waiting for it is dropped.

use rustix::process::{kill_process_group, Pid, Signal};

/// Sends `signal` to the group led by the process `pid`. The group may be
/// gone already, which is not an error here.
pub(crate) fn signal_group(pid: u32, signal: Signal) {
    if let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
        let _ = kill_process_group(pid, signal);
    }
}

/// Kills the group of a child started with `process_group(0)` when it
/// drops, unless [`Self::disarm`] ran: the child was then waited for, and
/// its pid may belong to another process already.
#[derive(Debug)]
pub(crate) struct KillGroup(Option<u32>);

impl KillGroup {
    /// Guards the group led by `pid`, as `Child::id` gives it: `None` once
    /// the child was reaped, which guards nothing.
    pub(crate) fn new(pid: Option<u32>) -> Self {
        Self(pid)
    }

    pub(crate) fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for KillGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.0.take() {
            signal_group(pid, Signal::KILL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    /// Whether the process `pid` still runs (not a zombie we never reap).
    fn alive(pid: i32) -> bool {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => !stat.contains(") Z"),
            Err(_) => false,
        }
    }

    fn pid_of(path: &std::path::Path) -> i32 {
        for _ in 0..100 {
            if let Ok(text) = std::fs::read_to_string(path) {
                if let Ok(pid) = text.trim().parse() {
                    return pid;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("the grandchild never wrote its pid");
    }

    #[test]
    fn dropping_the_guard_kills_what_the_child_started() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pid");
        let mut child = Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("sleep 60 & echo $! > {}; wait", file.display()))
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let grandchild = pid_of(&file);
        assert!(alive(grandchild));
        drop(KillGroup::new(Some(child.id())));
        child.wait().unwrap();
        for _ in 0..100 {
            if !alive(grandchild) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("the grandchild survived its group");
    }

    #[test]
    fn a_disarmed_guard_leaves_the_group_alone() {
        let mut child = Command::new("/bin/sh")
            .arg("-c")
            .arg("sleep 60")
            .process_group(0)
            .spawn()
            .unwrap();
        let mut guard = KillGroup::new(Some(child.id()));
        guard.disarm();
        drop(guard);
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(child.try_wait().unwrap().is_none());
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
