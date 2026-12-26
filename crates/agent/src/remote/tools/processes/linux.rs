//! Processes from `/proc`, as the agent's user sees them. Kernel threads
//! (`kthreadd` and its children) are left out: nothing in the tab can
//! act on them.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use monitorflow_common::remote_tools::{full_name, MAX_COMMAND_LINE};

use super::{cut, Raw, Snapshot};
use crate::remote::files::ops::account::{self, Names};

/// The process ID of `kthreadd`, parent of every kernel thread.
const KTHREADD: u32 = 2;

/// What `/proc/<pid>/stat` says, the parts the tab needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stat {
    /// `R`, `S`, `Z` (ended, not yet reaped)...
    pub state: char,
    pub parent_pid: u32,
    /// User and system time, in clock ticks.
    pub cpu_ticks: u64,
    /// Since boot, in clock ticks.
    pub start_ticks: u64,
    /// Resident pages.
    pub rss_pages: u64,
}

/// `/proc/<pid>/stat`: the command name in parentheses, which may hold
/// spaces and parentheses itself, then the fields.
pub fn parse_stat(text: &str) -> Option<(String, Stat)> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let name = text.get(open + 1..close)?.to_owned();
    let fields: Vec<&str> = text.get(close + 1..)?.split_whitespace().collect();
    // Fields counted from the state, the third field of the line.
    let field = |n: usize| fields.get(n - 3)?.parse::<u64>().ok();
    Some((
        name,
        Stat {
            state: fields.first()?.chars().next()?,
            parent_pid: u32::try_from(field(4)?).ok()?,
            cpu_ticks: field(14)?.saturating_add(field(15)?),
            start_ticks: field(22)?,
            rss_pages: field(24)?,
        },
    ))
}

/// `btime` of `/proc/stat`, in seconds since the epoch, and how many
/// processors it lists.
pub fn parse_proc_stat(text: &str) -> (i64, u32) {
    let mut boot = 0;
    let mut processors = 0;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("btime ") {
            boot = value.trim().parse().unwrap_or(0);
        } else if line.starts_with("cpu") && line.as_bytes().get(3).is_some_and(u8::is_ascii_digit)
        {
            processors += 1;
        }
    }
    (boot, processors)
}

/// `MemTotal` of `/proc/meminfo`, in bytes.
pub fn parse_mem_total(text: &str) -> u64 {
    text.lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        .map_or(0, |kib| kib * 1024)
}

/// Whether `/proc` is mounted with `hidepid`, from `/proc/self/mounts`.
pub fn hides_pids(mounts: &str) -> bool {
    mounts.lines().any(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        fields.get(1) == Some(&"/proc")
            && fields.get(3).is_some_and(|options| {
                options.split(',').any(|o| {
                    matches!(
                        o,
                        "hidepid=1" | "hidepid=2" | "hidepid=invisible" | "hidepid=noaccess"
                    )
                })
            })
    })
}

/// A command line from `/proc/<pid>/cmdline`: its arguments, NUL
/// separated, joined by spaces, cut at [`MAX_COMMAND_LINE`].
pub fn command_line(bytes: &[u8]) -> String {
    let bytes = &bytes[..bytes.len().min(MAX_COMMAND_LINE * 2)];
    let text = String::from_utf8_lossy(bytes);
    cut(
        text.trim_end_matches('\0').replace('\0', " ").trim(),
        MAX_COMMAND_LINE,
    )
}

/// Every process under `root` (`/proc`) now.
pub fn snapshot(root: &Path) -> io::Result<Snapshot> {
    let (boot, processors) = parse_proc_stat(&fs::read_to_string(root.join("stat"))?);
    let ticks_per_second = rustix::param::clock_ticks_per_second().max(1);
    let page = rustix::param::page_size() as u64;
    let names = Names::load();
    let mut processes = Vec::new();
    for entry in fs::read_dir(root)?.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        // A process may end while it is read: it is left out.
        let dir = entry.path();
        let Ok(text) = fs::read_to_string(dir.join("stat")) else {
            continue;
        };
        let Some((name, stat)) = parse_stat(&text) else {
            continue;
        };
        if pid == KTHREADD || stat.parent_pid == KTHREADD {
            continue;
        }
        let user = fs::metadata(&dir)
            .map(|m| names.user(m.uid()))
            .unwrap_or_default();
        let command_line = fs::read(dir.join("cmdline"))
            .map(|bytes| command_line(&bytes))
            .unwrap_or_default();
        processes.push(Raw {
            pid,
            parent_pid: stat.parent_pid,
            name: full_name(&name, &command_line),
            user,
            memory_bytes: stat.rss_pages.saturating_mul(page),
            command_line,
            started_at_ms: started_at_ms(boot, stat.start_ticks, ticks_per_second),
            cpu_ticks: stat.cpu_ticks,
        });
    }
    let read = |name: &str| fs::read_to_string(root.join(name)).unwrap_or_default();
    Ok(Snapshot {
        processes,
        ticks_per_second,
        processors,
        memory_total_bytes: parse_mem_total(&read("meminfo")),
        hidden: hides_pids(&read("self/mounts")),
        account: account::current().name,
    })
}

/// When a process started, in Unix milliseconds, from the boot time and
/// its start in clock ticks.
pub fn started_at_ms(boot_seconds: i64, start_ticks: u64, ticks_per_second: u64) -> i64 {
    let since_boot = start_ticks.saturating_mul(1000) / ticks_per_second.max(1);
    boot_seconds * 1000 + since_boot as i64
}
