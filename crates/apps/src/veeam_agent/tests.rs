use super::*;
use crate::backup;

// What Veeam Agent for Linux 6.3.2.1501 printed, with `TZ=UTC`, for a
// file-level job that succeeded, failed without its folder, was stopped
// while it ran (which ends as `Failed`), then succeeded again.
const JOBS: &str = include_str!("jobs.txt");
const SESSIONS: &str = include_str!("sessions.txt");
const RUNNING: &str = include_str!("sessions-running.txt");
const FIRST: &str = include_str!("info-fded4ab7.txt");
const FAILED: &str = include_str!("info-c73f97ae.txt");
const STOPPED: &str = include_str!("info-0efe31bb.txt");
const LAST: &str = include_str!("info-1fe45fc3.txt");

/// The job list of Veeam's user guide, three jobs of each type.
const GUIDE_JOBS: &str = "\
Name                 ID                                      Type         Repository
SystemBackup         {2495911e-58db-4452-b4d1-f53dcfbc600e}  All System   Repository_1
DocumentsBackup      {bcf821e6-b35f-4d57-b1c3-d3a477605cb9}  FileLevel    Repository_1
HomePartitionBackup  {2aaa8c71-2434-4f12-a168-3d8e225fa416}  VolumeLevel  Repository_2
";

fn details() -> BTreeMap<String, Detail> {
    [FIRST, FAILED, STOPPED, LAST]
        .iter()
        .map(|text| {
            let id = text
                .lines()
                .find_map(|l| l.trim().strip_prefix("ID: "))
                .unwrap()
                .to_owned();
            (id, parse_detail(text))
        })
        .collect()
}

const MB: f64 = 1024.0 * 1024.0;

#[test]
fn job_lists_are_read() {
    let jobs = parse_jobs(JOBS).unwrap();
    assert_eq!(
        jobs,
        [JobRow {
            name: "DocumentsBackup".into(),
            kind: "FileLevel".into(),
            repository: "Repository_1".into(),
        }]
    );
    let guide = parse_jobs(GUIDE_JOBS).unwrap();
    let kinds: Vec<&str> = guide.iter().map(|j| j.kind.as_str()).collect();
    assert_eq!(kinds, ["All System", "FileLevel", "VolumeLevel"]);
    assert_eq!(guide[2].repository, "Repository_2");
    assert!(parse_jobs("").unwrap().is_empty());
}

#[test]
fn session_lists_are_read() {
    let sessions = parse_sessions(SESSIONS).unwrap();
    assert_eq!(sessions.len(), 4);
    assert_eq!(
        sessions[0],
        SessionRow {
            job: "DocumentsBackup".into(),
            kind: "Backup".into(),
            id: "{fded4ab7-5a82-4cc2-bdfb-16b4b024d814}".into(),
            state: "Success".into(),
            created: "2026-12-21 19:35".into(),
            finished: Some("2026-12-21 19:35".into()),
        }
    );
    let states: Vec<&str> = sessions.iter().map(|s| s.state.as_str()).collect();
    assert_eq!(states, ["Success", "Failed", "Failed", "Success"]);
    // A session still running has no end.
    let running = parse_sessions(RUNNING).unwrap();
    assert_eq!(running[3].state, "Running");
    assert_eq!(running[3].finished, None);
    // A job name of several words.
    let spaced = SESSIONS.replace("DocumentsBackup  Backup", "My docs backup  Backup ");
    assert_eq!(parse_sessions(&spaced).unwrap()[0].job, "My docs backup");
    // No session yet, as 6.3 prints it.
    let none = "Job name    Type  ID  State  Created at  Started at  Finished at  \n\
                Total amount: 0\n";
    assert_eq!(parse_sessions(none).unwrap(), []);
    // No job, or only the header.
    assert_eq!(parse_jobs("").unwrap(), []);
    assert_eq!(parse_jobs(JOBS.lines().next().unwrap()).unwrap(), []);
}

#[test]
fn tables_it_does_not_know_are_refused() {
    let protocol = |result: Result<Vec<SessionRow>, Failure>| {
        let failure = result.unwrap_err();
        assert_eq!(failure.reason, Reason::Protocol, "{}", failure.error);
        failure.error
    };
    let renamed = SESSIONS.replacen("State", "Status", 1);
    assert!(protocol(parse_sessions(&renamed)).contains("does not know"));
    let miscounted = SESSIONS.replace("Total amount: 4", "Total amount: 5");
    assert!(protocol(parse_sessions(&miscounted)).contains("counted 5"));
    let untotalled = SESSIONS.replace("Total amount: 4", "");
    protocol(parse_sessions(&untotalled));
    let without_id = SESSIONS.replace("{c73f97ae-9cb3-464d-9158-dc55c66eb479}", "c73f97ae");
    protocol(parse_sessions(&without_id));
    protocol(parse_sessions(""));
    let job = parse_jobs(&JOBS.replace("Repository", "Target")).unwrap_err();
    assert_eq!(job.reason, Reason::Protocol);
}

#[test]
fn details_give_seconds_and_sizes() {
    let last = parse_detail(LAST);
    assert_eq!(last.start, seconds("2026-12-21 19:38:56"));
    assert_eq!(last.end.unwrap() - last.start.unwrap(), 15.0);
    assert_eq!(last.transferred, Some(495.6 * MB));
    assert_eq!(parse_detail(FAILED).transferred, None);
    assert_eq!(seconds("2026-12-21 19:35"), Some(1_797_881_700.0));
    assert_eq!(seconds("2026-12-21 19:35:17"), Some(1_797_881_717.0));
    assert_eq!(seconds("never"), None);
    assert_eq!(size("878.9 KB"), Some(878.9 * 1024.0));
    assert_eq!(size("2 GB"), Some(2.0 * 1024.0 * MB));
    assert_eq!(size("N/A"), None);
    assert_eq!(size("3 parsecs"), None);
}

#[test]
fn each_job_has_its_last_run_and_last_success() {
    let rows = parse_jobs(JOBS).unwrap();
    let sessions = parse_sessions(SESSIONS).unwrap();
    let details = details();
    let jobs = jobs(&rows, &sessions, &details);
    assert_eq!(jobs.len(), 1);
    let job = &jobs[0];
    assert_eq!(job.name, "DocumentsBackup");
    assert_eq!(
        job.labels,
        [
            ("type", "FileLevel".to_owned()),
            ("repository", "Repository_1".to_owned())
        ]
    );
    let last = job.last.as_ref().unwrap();
    assert_eq!(last.outcome, Outcome::Succeeded);
    assert_eq!(Some(last.ended), seconds("2026-12-21 19:39:11"));
    assert_eq!(last.duration_seconds, Some(15.0));
    let success = job.last_success.as_ref().unwrap();
    assert_eq!(success.written_bytes, Some(495.6 * MB));

    // Before the last run: the stopped one failed, after a success.
    let before = jobs_before(&rows, &sessions[..3], &details);
    let last = before.last.as_ref().unwrap();
    assert_eq!(last.outcome, Outcome::Failed);
    assert_eq!(last.duration_seconds, Some(14.0));
    assert_eq!(last.written_bytes, None);
    assert_eq!(
        last.message.as_deref(),
        Some("the session failed: `veeamconfig session log --id {0efe31bb-70ce-4480-8391-07983ffc0a71}` shows why")
    );
    let success = before.last_success.as_ref().unwrap();
    assert_eq!(success.duration_seconds, Some(13.0));
    assert_eq!(success.written_bytes, Some(232.1 * MB));

    // As samples: the job's failure, and the age of its last success.
    let now = seconds("2026-12-21 20:35:30").unwrap();
    let samples = backup::samples(&[before], now);
    let status = samples.iter().find(|s| s.sensor == "job_status").unwrap();
    assert_eq!(
        (status.instance.as_str(), status.value),
        ("DocumentsBackup", 2.0)
    );
    let age = samples
        .iter()
        .find(|s| s.sensor == "job_success_age_seconds")
        .unwrap();
    assert_eq!(age.value, 3600.0);
}

/// The one job, with only `sessions` and their sessions' details.
fn jobs_before(
    rows: &[JobRow],
    sessions: &[SessionRow],
    details: &BTreeMap<String, Detail>,
) -> Job {
    let mut out = jobs(rows, sessions, details);
    out.remove(0)
}

#[test]
fn runs_still_going_and_other_sessions_are_left_out() {
    let rows = parse_jobs(JOBS).unwrap();
    let mut sessions = parse_sessions(RUNNING).unwrap();
    // A restore of no job, and a session of a job since deleted.
    sessions.push(SessionRow {
        kind: "Restore".into(),
        job: String::new(),
        id: "{11111111-1111-1111-1111-111111111111}".into(),
        ..sessions[0].clone()
    });
    sessions.push(SessionRow {
        job: "Gone".into(),
        id: "{22222222-2222-2222-2222-222222222222}".into(),
        ..sessions[0].clone()
    });
    let jobs = jobs(&rows, &sessions, &BTreeMap::new());
    let last = jobs[0].last.as_ref().unwrap();
    // Without its details, the time of the list, to the minute.
    assert_eq!(Some(last.ended), seconds("2026-12-21 19:36"));
    assert_eq!(last.outcome, Outcome::Failed);
    assert_eq!(last.duration_seconds, None);
    assert_eq!(jobs.len(), 1);
    // A state this check does not know, of a session that ended.
    sessions[2].state = "Cancelled".into();
    let jobs = super::jobs(&rows, &sessions[..3], &BTreeMap::new());
    let message = jobs[0].last.as_ref().unwrap().message.clone().unwrap();
    assert!(
        message.starts_with("the session ended as `Cancelled`"),
        "{message}"
    );
}

#[test]
fn the_last_run_and_success_are_read_in_detail() {
    let rows = parse_jobs(JOBS).unwrap();
    let sessions = parse_sessions(SESSIONS).unwrap();
    // The last run is the last success: one session to read.
    assert_eq!(
        wanted(&rows, &sessions, 10),
        ["{1fe45fc3-2b65-4d15-b5d8-c9b20987a956}"]
    );
    assert_eq!(
        wanted(&rows, &sessions[..3], 10),
        [
            "{fded4ab7-5a82-4cc2-bdfb-16b4b024d814}",
            "{0efe31bb-70ce-4480-8391-07983ffc0a71}"
        ]
    );
    assert_eq!(wanted(&rows, &sessions[..3], 1).len(), 1);
}

#[test]
fn it_runs_on_the_agent_only_and_takes_nothing() {
    let none = BTreeMap::new();
    for place in [Place::Relay, Place::Central] {
        let Err(error) = crate::build(crate::VEEAM_AGENT, &none, place) else {
            panic!("built at {place:?}");
        };
        let error = error.to_string();
        assert!(error.contains("not a probe"), "{error}");
    }
    assert!(crate::build(crate::VEEAM_AGENT, &none, Place::Check).is_ok());
    assert_eq!(
        crate::build(crate::VEEAM_AGENT, &none, Place::Agent(None)).is_ok(),
        cfg!(unix)
    );
    let host = [("host".to_owned(), "10.0.0.5".to_owned())].into();
    assert!(crate::build(crate::VEEAM_AGENT, &host, Place::Check).is_err());
}

#[test]
fn failures_say_what_to_do() {
    let unknown = refused("job lst", Some(255), "Unknown argument: [lst].\n");
    assert_eq!(unknown.reason, Reason::Protocol);
    assert_eq!(
        unknown.error,
        "veeamconfig job lst failed (code 255): Unknown argument: [lst]."
    );
    let denied = refused("job list", Some(126), "veeamconfig: Permission denied\n");
    assert_eq!(denied.reason, Reason::Permission);
    assert!(denied.error.ends_with(DENIED), "{}", denied.error);
    let killed = refused("session list", None, "");
    assert_eq!(killed.error, "veeamconfig session list failed (a signal)");
}

#[cfg(unix)]
mod running {
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::*;

    /// A veeamconfig that answers like 6.3 with the fixtures, in UTC only,
    /// and notes each call in `calls`.
    fn fake(dir: &Path) -> PathBuf {
        std::fs::write(dir.join("jobs.txt"), JOBS).unwrap();
        std::fs::write(dir.join("sessions.txt"), SESSIONS).unwrap();
        for text in [FIRST, FAILED, STOPPED, LAST] {
            let id = text
                .lines()
                .find_map(|l| l.trim().strip_prefix("ID: "))
                .unwrap();
            std::fs::write(dir.join(format!("{id}.txt")), text).unwrap();
        }
        let path = dir.join("veeamconfig");
        let body = format!(
            "#!/bin/sh\n\
             d={}\n\
             echo \"$*\" >> $d/calls\n\
             [ \"$TZ\" = UTC ] || {{ echo \"TZ is $TZ\" >&2; exit 255; }}\n\
             case \"$*\" in\n\
             'job list') cat $d/jobs.txt ;;\n\
             'session list') cat $d/sessions.txt ;;\n\
             'session info --id '*) cat \"$d/$4.txt\" 2>/dev/null || {{ echo \"Failed to get job session by id #[$4].\" >&2; exit 255; }} ;;\n\
             *) echo \"Unknown argument: [$1].\" >&2; exit 255 ;;\n\
             esac\n",
            dir.display()
        );
        monitorflow_sensors::testing::write_executable(&path, &body, 0o755);
        path
    }

    fn folder() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }

    async fn collect(program: PathBuf) -> Vec<Sample> {
        let mut check = VeeamAgent::from_params(
            &mut Params::new(crate::VEEAM_AGENT, &BTreeMap::new()),
            Place::Agent(None),
        )
        .unwrap();
        check.program = Some(program);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        Sensor::collect(&check, deadline).await.unwrap()
    }

    fn value(samples: &[Sample], name: &str) -> Option<f64> {
        samples.iter().find(|s| s.sensor == name).map(|s| s.value)
    }

    fn calls(dir: &Path) -> Vec<String> {
        let text = std::fs::read_to_string(dir.join("calls")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    #[tokio::test]
    async fn each_job_reads_with_its_last_run_in_detail() {
        let dir = folder();
        let samples = collect(fake(dir.path())).await;
        assert_eq!(value(&samples, "up"), Some(1.0));
        assert_eq!(value(&samples, "jobs"), Some(1.0));
        let status = samples.iter().find(|s| s.sensor == "job_status").unwrap();
        assert_eq!(
            (status.instance.as_str(), status.value),
            ("DocumentsBackup", 0.0)
        );
        assert_eq!(status.labels["type"], "FileLevel");
        assert_eq!(status.labels["repository"], "Repository_1");
        assert_eq!(value(&samples, "job_duration_seconds"), Some(15.0));
        assert_eq!(value(&samples, "job_written_bytes"), Some(495.6 * MB));
        assert!(value(&samples, "job_success_age_seconds").unwrap() > 0.0);
        // The last run is the last success: one session read in detail.
        let id = "{1fe45fc3-2b65-4d15-b5d8-c9b20987a956}";
        assert_eq!(
            calls(dir.path()),
            [
                "job list",
                "session list",
                &format!("session info --id {id}")
            ]
        );
    }

    #[tokio::test]
    async fn a_session_it_cannot_read_in_detail_keeps_the_list_minutes() {
        let dir = folder();
        let program = fake(dir.path());
        std::fs::remove_file(
            dir.path()
                .join("{1fe45fc3-2b65-4d15-b5d8-c9b20987a956}.txt"),
        )
        .unwrap();
        let samples = collect(program).await;
        assert_eq!(value(&samples, "up"), Some(1.0));
        assert_eq!(value(&samples, "job_status"), Some(0.0));
        assert_eq!(value(&samples, "job_duration_seconds"), None);
        assert_eq!(value(&samples, "job_written_bytes"), None);
    }

    #[tokio::test]
    async fn no_job_is_no_job_and_no_session_read() {
        let dir = folder();
        let program = fake(dir.path());
        std::fs::write(dir.path().join("jobs.txt"), "").unwrap();
        let samples = collect(program).await;
        assert_eq!(value(&samples, "up"), Some(1.0));
        assert_eq!(value(&samples, "jobs"), Some(0.0));
        assert_eq!(calls(dir.path()), ["job list"]);
    }

    #[tokio::test]
    async fn what_it_cannot_read_is_down_with_why() {
        let dir = folder();
        let program = fake(dir.path());
        std::fs::write(dir.path().join("sessions.txt"), "Job  Status\n").unwrap();
        let samples = collect(program.clone()).await;
        assert_eq!(samples.len(), 1);
        assert_eq!(value(&samples, "up"), Some(0.0));
        assert_eq!(samples[0].labels["reason"], "protocol");
        assert!(samples[0].labels["error"].contains("does not know"));

        // Not allowed to run it, as outside the `veeam` group.
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o644)).unwrap();
        let samples = collect(program).await;
        assert_eq!(samples[0].labels["reason"], "permission");
        assert!(samples[0].labels["error"].contains("usermod -aG veeam"));

        let samples = collect("/nonexistent/veeamconfig".into()).await;
        assert_eq!(samples[0].labels["reason"], "not_installed");
    }
}
