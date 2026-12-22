use super::*;
use crate::backup;
use crate::Params;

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

fn build(pairs: &[(&str, &str)], place: Place<'_>) -> Result<Veeam, BuildError> {
    let params: BTreeMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let mut p = Params::new(crate::VEEAM, &params);
    let check = Veeam::from_params(&mut p, place)?;
    p.finish()?;
    Ok(check)
}

fn error(pairs: &[(&str, &str)]) -> String {
    build(pairs, Place::Check).err().unwrap().to_string()
}

#[test]
fn parameters_are_checked() {
    let good = [("user", r"VBR01\monitor"), ("password", "s3cret")];
    let check = build(&good, Place::Check).unwrap();
    assert_eq!(check.base, "https://127.0.0.1:9419");
    assert!(!format!("{check:?}").contains("s3cret"));
    for place in [Place::Agent(None), Place::Relay, Place::Central] {
        assert!(build(&good, place).is_ok());
    }
    let with = |extra: (&'static str, &'static str)| {
        let mut pairs = good.to_vec();
        pairs.push(extra);
        pairs
    };
    // The central server never reaches a link-local address (ADR-0150);
    // a name is checked as it resolves.
    let metadata = with(("host", "fd00:ec2::254"));
    let refused = build(&metadata, Place::Central).err().unwrap().to_string();
    assert!(refused.contains("link-local"), "{refused}");
    assert!(build(&metadata, Place::Relay).is_ok());
    let ipv6 = build(&with(("host", "fd00::5")), Place::Check).unwrap();
    assert_eq!(ipv6.base, "https://[fd00::5]:9419");
    // Without its account, as an imported check: it says so when run.
    assert!(build(&[], Place::Check).is_ok());
    assert!(error(&[("user", "a\nb")]).contains("user"));
    assert!(error(&with(("port", "0"))).contains("port"));
    assert!(error(&with(("fingerprint", "ab:cd"))).contains("fingerprint"));
    assert!(error(&with(("jobs", "nightly"))).contains("jobs"));
    let print = "8A:80:54:E6:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB";
    assert!(build(&with(("fingerprint", print)), Place::Check).is_ok());
    // The password is sealed with the others of network kinds.
    assert_eq!(crate::secret_params(crate::VEEAM), [crate::SECRET_PARAM]);
    assert_eq!(crate::destination_params(crate::VEEAM), ["host", "port"]);
}

#[test]
fn errors_quote_veeam() {
    assert_eq!(
        said(br#"{"errorCode":"Unauthorized","message":"Access denied."}"#),
        "Access denied."
    );
    assert_eq!(
        said(br#"{"error":"invalid_grant","error_description":"Invalid credentials."}"#),
        "Invalid credentials."
    );
    assert_eq!(said(b"Service Unavailable\r\nmore"), "Service Unavailable");
}

#[tokio::test]
async fn a_check_without_its_account_asks_for_it_without_connecting() {
    // A closed port: connecting would say `connect`.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    drop(listener);
    for pairs in [
        vec![("port", port.as_str())],
        vec![("port", port.as_str()), ("user", "monitor")],
    ] {
        let check = build(&pairs, Place::Relay).unwrap();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        let samples = Sensor::collect(&check, deadline).await.unwrap();
        assert_eq!(samples.len(), 1, "{samples:?}");
        assert_eq!(samples[0].labels["reason"], "login");
        assert!(samples[0].labels["error"].contains("no account given"));
    }
}
