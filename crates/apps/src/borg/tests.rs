use std::collections::BTreeMap;

use monitorflow_sensors::port::PortTargets;

use super::*;

// What borg 1.4.0 writes, with `TZ=UTC`, for a repository holding
// `web-1-2026-12-20`, `web-1-2026-12-21` and the checkpoint
// `web-1-2026-12-22.checkpoint` of a run stopped before its end:
/// `borg list --json --consider-checkpoints --last 50 --format
/// '{name}{start}{end}{hostname}' --glob-archives 'web-1-*'`.
const LIST: &str = include_str!("list.json");
/// `borg info --json ::web-1-2026-12-21`.
const INFO: &str = include_str!("info-archive.json");
/// The listing of a glob that matches nothing.
const EMPTY: &str = include_str!("list-empty.json");
/// What `--log-json` writes to standard error for a wrong passphrase, a
/// missing repository, and one the user cannot read.
const WRONG: &str = include_str!("wrong.err");
const MISSING: &str = include_str!("missing.err");
const DENIED: &str = include_str!("perm.err");

/// When the checkpoint of [`LIST`] was written.
const CHECKPOINT_AT: f64 = 1_797_822_340.0;

fn params(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn build(pairs: &[(&str, &str)], place: Place<'_>) -> Result<Borg, BuildError> {
    let map = params(pairs);
    let mut p = Params::new(crate::BORG, &map);
    let borg = Borg::from_params(&mut p, place)?;
    p.finish()?;
    Ok(borg)
}

fn error(pairs: &[(&str, &str)], place: Place<'_>) -> String {
    build(pairs, place).err().unwrap().to_string()
}

#[test]
fn repositories_are_local_or_over_ssh() {
    let address = |text: &str| {
        parse_repository(text)
            .unwrap()
            .map(|(h, port)| monitorflow_sensors::port::target(&h, port))
    };
    assert_eq!(address("/srv/borg"), None);
    assert_eq!(
        address("ssh://backup@nas.lan/./web-1"),
        Some("nas.lan:22".into())
    );
    assert_eq!(
        address("ssh://borg@[fd00::5]:2222/srv/borg"),
        Some("[fd00::5]:2222".into())
    );
    assert_eq!(
        address("ab12cd34@ab12cd34.repo.borgbase.com:repo"),
        Some("ab12cd34.repo.borgbase.com:22".into())
    );
    assert_eq!(address("nas.lan:/srv/borg"), Some("nas.lan:22".into()));
    assert_eq!(
        address("borg@[fd00::5]:/srv/borg"),
        Some("[fd00::5]:22".into())
    );
    for bad in [
        "",
        "relative",
        "file:///srv/borg",
        "sftp://nas/x",
        "ssh://-oProxyCommand=id/x",
        "-oProxyCommand=id:x",
        "ssh://a;b@nas/x",
        "a b@nas:x",
        "ssh://nas:0/x",
        "ssh://[fd00::5/x",
        "/srv/bo\nrg",
    ] {
        assert!(parse_repository(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn checkpoints_are_told_apart() {
    assert!(is_checkpoint("web-1-2026-12-22.checkpoint"));
    assert!(is_checkpoint("web-1-2026-12-22.checkpoint.3"));
    assert!(!is_checkpoint("web-1-2026-12-22.checkpoint.x"));
    assert!(!is_checkpoint("web-1-2026-12-22"));
    assert!(!is_checkpoint("checkpoints-2026"));
}

#[test]
fn archives_and_their_info_are_read() {
    let listed = parse_list(LIST.as_bytes()).unwrap();
    assert_eq!(listed.len(), 3);
    assert_eq!(
        last_complete(&listed).map(|a| a.name.as_str()),
        Some("web-1-2026-12-21")
    );
    assert_eq!(
        parse_info(INFO.as_bytes()).unwrap(),
        Info {
            ended: 1_797_822_339.0,
            duration: Some(0.012463),
            added: Some(517.0),
        }
    );
    assert!(parse_list(EMPTY.as_bytes()).unwrap().is_empty());
    assert!(parse_list(b"{\"archives\": 3}").is_err());
    assert!(parse_info(b"{\"archives\": []}").is_err());
    // Times are UTC, written without an offset.
    assert_eq!(
        seconds("2026-12-21T03:05:39.000000").unwrap(),
        1_797_822_339.0
    );
    assert_eq!(
        seconds("2026-12-21T04:05:39+01:00").unwrap(),
        1_797_822_339.0
    );
    assert!(seconds("yesterday").is_err());
}

#[test]
fn an_old_checkpoint_after_the_last_archive_is_a_run_that_failed() {
    let listed = parse_list(LIST.as_bytes()).unwrap();
    let info = parse_info(INFO.as_bytes()).unwrap();
    let later = CHECKPOINT_AT + 2.0 * 3600.0;
    let stopped = job("web-1-*".into(), &listed, Some(info.clone()), later).unwrap();
    assert_eq!(stopped.labels, [("host", "e2b318778e2c".to_owned())]);
    let last = stopped.last.unwrap();
    assert_eq!((last.outcome, last.ended), (Outcome::Failed, CHECKPOINT_AT));
    assert!(last
        .message
        .unwrap()
        .contains("left web-1-2026-12-22.checkpoint"));
    let success = stopped.last_success.unwrap();
    assert_eq!(
        (
            success.outcome,
            success.ended,
            success.duration_seconds,
            success.written_bytes
        ),
        (
            Outcome::Succeeded,
            1_797_822_339.0,
            Some(0.012463),
            Some(517.0)
        )
    );
    // A recent checkpoint may be a run still going.
    let going = job(
        "web-1-*".into(),
        &listed,
        Some(info.clone()),
        CHECKPOINT_AT + 60.0,
    )
    .unwrap();
    assert_eq!(going.last, going.last_success);
    // Without the checkpoint, the last run is the last success.
    let finished = job("web-1-*".into(), &listed[..2], Some(info), later).unwrap();
    assert_eq!(finished.last, finished.last_success);
    // A glob matching nothing: a job that never ran.
    let empty = job("none-*".into(), &[], None, later).unwrap();
    assert!(empty.last.is_none() && empty.last_success.is_none());
    assert!(empty.labels.is_empty());
}

#[test]
fn failures_say_why() {
    let wrong = failure(Some(2), WRONG);
    assert_eq!(wrong.reason, Reason::Login);
    assert!(wrong.error.contains("is incorrect"), "{}", wrong.error);
    let missing = failure(Some(2), MISSING);
    assert_eq!(
        (missing.reason, missing.error.as_str()),
        (Reason::Connect, "Repository /nope does not exist.")
    );
    // borg 1.4.0 for a `keyfile` repository whose key the user lacks.
    let keyless = failure(
        Some(2),
        r#"{"type": "log_message", "time": 1797824148.279617, "message": "No key file for repository /repo found in /home/mf/.config/borg/keys.", "levelname": "ERROR", "name": "borg.archiver", "msgid": "KeyfileNotFoundError"}"#,
    );
    assert_eq!(keyless.reason, Reason::Login);
    assert!(keyless
        .error
        .starts_with("No key file for repository /repo"));
    let denied = failure(Some(2), DENIED);
    assert_eq!(denied.reason, Reason::Permission);
    assert_eq!(
        denied.error,
        "PermissionError: [Errno 13] Permission denied: '/root/nope'"
    );
    // Without `--log-json` lines: the last line, or the exit code.
    assert_eq!(
        failure(Some(2), "Remote: Host key verification failed.\n").error,
        "Remote: Host key verification failed."
    );
    assert_eq!(failure(Some(2), "").error, "borg exited with 2");
    assert_eq!(failure(None, "").error, "borg was stopped by a signal");
}

#[test]
fn parameters_are_checked() {
    let series = build(
        &[
            ("repository", "ssh://backup@nas.lan/./web-1"),
            ("password", "pw secret"),
            ("glob", "web-1-*"),
        ],
        Place::Check,
    )
    .unwrap();
    assert_eq!(series.job_name(), "web-1-*");
    assert!(!format!("{series:?}").contains("pw secret"));
    // An unencrypted repository has no passphrase.
    let plain = build(&[("repository", "/srv/borg")], Place::Check).unwrap();
    assert_eq!(plain.job_name(), "/srv/borg");
    assert!(error(&[], Place::Check).contains("required"));
    assert!(error(&[("repository", "srv")], Place::Check).contains("local path"));
    assert!(
        error(&[("repository", "/srv/borg"), ("glob", "-a")], Place::Check)
            .contains("not starting with `-`")
    );
    assert!(error(&[("repository", "/srv/borg")], Place::Relay).contains("not a probe"));
    assert!(error(&[("repository", "/srv/borg")], Place::Central).contains("not a probe"));
    assert!(error(
        &[("repository", "/srv/borg"), ("prefix", "x")],
        Place::Check
    )
    .contains("prefix"));
}

#[test]
fn port_targets_bound_the_repository() {
    let targets = PortTargets::parse(&["nas.lan:22".to_owned()]).unwrap();
    let place = Place::Agent(Some(&targets));
    assert!(build(&[("repository", "ssh://backup@nas.lan/x")], place).is_ok());
    assert!(build(&[("repository", "backup@nas.lan:x")], place).is_ok());
    assert!(build(&[("repository", "/srv/borg")], place).is_ok());
    assert!(error(&[("repository", "other.lan:x")], place).contains("port_targets"));
}

#[test]
fn the_passphrase_is_sealed_alone() {
    assert_eq!(crate::secret_params(crate::BORG), ["password"]);
    let sealed = crate::seal_form(crate::BORG, &params(&[("password", "pw")]));
    assert_eq!(sealed, "pw");
    assert_eq!(crate::destination_params(crate::BORG), ["repository"]);
}

#[cfg(unix)]
mod running {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use super::*;
    use crate::tests::{another_password, password};

    /// A borg that answers `list` and `info` like the real one, when given
    /// the expected passphrase, variables and arguments.
    fn fake(dir: &std::path::Path, password: &str) -> std::path::PathBuf {
        // Without the checkpoint, whose age depends on the clock.
        let mut list: serde_json::Value = serde_json::from_str(LIST).unwrap();
        list["archives"].as_array_mut().unwrap().pop();
        std::fs::write(dir.join("list.json"), list.to_string()).unwrap();
        std::fs::write(dir.join("info.json"), INFO).unwrap();
        std::fs::write(dir.join("wrong.err"), WRONG).unwrap();
        let path = dir.join("borg");
        let body = format!(
            "#!/bin/sh\n\
             d={}\n\
             [ \"$BORG_PASSPHRASE\" = '{password}' ] || {{ cat $d/wrong.err >&2; exit 2; }}\n\
             [ \"$TZ\" = UTC ] && [ \"$BORG_REPO\" = /srv/borg ] && [ \"$BORG_RSH\" = 'ssh -o BatchMode=yes' ] || {{ echo \"unexpected $BORG_REPO\" >&2; exit 2; }}\n\
             case \"$*\" in\n\
             '--log-json list --json --bypass-lock --consider-checkpoints --last 50 --format {{name}}{{start}}{{end}}{{hostname}} --glob-archives web-1-*') cat $d/list.json ;;\n\
             '--log-json info --json --bypass-lock ::web-1-2026-12-21') cat $d/info.json ;;\n\
             *) echo \"unexpected: $*\" >&2; exit 2 ;;\n\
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

    async fn collect(program: std::path::PathBuf, password: &str) -> Vec<Sample> {
        let mut borg = build(
            &[
                ("repository", "/srv/borg"),
                ("password", password),
                ("glob", "web-1-*"),
            ],
            Place::Agent(None),
        )
        .unwrap();
        borg.program = Some(program);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        borg.collect(deadline).await.unwrap()
    }

    fn value(samples: &[Sample], name: &str) -> f64 {
        samples.iter().find(|s| s.sensor == name).unwrap().value
    }

    #[tokio::test]
    async fn a_series_reads_as_one_job() {
        let dir = folder();
        let samples = collect(fake(dir.path(), password()), password()).await;
        assert_eq!(value(&samples, "up"), 1.0);
        assert_eq!(value(&samples, "jobs"), 1.0);
        let status = samples.iter().find(|s| s.sensor == "job_status").unwrap();
        assert_eq!((status.instance.as_str(), status.value), ("web-1-*", 0.0));
        assert_eq!(status.labels["repository"], "/srv/borg");
        assert_eq!(status.labels["host"], "e2b318778e2c");
        assert!(value(&samples, "job_success_age_seconds") > 0.0);
        assert_eq!(value(&samples, "job_written_bytes"), 517.0);
        assert_eq!(value(&samples, "job_duration_seconds"), 0.012463);
    }

    #[tokio::test]
    async fn a_wrong_passphrase_is_a_login_failure() {
        let dir = folder();
        let samples = collect(fake(dir.path(), password()), &another_password()).await;
        assert_eq!(samples.len(), 1);
        assert_eq!(value(&samples, "up"), 0.0);
        assert_eq!(samples[0].labels["reason"], "login");
        assert!(samples[0].labels["error"].contains("is incorrect"));
    }

    #[tokio::test]
    async fn a_passphrase_quoted_back_is_scrubbed() {
        let dir = folder();
        let path = dir.path().join("borg");
        monitorflow_sensors::testing::write_executable(
            &path,
            "#!/bin/sh\necho \"cannot use $BORG_PASSPHRASE\" >&2\nexit 2\n",
            0o755,
        );
        let samples = collect(path, password()).await;
        assert_eq!(samples[0].labels["error"], "cannot use ***");
    }

    #[tokio::test]
    async fn a_missing_borg_says_so() {
        let mut borg = build(&[("repository", "/srv/borg")], Place::Agent(None)).unwrap();
        borg.program = Some("/nonexistent/borg".into());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let samples = borg.collect(deadline).await.unwrap();
        assert_eq!(samples[0].labels["reason"], "not_installed");
    }
}
