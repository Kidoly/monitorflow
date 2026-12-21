//! The Processes tab's list (ADR-0241), read as the agent's account:
//! `/proc` on Linux ([`linux`]), `NtQuerySystemInformation` on Windows
//! ([`windows`]).
//!
//! Each process's processor is the share of all the machine's
//! processors it used since the session's previous list, as Task Manager
//! counts it; the first list of a session measures over one second.

#[cfg(target_os = "linux")]
pub mod end_linux;
#[cfg(windows)]
pub mod end_windows;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(test)]
mod tests;
#[cfg(windows)]
pub mod windows;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use monitorflow_common::proto::v1::{
    tool_answer, ProcessInfo, ProcessList, ToolAnswer, ToolChanged,
};
use monitorflow_common::remote_tools::{code, error, MAX_COMMAND_LINE, MAX_PROCESSES};

/// How long the first list of a session measures.
const FIRST_MEASURE: Duration = Duration::from_secs(1);

/// One process as the system gives it, before its processor share.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Raw {
    pub pid: u32,
    pub parent_pid: u32,
    pub name: String,
    /// Empty where the agent's account may not see it.
    pub user: String,
    pub memory_bytes: u64,
    pub command_line: String,
    pub started_at_ms: i64,
    /// Processor time so far, in [`Snapshot::ticks_per_second`].
    pub cpu_ticks: u64,
}

/// Every process at one moment, and what the machine has.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub processes: Vec<Raw>,
    pub ticks_per_second: u64,
    pub processors: u32,
    pub memory_total_bytes: u64,
    /// Linux: `/proc` hides other accounts' processes (`hidepid`).
    pub hidden: bool,
    pub account: String,
}

/// What the previous list of a session saw: each process's processor
/// time, by process ID and start.
#[derive(Debug, Clone)]
pub struct Previous {
    at: Instant,
    ticks: HashMap<(u32, i64), u64>,
}

impl Previous {
    fn of(snapshot: &Snapshot, at: Instant) -> Self {
        Previous {
            at,
            ticks: snapshot
                .processes
                .iter()
                .map(|p| ((p.pid, p.started_at_ms), p.cpu_ticks))
                .collect(),
        }
    }
}

/// A session's processes: what its previous list saw.
#[derive(Debug, Default)]
pub struct Lister {
    previous: Mutex<Option<Previous>>,
}

impl Lister {
    /// The list now, from `read`, measured against the previous one or,
    /// the first time, against one taken [`FIRST_MEASURE`] before.
    pub fn list(
        &self,
        read: impl Fn() -> std::io::Result<Snapshot>,
    ) -> std::io::Result<ProcessList> {
        let mut previous = self
            .previous
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if previous.is_none() {
            let first = read()?;
            *previous = Some(Previous::of(&first, Instant::now()));
            std::thread::sleep(FIRST_MEASURE);
        }
        let now = read()?;
        let at = Instant::now();
        let list = measure(previous.as_ref().expect("set above"), &now, at);
        *previous = Some(Previous::of(&now, at));
        Ok(list)
    }
}

/// The list of `now`, each process's processor share since `previous`,
/// the busiest first, at most [`MAX_PROCESSES`].
pub fn measure(previous: &Previous, now: &Snapshot, at: Instant) -> ProcessList {
    let elapsed = at.duration_since(previous.at).as_secs_f64();
    let capacity = elapsed * now.ticks_per_second as f64 * now.processors.max(1) as f64;
    let mut processes: Vec<ProcessInfo> = now
        .processes
        .iter()
        .map(|p| {
            let before = previous
                .ticks
                .get(&(p.pid, p.started_at_ms))
                .copied()
                .unwrap_or(0);
            let used = p.cpu_ticks.saturating_sub(before) as f64;
            let cpu_percent = if capacity > 0.0 {
                (used / capacity * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };
            ProcessInfo {
                pid: p.pid,
                parent_pid: p.parent_pid,
                name: p.name.clone(),
                user: p.user.clone(),
                cpu_percent: cpu_percent as f32,
                memory_bytes: p.memory_bytes,
                command_line: cut(&p.command_line, MAX_COMMAND_LINE),
                started_at_ms: p.started_at_ms,
            }
        })
        .collect();
    processes.sort_by(|a, b| {
        b.cpu_percent
            .total_cmp(&a.cpu_percent)
            .then(b.memory_bytes.cmp(&a.memory_bytes))
            .then(a.pid.cmp(&b.pid))
    });
    let truncated = processes.len() > MAX_PROCESSES;
    processes.truncate(MAX_PROCESSES);
    ProcessList {
        processes,
        truncated,
        processors: now.processors,
        memory_total_bytes: now.memory_total_bytes,
        hidden: now.hidden,
        account: now.account.clone(),
    }
}

/// The process `pid` started at `started_at_ms` and every process it
/// started, from `processes`, the root first: each process whose parent
/// is in the tree and that started after that parent (an older one had
/// another parent with the same ID).
pub fn tree(processes: &[Raw], pid: u32, started_at_ms: i64) -> Result<Vec<&Raw>, ToolAnswer> {
    let root = processes.iter().find(|p| p.pid == pid).ok_or_else(|| {
        error(
            code::NOT_FOUND,
            format!("process {pid} is not running any more"),
        )
    })?;
    if root.started_at_ms != started_at_ms {
        return Err(error(
            code::CHANGED,
            format!(
                "process {pid} is now {}, not the process listed; read the list again",
                root.name
            ),
        ));
    }
    let mut tree = vec![root];
    let mut next = 0;
    while let Some(parent) = tree.get(next).copied() {
        next += 1;
        let children: Vec<&Raw> = processes
            .iter()
            .filter(|p| {
                p.parent_pid == parent.pid
                    && p.pid != parent.pid
                    && p.started_at_ms >= parent.started_at_ms
                    && !tree.iter().any(|t| t.pid == p.pid)
            })
            .collect();
        tree.extend(children);
    }
    Ok(tree)
}

/// The answer once every process of `tree` ended.
pub fn ended(tree: &[&Raw]) -> ToolAnswer {
    let first = tree[0];
    let message = match tree.len() {
        1 => format!("Ended {} ({})", first.name, first.pid),
        2 => format!(
            "Ended {} ({}) and 1 process it started",
            first.name, first.pid
        ),
        n => format!(
            "Ended {} ({}) and {} processes it started",
            first.name,
            first.pid,
            n - 1
        ),
    };
    ToolAnswer {
        body: Some(tool_answer::Body::Changed(Box::new(ToolChanged {
            message,
            count: tree.len() as u32,
            name: first.name.clone(),
            user: first.user.clone(),
            ..ToolChanged::default()
        }))),
    }
}

/// `text` cut to at most `max` bytes, on a character's boundary.
pub fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// This system's processes now.
pub fn snapshot() -> std::io::Result<Snapshot> {
    #[cfg(target_os = "linux")]
    return linux::snapshot(std::path::Path::new("/proc"));
    #[cfg(windows)]
    return windows::snapshot();
    #[cfg(not(any(target_os = "linux", windows)))]
    Err(std::io::Error::other(
        "processes are listed on Linux and Windows only",
    ))
}
