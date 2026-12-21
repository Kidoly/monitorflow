use std::collections::BTreeMap;

use super::*;

/// 21 December 2026, 21:00 UTC, in milliseconds.
const NINE_PM: f64 = 1_797_886_800_000.0;

/// Shaped as the script prints it: a nightly backup to a dedicated disk
/// that took 20 minutes.
fn succeeded() -> String {
    format!(
        r#"{{"operation":{{"error":"","end":{end},"type":"Backup","start":{start}}},"last_backup":{end},"result":0,"detailed_result":0,"message":"","target":"\\\\?\\Volume{{8f3c1a2b-0000-4000-8000-00000000c0de}}","last_success":{end},"scheduled":true}}"#,
        start = NINE_PM,
        end = NINE_PM + 1_200_000.0,
    )
}

fn only(jobs: &[Job]) -> &Job {
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    &jobs[0]
}

#[test]
fn a_backup_that_succeeded() {
    let jobs = parse(&format!("\u{feff}{}\r\n", succeeded())).unwrap();
    let job = only(&jobs);
    assert_eq!(job.name, "scheduled");
    assert_eq!(
        job.labels,
        [(
            "repository",
            r"\\?\Volume{8f3c1a2b-0000-4000-8000-00000000c0de}".to_owned()
        )]
    );
    let last = job.last.as_ref().unwrap();
    assert_eq!(last.outcome, Outcome::Succeeded);
    assert_eq!(last.ended, (NINE_PM + 1_200_000.0) / 1000.0);
    assert_eq!(last.duration_seconds, Some(1200.0));
    assert_eq!(last.written_bytes, None);
    assert_eq!(last.message, None);
    assert_eq!(job.last_success.as_ref(), Some(last));

    let now = (NINE_PM + 1_200_000.0) / 1000.0 + 3600.0;
    let samples = backup::samples(&jobs, now);
    let value = |metric: &str| {
        samples
            .iter()
            .find(|s| s.sensor == metric)
            .map(|s| (s.instance.as_str(), s.value))
    };
    assert_eq!(value("jobs"), Some(("", 1.0)));
    assert_eq!(value("job_status"), Some(("scheduled", 0.0)));
    assert_eq!(
        value("job_success_age_seconds"),
        Some(("scheduled", 3600.0))
    );
    assert_eq!(value("job_duration_seconds"), Some(("scheduled", 1200.0)));
    assert_eq!(value("job_written_bytes"), None);
}

#[test]
fn a_backup_that_failed() {
    // The target disk was full: the last success is the night before.
    let output = format!(
        r#"{{"operation":{{"error":"There is not enough disk space to create the volume shadow copy on the storage location.","end":{end},"type":"Backup","start":{start}}},"last_backup":{start},"result":2155348010,"detailed_result":2155348081,"message":"There is not enough disk space to create the volume shadow copy on the storage location.","target":"E:","last_success":{before},"scheduled":true}}"#,
        start = NINE_PM,
        end = NINE_PM + 95_000.0,
        before = NINE_PM - 86_400_000.0 + 1_200_000.0,
    );
    let jobs = parse(&output).unwrap();
    let job = only(&jobs);
    let last = job.last.as_ref().unwrap();
    assert_eq!(last.outcome, Outcome::Failed);
    assert_eq!(last.ended, NINE_PM / 1000.0);
    assert_eq!(last.duration_seconds, Some(95.0));
    assert_eq!(
        last.message.as_deref(),
        Some("There is not enough disk space to create the volume shadow copy on the storage location.")
    );
    let success = job.last_success.as_ref().unwrap();
    assert_eq!(success.outcome, Outcome::Succeeded);
    assert_eq!(
        success.ended,
        (NINE_PM - 86_400_000.0 + 1_200_000.0) / 1000.0
    );
    assert_eq!(success.duration_seconds, None);

    let samples = backup::samples(&jobs, NINE_PM / 1000.0 + 600.0);
    let status = samples.iter().find(|s| s.sensor == "job_status").unwrap();
    assert_eq!(status.value, 2.0);
    assert!(status
        .labels
        .get("error")
        .unwrap()
        .starts_with("There is not enough disk space"));
    assert_eq!(
        status.labels.get("repository").map(String::as_str),
        Some("E:")
    );
}

#[test]
fn a_failure_without_a_message_names_its_code() {
    let output = format!(
        r#"{{"last_backup":{NINE_PM},"result":2155348010,"detailed_result":0,"message":"","target":"","last_success":null,"scheduled":true,"operation":null}}"#
    );
    let jobs = parse(&output).unwrap();
    let job = only(&jobs);
    let last = job.last.as_ref().unwrap();
    assert_eq!(last.message.as_deref(), Some("error 0x8078002A"));
    assert_eq!(last.duration_seconds, None);
    assert!(job.labels.is_empty());
    assert_eq!(job.last_success, None);

    // The detailed result names the cause better; the operation's error
    // stands in for an empty summary message; a signed code reads alike.
    let output = format!(
        r#"{{"last_backup":{NINE_PM},"result":-2139619286,"detailed_result":-2139619215,"message":"","scheduled":true,"operation":{{"type":"Backup","start":{NINE_PM},"end":null,"error":"The backup storage location is not available."}}}}"#
    );
    let last = only(&parse(&output).unwrap()).last.clone().unwrap();
    assert_eq!(
        last.message.as_deref(),
        Some("The backup storage location is not available.")
    );
    assert_eq!(last.duration_seconds, None);
    let output = format!(
        r#"{{"last_backup":{NINE_PM},"result":-2139619286,"detailed_result":-2139619215,"scheduled":true}}"#
    );
    let last = only(&parse(&output).unwrap()).last.clone().unwrap();
    assert_eq!(last.message.as_deref(), Some("error 0x80780071"));
}

#[test]
fn another_operation_gives_no_duration() {
    // A recovery after the backup, then a backup operation of another day.
    for operation in [
        format!(
            r#"{{"type":"Recovery","start":{NINE_PM},"end":{}}}"#,
            NINE_PM + 60_000.0
        ),
        format!(
            r#"{{"type":"Backup","start":{},"end":{}}}"#,
            NINE_PM - 86_400_000.0,
            NINE_PM - 85_000_000.0
        ),
    ] {
        let output = format!(
            r#"{{"last_backup":{NINE_PM},"last_success":{NINE_PM},"result":0,"scheduled":true,"operation":{operation}}}"#
        );
        let job = only(&parse(&output).unwrap()).clone();
        assert_eq!(job.last.unwrap().duration_seconds, None, "{operation}");
    }
}

#[test]
fn a_server_without_a_backup_has_no_job() {
    let never = r#"{"last_backup":null,"last_success":null,"result":0,"detailed_result":0,"message":"","target":"","scheduled":false,"operation":null}"#;
    assert!(parse(never).unwrap().is_empty());
    assert_eq!(
        backup::samples(&parse(never).unwrap(), 0.0)
            .iter()
            .map(|s| (s.sensor.as_str(), s.value))
            .collect::<Vec<_>>(),
        [("jobs", 0.0)]
    );

    // Scheduled but not run yet: a job with nothing to say.
    let scheduled = never.replace(r#""scheduled":false"#, r#""scheduled":true"#);
    let jobs = parse(&scheduled).unwrap();
    let job = only(&jobs);
    assert_eq!((job.last.as_ref(), job.last_success.as_ref()), (None, None));

    // Run by `wbadmin start backup` from a scheduled task: no policy.
    let wbadmin = succeeded().replace(r#""scheduled":true"#, r#""scheduled":false"#);
    assert_eq!(only(&parse(&wbadmin).unwrap()).name, "scheduled");
}

#[test]
fn why_it_cannot_be_read() {
    let failure = parse(r#"{"error":"not_installed"}"#).unwrap_err();
    assert_eq!(failure.reason, Reason::NotInstalled);

    let denied = r#"{"error":"failed","code":-2147024891,"type":"System.Runtime.InteropServices.COMException","message":"Access is denied. (Exception from HRESULT: 0x80070005 (E_ACCESSDENIED))"}"#;
    let failure = parse(denied).unwrap_err();
    assert_eq!(failure, Failure::new(Reason::Permission, DENIED));
    assert!(DENIED.len() <= 200, "{}", DENIED.len());
    let failure = parse(r#"{"error":"failed","code":-2146233087,"type":"System.UnauthorizedAccessException","message":"Accès refusé."}"#).unwrap_err();
    assert_eq!(failure.reason, Reason::Permission);

    let engine = r#"{"error":"failed","code":-2146233088,"type":"System.Exception","message":"The Block Level Backup Engine service could not be started."}"#;
    let failure = parse(engine).unwrap_err();
    assert_eq!(failure.reason, Reason::Connect);
    assert!(
        failure.error.ends_with("could not be started."),
        "{}",
        failure.error
    );

    for broken in [
        "",
        "   ",
        "Get-WBSummary : The term is not recognized",
        "[1,2]",
    ] {
        assert_eq!(
            parse(broken).unwrap_err().reason,
            Reason::Protocol,
            "{broken:?}"
        );
    }
}

#[test]
fn the_script_prints_what_is_read() {
    for key in [
        "scheduled =",
        "last_backup =",
        "last_success =",
        "result =",
        "detailed_result =",
        "message =",
        "target =",
        "operation =",
        "error = 'not_installed'",
        "code =",
        "type =",
    ] {
        assert!(SCRIPT.contains(key), "{key}");
    }
}

fn build(
    place: Place<'_>,
    pairs: &[(&str, &str)],
) -> Result<std::sync::Arc<dyn Sensor>, BuildError> {
    let params: BTreeMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    crate::build(crate::WINDOWS_BACKUP, &params, place)
}

#[test]
fn it_takes_no_parameter_and_runs_on_its_agent() {
    assert!(build(Place::Check, &[]).is_ok());
    assert!(build(Place::Check, &[("host", "10.0.0.1")]).is_err());
    for place in [Place::Relay, Place::Central] {
        let error = build(place, &[]).err().unwrap().to_string();
        assert!(error.contains("not a probe"), "{error}");
    }
    let agent = build(Place::Agent(None), &[]);
    if cfg!(windows) {
        assert!(agent.is_ok());
    } else {
        assert!(matches!(
            agent,
            Err(BuildError::Unsupported {
                kind: crate::WINDOWS_BACKUP
            })
        ));
    }
}

#[cfg(not(windows))]
#[tokio::test]
async fn elsewhere_it_says_so() {
    let sensor = build(Place::Check, &[]).unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    let samples = sensor.collect(deadline).await.unwrap();
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].sensor, "up");
    assert_eq!(samples[0].value, 0.0);
    assert_eq!(
        samples[0].labels.get("reason").map(String::as_str),
        Some("not_installed")
    );
}
