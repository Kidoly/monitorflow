use super::*;
use crate::backup;

const STATES: &str = include_str!("states.json");
const SESSIONS: &str = include_str!("sessions.json");
const SESSION: &str = include_str!("session.json");

const NIGHTLY: &str = "4a3e2f6b-1d2c-4b5a-9e8f-0a1b2c3d4e01";
const SQL: &str = "4a3e2f6b-1d2c-4b5a-9e8f-0a1b2c3d4e02";

fn every() -> Vec<Job> {
    let states: Page<JobState> = read(STATES.as_bytes()).unwrap();
    let sessions: Page<Session> = read(SESSIONS.as_bytes()).unwrap();
    let runs = runs(&sessions.data).unwrap();
    let detail: SessionDetail = read(SESSION.as_bytes()).unwrap();
    let written = BTreeMap::from([(
        "b1c2d3e4-0000-4000-8000-000000000101".to_owned(),
        detail.progress.unwrap().transferred_size.unwrap(),
    )]);
    jobs(&states.data, &runs, &written).unwrap()
}

fn find<'a>(jobs: &'a [Job], name: &str) -> &'a Job {
    jobs.iter().find(|j| j.name == name).unwrap()
}

#[test]
fn answers_are_read() {
    let states: Page<JobState> = read(STATES.as_bytes()).unwrap();
    assert_eq!(states.data.len(), 4);
    assert_eq!(states.pagination.unwrap().total, Some(4));
    assert_eq!(states.data[0].kind.as_deref(), Some("Backup"));
    let sessions: Page<Session> = read(SESSIONS.as_bytes()).unwrap();
    assert_eq!(sessions.data.len(), 5);
    assert_eq!(
        seconds("2026-12-20T22:00:12.53+01:00").unwrap(),
        1_797_800_412.53
    );
    assert_eq!(outcome(Some("None")), None);
    assert_eq!(outcome(Some("Warning")), Some(Outcome::Warning));
    let error = read::<Page<JobState>>(b"<html>Service Unavailable</html>").unwrap_err();
    assert_eq!(error.reason, Reason::Protocol);
}

#[test]
fn each_job_has_its_last_session() {
    let jobs = every();
    assert_eq!(jobs.len(), 4);

    // Its newest session finished; the one still running changes nothing.
    let nightly = find(&jobs, "Nightly VMs");
    assert_eq!(
        nightly.labels,
        [
            ("type", "Backup".to_owned()),
            ("repository", "Default Backup Repository".to_owned())
        ]
    );
    let last = nightly.last.as_ref().unwrap();
    assert_eq!(last.outcome, Outcome::Succeeded);
    assert_eq!(last.ended, seconds("2026-12-20T22:41:52.53+01:00").unwrap());
    assert_eq!(last.duration_seconds, Some(2500.0));
    assert_eq!(last.message, None);
    let success = nightly.last_success.as_ref().unwrap();
    assert_eq!(success.written_bytes, Some(21_474_836_480.0));
    assert_eq!(success.ended, last.ended);

    // Failed last night, succeeded with a warning the night before.
    let sql = find(&jobs, "SQL servers");
    let last = sql.last.as_ref().unwrap();
    assert_eq!(last.outcome, Outcome::Failed);
    assert_eq!(last.duration_seconds, Some(195.0));
    assert!(last
        .message
        .as_deref()
        .unwrap()
        .starts_with("Processing SQL01 Error"));
    let success = sql.last_success.as_ref().unwrap();
    assert_eq!(success.outcome, Outcome::Warning);
    assert_eq!(success.ended, seconds("2026-12-19T23:12:33+01:00").unwrap());
    assert_eq!(success.written_bytes, None);
}

#[test]
fn a_job_without_sessions_read_falls_back_on_its_state() {
    let jobs = every();
    // Its last run is older than the sessions read: its state's result,
    // from when that run started.
    let copy = find(&jobs, "Offsite copy");
    let last = copy.last.as_ref().unwrap();
    assert_eq!(last.outcome, Outcome::Warning);
    assert_eq!(last.ended, seconds("2026-12-10T06:00:00+01:00").unwrap());
    assert_eq!(last.duration_seconds, None);
    assert_eq!(copy.last_success.as_ref(), Some(last));

    // Never ran: counted, nothing else.
    let new = find(&jobs, "New file share job");
    assert_eq!((new.last.as_ref(), new.last_success.as_ref()), (None, None));

    let now = seconds("2026-12-21T10:00:00+01:00").unwrap();
    let samples = backup::samples(&jobs, now);
    let of = |metric: &str| {
        samples
            .iter()
            .filter(|s| s.sensor == metric)
            .map(|s| (s.instance.as_str(), s.value))
            .collect::<Vec<_>>()
    };
    assert_eq!(of("jobs"), [("", 4.0)]);
    assert_eq!(
        of("job_status"),
        [
            ("Nightly VMs", 0.0),
            ("SQL servers", 2.0),
            ("Offsite copy", 1.0)
        ]
    );
    assert_eq!(of("job_written_bytes"), [("Nightly VMs", 21_474_836_480.0)]);
}

#[test]
fn a_failed_job_without_success_read_has_no_age() {
    let states: Page<JobState> = read(STATES.as_bytes()).unwrap();
    let sql: Vec<_> = states.data.into_iter().filter(|s| s.id == SQL).collect();
    // Only its failed session was read.
    let sessions: Page<Session> = read(SESSIONS.as_bytes()).unwrap();
    let failed: Vec<_> = sessions
        .data
        .into_iter()
        .filter(|s| s.id == "b1c2d3e4-0000-4000-8000-000000000202")
        .collect();
    let jobs = jobs(&sql, &runs(&failed).unwrap(), &BTreeMap::new()).unwrap();
    assert_eq!(jobs[0].last.as_ref().unwrap().outcome, Outcome::Failed);
    assert_eq!(jobs[0].last_success, None);
}

#[test]
fn a_session_of_another_job_or_none_is_left_out() {
    let sessions: Page<Session> = read(SESSIONS.as_bytes()).unwrap();
    let runs = runs(&sessions.data).unwrap();
    assert_eq!(
        runs.keys().map(String::as_str).collect::<Vec<_>>(),
        [NIGHTLY, SQL]
    );
    // A session's time Veeam would not write is the API's fault.
    let mut broken = sessions.data[0].clone();
    broken.end_time = Some("yesterday".into());
    assert_eq!(super::runs(&[broken]).unwrap_err().reason, Reason::Protocol);
}
