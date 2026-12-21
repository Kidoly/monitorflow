use std::time::{Duration, Instant};

use monitorflow_common::remote_tools::{MAX_COMMAND_LINE, MAX_PROCESSES};

use super::*;

fn raw(pid: u32, started_at_ms: i64, cpu_ticks: u64) -> Raw {
    Raw {
        pid,
        parent_pid: 1,
        name: format!("p{pid}"),
        user: "root".into(),
        memory_bytes: u64::from(pid),
        command_line: format!("/usr/bin/p{pid} --flag"),
        started_at_ms,
        cpu_ticks,
    }
}

fn snapshot(processes: Vec<Raw>) -> Snapshot {
    Snapshot {
        processes,
        ticks_per_second: 100,
        processors: 4,
        memory_total_bytes: 8 << 30,
        hidden: false,
        account: "monitorflow".into(),
    }
}

#[test]
fn the_processor_is_a_share_of_every_processor_since_the_previous_list() {
    let start = Instant::now();
    let before = Previous::of(
        &snapshot(vec![
            raw(10, 1_000, 100),
            raw(11, 2_000, 50),
            raw(12, 3_000, 0),
        ]),
        start,
    );
    // Two seconds on four processors: 800 ticks in all.
    let now = snapshot(vec![
        // 400 ticks more: half the machine.
        raw(10, 1_000, 500),
        // Its ID now names another process, started later: counted from 0.
        raw(11, 9_000, 80),
        // Idle.
        raw(12, 3_000, 0),
    ]);
    let list = measure(&before, &now, start + Duration::from_secs(2));
    let shares: Vec<(u32, f32)> = list
        .processes
        .iter()
        .map(|p| (p.pid, p.cpu_percent))
        .collect();
    assert_eq!(shares, [(10, 50.0), (11, 10.0), (12, 0.0)]);
    assert_eq!(list.processors, 4);
    assert_eq!(list.account, "monitorflow");
    assert!(!list.truncated);
}

#[test]
fn lists_keep_the_busiest_and_cut_command_lines() {
    let start = Instant::now();
    let many: Vec<Raw> = (0..MAX_PROCESSES as u32 + 3)
        .map(|pid| Raw {
            command_line: "é".repeat(MAX_COMMAND_LINE),
            ..raw(pid, 0, u64::from(pid))
        })
        .collect();
    let list = measure(
        &Previous::of(&snapshot(Vec::new()), start),
        &snapshot(many),
        start + Duration::from_secs(1),
    );
    assert!(list.truncated);
    assert_eq!(list.processes.len(), MAX_PROCESSES);
    // The three least busy are left out.
    assert!(list.processes.iter().all(|p| p.pid >= 3));
    assert!(list.processes[0].command_line.len() <= MAX_COMMAND_LINE);
    assert_eq!(cut("abc", 2), "ab");
    assert_eq!(cut("é", 1), "");
}

#[test]
fn the_first_list_measures_over_a_second_then_against_the_last() {
    let lister = Lister::default();
    let ticks = std::sync::atomic::AtomicU64::new(0);
    let read = || {
        let now = ticks.fetch_add(100, std::sync::atomic::Ordering::SeqCst);
        Ok(snapshot(vec![raw(7, 0, now)]))
    };
    let started = Instant::now();
    let first = lister.list(read).unwrap();
    assert!(started.elapsed() >= FIRST_MEASURE);
    assert!(first.processes[0].cpu_percent > 0.0);
    // The next one does not wait.
    let started = Instant::now();
    lister.list(read).unwrap();
    assert!(started.elapsed() < FIRST_MEASURE);
}

#[cfg(target_os = "linux")]
mod proc {
    use super::super::linux::*;

    #[test]
    fn stat_lines_with_spaces_and_parentheses_in_the_name() {
        let line = "1234 (my (odd) prog) S 1 1234 1234 0 -1 4194560 100 0 0 0 \
                    250 50 0 0 20 0 3 0 4200 123456789 2048 18446744073709551615";
        let (name, stat) = parse_stat(line).unwrap();
        assert_eq!(name, "my (odd) prog");
        assert_eq!(
            stat,
            Stat {
                state: 'S',
                parent_pid: 1,
                cpu_ticks: 300,
                start_ticks: 4200,
                rss_pages: 2048,
            }
        );
        assert_eq!(parse_stat("1234 (truncated"), None);
    }

    #[test]
    fn boot_time_processors_memory_and_hidden_processes() {
        let stat = "cpu  1 2 3\ncpu0 1 2 3\ncpu1 1 2 3\nintr 5\nbtime 1700000000\n";
        assert_eq!(parse_proc_stat(stat), (1_700_000_000, 2));
        assert_eq!(started_at_ms(1_700_000_000, 4250, 100), 1_700_000_042_500);
        assert_eq!(
            parse_mem_total("MemTotal:       16384 kB\nMemFree: 1 kB\n"),
            16 << 20
        );
        assert!(hides_pids(
            "proc /proc proc rw,nosuid,hidepid=invisible 0 0\n"
        ));
        assert!(!hides_pids("proc /proc proc rw,nosuid 0 0\n"));
        assert_eq!(
            command_line(b"/usr/bin/nginx\0-g\0daemon off;\0"),
            "/usr/bin/nginx -g daemon off;"
        );
        assert_eq!(command_line(b""), "");
    }

    #[test]
    fn this_process_is_listed_with_its_command_line() {
        let snapshot = snapshot(std::path::Path::new("/proc")).unwrap();
        let me = snapshot
            .processes
            .iter()
            .find(|p| p.pid == std::process::id())
            .expect("this process");
        assert!(!me.command_line.is_empty());
        assert!(me.memory_bytes > 0);
        let now = monitorflow_common::time::Timestamp::now().as_millisecond();
        assert!(me.started_at_ms > now - 24 * 3600 * 1000 && me.started_at_ms <= now + 2_000);
        assert!(snapshot.processors > 0 && snapshot.memory_total_bytes > 0);
        // No kernel threads.
        assert!(snapshot
            .processes
            .iter()
            .all(|p| p.pid != 2 && p.parent_pid != 2));
    }
}
#[cfg(windows)]
mod nt {
    #[test]
    fn this_process_is_listed_with_its_command_line() {
        let snapshot = super::super::windows::snapshot().unwrap();
        let me = snapshot
            .processes
            .iter()
            .find(|p| p.pid == std::process::id())
            .expect("this process");
        assert!(!me.command_line.is_empty(), "{me:?}");
        assert!(!me.user.is_empty(), "{me:?}");
        assert!(me.name.to_lowercase().ends_with(".exe"), "{me:?}");
        assert!(snapshot.processes.iter().any(|p| p.pid == 4));
        assert!(snapshot.processors > 0 && snapshot.memory_total_bytes > 0);
        let now = monitorflow_common::time::Timestamp::now().as_millisecond();
        assert!(me.started_at_ms > now - 24 * 3600 * 1000 && me.started_at_ms <= now + 2_000);
    }

    #[test]
    fn file_times_become_unix_milliseconds() {
        use super::super::windows::unix_ms;
        assert_eq!(unix_ms(116_444_736_000_000_000), 0);
        assert_eq!(unix_ms(116_444_736_000_000_000 + 15_000_000), 1_500);
    }
}

fn code_of(answer: &monitorflow_common::proto::v1::ToolAnswer) -> &str {
    use monitorflow_common::proto::v1::tool_answer::Body;
    match &answer.body {
        Some(Body::Error(error)) => &error.code,
        Some(Body::Changed(_)) => "changed",
        _ => "other",
    }
}

fn child(pid: u32, parent_pid: u32, started_at_ms: i64) -> Raw {
    Raw {
        parent_pid,
        ..raw(pid, started_at_ms, 0)
    }
}

#[test]
fn a_tree_holds_what_its_root_started_after_it() {
    use monitorflow_common::remote_tools::code;
    let processes = [
        child(10, 1, 1_000),
        child(13, 10, 2_000),
        child(14, 10, 2_000),
        child(15, 13, 3_000),
        // Its parent's ID is 10, but it started before 10: its parent
        // was another process that had that ID.
        child(16, 10, 500),
        child(17, 1, 1_000),
    ];
    let pids: Vec<u32> = tree(&processes, 10, 1_000)
        .unwrap()
        .iter()
        .map(|p| p.pid)
        .collect();
    assert_eq!(pids, [10, 13, 14, 15]);
    assert_eq!(
        code_of(&tree(&processes, 10, 999).unwrap_err()),
        code::CHANGED
    );
    assert_eq!(
        code_of(&tree(&processes, 99, 0).unwrap_err()),
        code::NOT_FOUND
    );
}

#[cfg(target_os = "linux")]
mod end {
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use super::code_of;

    use monitorflow_common::proto::v1::{tool_answer, ProcessEnd};
    use monitorflow_common::remote_tools::code;

    use super::super::end_linux::{end_at, protected_unit};
    use super::super::linux::snapshot;
    use super::super::tree;

    #[test]
    fn units_of_the_agent_and_the_firewall_are_protected() {
        let agent = "0::/system.slice/monitorflow-agent.service\n";
        assert_eq!(protected_unit(agent), Some("monitorflow-agent.service"));
        let v1 = "12:pids:/system.slice/ufw.service\n1:name=systemd:/system.slice/ufw.service\n";
        assert_eq!(protected_unit(v1), Some("ufw.service"));
        assert_eq!(protected_unit("0::/system.slice/nginx.service\n"), None);
        assert_eq!(
            protected_unit("0::/user.slice/user-1000.slice/session-2.scope\n"),
            None
        );
    }

    #[test]
    fn a_process_and_what_it_started_end_together() {
        let mut sh = Command::new("sh")
            .args(["-c", "sleep 60 & sleep 60 & wait"])
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let pid = sh.id();
        let root = Path::new("/proc");
        let deadline = Instant::now() + Duration::from_secs(10);
        // Once both sleeps run.
        let started_at_ms = loop {
            let snapshot = snapshot(root).unwrap();
            let me = snapshot.processes.iter().find(|p| p.pid == pid).unwrap();
            if tree(&snapshot.processes, pid, me.started_at_ms)
                .unwrap()
                .len()
                == 3
            {
                break me.started_at_ms;
            }
            assert!(Instant::now() < deadline, "the sleeps did not start");
            std::thread::sleep(Duration::from_millis(20));
        };
        // Another start: not the process listed.
        let other = ProcessEnd {
            pid,
            started_at_ms: started_at_ms - 10_000,
        };
        assert_eq!(code_of(&end_at(root, &other)), code::CHANGED);
        let ended = end_at(root, &ProcessEnd { pid, started_at_ms });
        let Some(tool_answer::Body::Changed(done)) = &ended.body else {
            panic!("{ended:?}")
        };
        assert_eq!(done.count, 3);
        assert_eq!(done.name, "sh");
        assert_eq!(
            done.message,
            format!("Ended sh ({pid}) and 2 processes it started")
        );
        assert!(!sh.wait().unwrap().success());
        let init = ProcessEnd {
            pid: 1,
            started_at_ms: 0,
        };
        assert_eq!(code_of(&end_at(root, &init)), code::PROTECTED);
        let gone = ProcessEnd {
            pid: u32::MAX - 1,
            started_at_ms: 0,
        };
        assert_eq!(code_of(&end_at(root, &gone)), code::NOT_FOUND);
    }
}

#[cfg(windows)]
mod nt_end {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use monitorflow_common::proto::v1::{tool_answer, ProcessEnd};
    use monitorflow_common::remote_tools::code;

    use super::super::end_windows::end;
    use super::super::tree;
    use super::super::windows::snapshot;
    use super::code_of;

    #[test]
    fn a_process_and_what_it_started_end_together() {
        // cmd starts a ping that runs for a minute.
        let mut cmd = Command::new("cmd")
            .args(["/C", "ping -n 60 127.0.0.1 >NUL"])
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let pid = cmd.id();
        let deadline = Instant::now() + Duration::from_secs(10);
        let started_at_ms = loop {
            let snapshot = snapshot().unwrap();
            let me = snapshot.processes.iter().find(|p| p.pid == pid).unwrap();
            if tree(&snapshot.processes, pid, me.started_at_ms)
                .unwrap()
                .len()
                >= 2
            {
                break me.started_at_ms;
            }
            assert!(Instant::now() < deadline, "ping did not start");
            std::thread::sleep(Duration::from_millis(20));
        };
        let other = ProcessEnd {
            pid,
            started_at_ms: started_at_ms - 10_000,
        };
        assert_eq!(code_of(&end(&other)), code::CHANGED);
        let ended = end(&ProcessEnd { pid, started_at_ms });
        let Some(tool_answer::Body::Changed(done)) = &ended.body else {
            panic!("{ended:?}")
        };
        assert!(done.count >= 2, "{done:?}");
        assert_eq!(done.name.to_lowercase(), "cmd.exe");
        assert!(!cmd.wait().unwrap().success());
        // System, and the first critical process of Windows.
        let system = ProcessEnd {
            pid: 4,
            started_at_ms: 0,
        };
        assert_eq!(code_of(&end(&system)), code::PROTECTED);
        let snapshot = snapshot().unwrap();
        let smss = snapshot
            .processes
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case("smss.exe"))
            .unwrap();
        let smss = ProcessEnd {
            pid: smss.pid,
            started_at_ms: smss.started_at_ms,
        };
        assert_eq!(code_of(&end(&smss)), code::PROTECTED);
    }
}
