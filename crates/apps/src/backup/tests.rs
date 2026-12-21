use super::*;

fn run(outcome: Outcome, ended: f64) -> Run {
    Run {
        outcome,
        ended,
        duration_seconds: Some(90.0),
        written_bytes: Some(1024.0),
        message: (outcome != Outcome::Succeeded).then(|| "Error: the target is full\n".to_owned()),
    }
}

fn job(name: &str, last: Option<Run>, last_success: Option<Run>) -> Job {
    Job {
        name: name.into(),
        labels: vec![("type", "Backup".into())],
        last,
        last_success,
    }
}

fn find<'a>(samples: &'a [Sample], metric: &str, instance: &str) -> Option<&'a Sample> {
    samples
        .iter()
        .find(|s| s.sensor == metric && s.instance == instance)
}

#[test]
fn each_job_says_its_last_result_and_success() {
    let now = 1_000_000.0;
    let failed = run(Outcome::Failed, now - 600.0);
    let ok = run(Outcome::Succeeded, now - 86_400.0);
    let samples = samples(
        &[
            job("nightly", Some(failed), Some(ok.clone())),
            job("weekly", Some(ok.clone()), Some(ok)),
            job("new", None, None),
        ],
        now,
    );
    assert_eq!(find(&samples, "jobs", "").unwrap().value, 3.0);
    let status = find(&samples, "job_status", "nightly").unwrap();
    assert_eq!(status.value, 2.0);
    assert_eq!(status.labels["error"], "Error: the target is full");
    assert_eq!(status.labels["type"], "Backup");
    assert_eq!(
        find(&samples, "job_success_age_seconds", "nightly")
            .unwrap()
            .value,
        86_400.0
    );
    assert_eq!(
        find(&samples, "job_duration_seconds", "nightly")
            .unwrap()
            .value,
        90.0
    );
    assert_eq!(
        find(&samples, "job_written_bytes", "nightly")
            .unwrap()
            .value,
        1024.0
    );
    let weekly = find(&samples, "job_status", "weekly").unwrap();
    assert_eq!(weekly.value, 0.0);
    assert!(!weekly.labels.contains_key("error"));
    // A job that never ran is counted, and nothing else.
    assert!(samples.iter().all(|s| s.instance != "new"));
}

#[test]
fn a_warning_counts_as_a_success() {
    assert!(Outcome::Warning.succeeded() && !Outcome::Failed.succeeded());
    let warned = run(Outcome::Warning, 100.0);
    let samples = samples(&[job("j", Some(warned.clone()), Some(warned))], 160.0);
    assert_eq!(find(&samples, "job_status", "j").unwrap().value, 1.0);
    assert_eq!(
        find(&samples, "job_success_age_seconds", "j")
            .unwrap()
            .value,
        60.0
    );
}

#[test]
fn instances_are_unique_and_valid() {
    let ok = run(Outcome::Succeeded, 10.0);
    let long = "x".repeat(300);
    let jobs = [
        job("same", Some(ok.clone()), None),
        job("same", Some(ok.clone()), None),
        job("same", Some(ok.clone()), None),
        job(&long, Some(ok.clone()), None),
        job(&long, Some(ok.clone()), None),
        job("line\nbreak", Some(ok.clone()), None),
        job(" ", Some(ok), None),
    ];
    let samples = samples(&jobs, 20.0);
    let instances: Vec<_> = samples
        .iter()
        .filter(|s| s.sensor == "job_status")
        .map(|s| s.instance.clone())
        .collect();
    assert_eq!(&instances[..3], ["same", "same (2)", "same (3)"]);
    assert_eq!(instances[3].len(), 256);
    assert!(instances[4].ends_with(" (2)") && instances[4].len() == 256);
    assert_eq!(instances[5], "linebreak");
    assert_eq!(instances[6], "job");
}

#[test]
fn odd_numbers_are_left_out() {
    let mut odd = run(Outcome::Succeeded, 500.0);
    odd.duration_seconds = Some(-1.0);
    odd.written_bytes = Some(f64::NAN);
    // A success a little in the future of this clock is 0 s old.
    let samples = samples(&[job("j", Some(odd.clone()), Some(odd))], 400.0);
    assert!(find(&samples, "job_duration_seconds", "j").is_none());
    assert!(find(&samples, "job_written_bytes", "j").is_none());
    assert_eq!(
        find(&samples, "job_success_age_seconds", "j")
            .unwrap()
            .value,
        0.0
    );
}

#[test]
fn every_backup_kind_shares_the_alerts() {
    let names: Vec<_> = METRICS.iter().map(|m| m.suffix).collect();
    for alert in ALERTS {
        assert!(names.contains(&alert.suffix), "{}", alert.suffix);
    }
    assert!(names.contains(&PRIMARY));
    let nodata = ALERTS.iter().find(|a| a.kind == "nodata").unwrap();
    assert_eq!(
        (nodata.comparison, nodata.warning, nodata.minutes),
        (">", Some(86_400.0), 0)
    );
}
