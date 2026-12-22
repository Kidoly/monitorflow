use std::collections::BTreeMap;

use monitorflow_sensors::port::PortTargets;

use super::*;

/// `restic snapshots --json --no-lock --latest 1 --group-by host,paths`
/// of restic 0.18.1, on a repository two hosts back up to.
const GROUPED: &str = include_str!("grouped.json");

/// A snapshot of restic 0.16, which kept no summary, in local time.
const OLD: &str = r#"[{"group_key":{"hostname":"nas","paths":["/srv"],"tags":null},"snapshots":[{"time":"2026-12-20T23:00:04.1+01:00","paths":["/srv"],"hostname":"nas","id":"aa","short_id":"aa"}]}]"#;

fn params(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn build(pairs: &[(&str, &str)], place: Place<'_>) -> Result<Restic, BuildError> {
    let map = params(pairs);
    let mut p = Params::new(crate::RESTIC, &map);
    let restic = Restic::from_params(&mut p, place)?;
    p.finish()?;
    Ok(restic)
}

fn error(pairs: &[(&str, &str)], place: Place<'_>) -> String {
    build(pairs, place).err().unwrap().to_string()
}

#[test]
fn repositories_are_local_or_a_known_storage() {
    use Backend::*;
    let backend = |text: &str| parse_repository(text).map(|(b, _)| b);
    let address = |text: &str| {
        parse_repository(text)
            .unwrap()
            .1
            .map(|(h, port)| monitorflow_sensors::port::target(&h, port))
    };
    assert_eq!(backend("/srv/restic"), Ok(Local));
    assert_eq!(address("/srv/restic"), None);
    assert_eq!(
        address("sftp:backup@nas.lan:/srv/restic"),
        Some("nas.lan:22".into())
    );
    assert_eq!(
        address("sftp://nas.lan:2222//srv/restic"),
        Some("nas.lan:2222".into())
    );
    assert_eq!(address("sftp:[fd00::5]:/srv"), Some("[fd00::5]:22".into()));
    assert_eq!(
        address("rest:https://backup.lan:8000/web-1/"),
        Some("backup.lan:8000".into())
    );
    assert_eq!(address("rest:http://10.0.0.9/"), Some("10.0.0.9:80".into()));
    assert_eq!(
        address("s3:s3.eu-west-3.amazonaws.com/bucket"),
        Some("s3.eu-west-3.amazonaws.com:443".into())
    );
    assert_eq!(
        address("s3:https://minio.lan:9000/bucket"),
        Some("minio.lan:9000".into())
    );
    assert_eq!(backend("b2:bucket:web-1"), Ok(B2));
    assert_eq!(backend("azure:container:/"), Ok(Azure));
    for bad in [
        "",
        "relative/path",
        "rclone:remote:path",
        "rclone::sftp,ssh='touch /tmp/x':/",
        "swift:container:/",
        "gs:bucket:/",
        "sftp:-oProxyCommand=id:/srv",
        "sftp:-x@nas:/srv",
        "sftp:a;b@nas:/srv",
        "rest:https://user:pw@backup.lan/",
        "rest:ftp://backup.lan/",
        "s3:https://minio.lan:0/bucket",
        "/srv/re\nstic",
        "b2:",
    ] {
        assert!(parse_repository(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn parameters_are_checked() {
    let local = [("repository", "/srv/restic"), ("password", "pw")];
    assert!(build(&local, Place::Check).is_ok());
    assert!(error(&[("password", "pw")], Place::Check).contains("`repository` is required"));
    assert!(
        error(&[("repository", "/srv/restic")], Place::Check).contains("`password` is required")
    );
    assert!(error(
        &[
            ("repository", "/srv"),
            ("password", "pw"),
            ("storage_user", "AKIA")
        ],
        Place::Check
    )
    .contains("not for a local or sftp repository"));
    let s3 = [("repository", "s3:s3.amazonaws.com/b"), ("password", "pw")];
    assert!(build(
        &[s3[0], s3[1], ("storage_user", "AKIA"), ("storage_key", "k")],
        Place::Check
    )
    .is_ok());
    // The key is sealed and may not be in the row the server checks.
    assert!(build(&[s3[0], s3[1], ("storage_user", "AKIA")], Place::Check).is_ok());
    assert!(error(&[s3[0], s3[1], ("storage_key", "k")], Place::Check)
        .contains("required with `storage_key`"));
    for ok in ["host", "host,paths,tags", "tags"] {
        assert!(
            build(&[local[0], local[1], ("group_by", ok)], Place::Check).is_ok(),
            "{ok}"
        );
    }
    for bad in ["paths,host", "host,host", "hostname", "host;id"] {
        assert!(
            error(&[local[0], local[1], ("group_by", bad)], Place::Check).contains("group_by"),
            "{bad}"
        );
    }
    assert!(error(&[local[0], local[1], ("tls", "off")], Place::Check).contains("tls"));
    assert!(error(&local, Place::Central).contains("not a probe"));
    assert!(error(&local, Place::Relay).contains("not a probe"));
}

#[test]
fn port_targets_bound_the_storage() {
    let targets = PortTargets::parse(&["nas.lan:22", "10.0.0.0/8"]).unwrap();
    let agent = Place::Agent(Some(&targets));
    let with = |repository: &str| build(&[("repository", repository), ("password", "pw")], agent);
    assert!(with("/srv/restic").is_ok());
    assert!(with("sftp:nas.lan:/srv").is_ok());
    assert!(with("rest:http://10.1.2.3:8000/").is_ok());
    assert!(with("sftp:other.lan:/srv")
        .unwrap_err()
        .to_string()
        .contains("port_targets"));
    assert!(with("b2:bucket:/")
        .unwrap_err()
        .to_string()
        .contains("cannot list"));
    let anywhere = Place::Agent(None);
    assert!(build(
        &[("repository", "b2:bucket:/"), ("password", "pw")],
        anywhere
    )
    .is_ok());
}

#[test]
fn each_group_is_a_job_named_after_its_host_and_paths() {
    let jobs = parse(GROUPED.as_bytes()).unwrap();
    let names: Vec<_> = jobs.iter().map(|j| j.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "db-2:/data/home",
            "web-1:/data/etc",
            "web-1:/data/etc,/data/home"
        ]
    );
    let web = &jobs[1];
    assert_eq!(
        web.labels,
        [("host", "web-1".into()), ("paths", "/data/etc".into())]
    );
    let run = web.last.as_ref().unwrap();
    assert_eq!(run.outcome, Outcome::Succeeded);
    assert_eq!(run.written_bytes, Some(915.0));
    assert!((run.duration_seconds.unwrap() - 1.1436).abs() < 0.001);
    assert!((run.ended - 1_797_819_059.802).abs() < 0.001);
    assert_eq!(web.last_success, web.last);
}

#[test]
fn snapshots_without_a_summary_have_no_duration_nor_size() {
    let jobs = parse(OLD.as_bytes()).unwrap();
    let run = jobs[0].last_success.as_ref().unwrap();
    // 23:00:04.1 at +01:00 is 22:00:04.1 UTC.
    assert!((run.ended - 1_797_804_004.1).abs() < 0.001);
    assert_eq!((run.duration_seconds, run.written_bytes), (None, None));
    let tags = r#"[{"group_key":{"hostname":"","paths":null,"tags":["db","daily"]},"snapshots":[{"time":"2026-12-20T22:00:00Z"}]},{"group_key":{"hostname":"x"},"snapshots":[]}]"#;
    let jobs = parse(tags.as_bytes()).unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].name, "[db,daily]");
    for bad in [
        "",
        "{}",
        "[{\"snapshots\":[]}]",
        r#"[{"group_key":{},"snapshots":[{"time":"soon"}]}]"#,
    ] {
        assert_eq!(
            parse(bad.as_bytes()).unwrap_err().reason,
            Reason::Protocol,
            "{bad}"
        );
    }
}

#[test]
fn failures_say_why() {
    let wrong = failure(
        Some(12),
        "{\"message_type\":\"exit_error\",\"code\":12,\"message\":\"Fatal: wrong password or no key found\"}\n",
    );
    assert_eq!(wrong.reason, Reason::Login);
    assert_eq!(wrong.error, "Fatal: wrong password or no key found");
    let missing = failure(
        Some(10),
        "{\"message_type\":\"exit_error\",\"code\":10,\"message\":\"Fatal: repository does not exist: unable to open config file: stat /nope/config: no such file or directory\\nIs there a repository at the following location?\\n/nope\"}",
    );
    assert_eq!(missing.reason, Reason::Connect);
    assert!(
        missing.error.ends_with("no such file or directory"),
        "{}",
        missing.error
    );
    let denied = failure(
        Some(1),
        "List(key) failed: open /repo/keys: permission denied\n{\"message_type\":\"exit_error\",\"code\":1,\"message\":\"Fatal: open /repo/keys: permission denied\"}\n",
    );
    assert_eq!(denied.reason, Reason::Permission);
    let old = failure(
        Some(1),
        "Load(<key/abc>) returned error\nFatal: wrong password or no key found\n",
    );
    assert_eq!(
        (old.reason, old.error.as_str()),
        (Reason::Login, "Fatal: wrong password or no key found")
    );
    assert_eq!(failure(None, "").error, "restic was stopped by a signal");
}

#[cfg(unix)]
mod running {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use super::*;
    use crate::tests::{another_password, password};

    /// A restic that answers like the real one when given the expected
    /// arguments and password.
    fn fake(dir: &std::path::Path, answer: &str, password: &str) -> std::path::PathBuf {
        let path = dir.join("restic");
        let body = format!(
            "#!/bin/sh\n\
             [ \"$RESTIC_PASSWORD\" = '{password}' ] || {{ echo '{{\"message_type\":\"exit_error\",\"code\":12,\"message\":\"Fatal: wrong password or no key found\"}}' >&2; exit 12; }}\n\
             [ \"$*\" = 'snapshots --json --no-lock --no-cache --latest 1 --group-by host,paths' ] || {{ echo \"Fatal: bad arguments $*\" >&2; exit 1; }}\n\
             [ \"$RESTIC_REPOSITORY\" = 's3:s3.amazonaws.com/b' ] && [ \"$AWS_ACCESS_KEY_ID\" = AKIA ] && [ \"$AWS_SECRET_ACCESS_KEY\" = k3y ] || {{ echo \"Fatal: unexpected $RESTIC_REPOSITORY\" >&2; exit 1; }}\n\
             cat <<'EOF'\n{answer}\nEOF\n"
        );
        monitorflow_sensors::testing::write_executable(&path, &body, 0o755);
        path
    }

    async fn collect(program: std::path::PathBuf, password: &str) -> Vec<Sample> {
        let mut restic = build(
            &[
                ("repository", "s3:s3.amazonaws.com/b"),
                ("password", password),
                ("storage_user", "AKIA"),
                ("storage_key", "k3y"),
            ],
            Place::Agent(None),
        )
        .unwrap();
        restic.program = Some(program);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        restic.collect(deadline).await.unwrap()
    }

    fn folder() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }

    #[tokio::test]
    async fn a_repository_reads_as_one_job_per_group() {
        let dir = folder();
        let samples = collect(fake(dir.path(), GROUPED, password()), password()).await;
        let up = samples.iter().find(|s| s.sensor == "up").unwrap();
        assert_eq!(up.value, 1.0);
        let jobs = samples.iter().find(|s| s.sensor == "jobs").unwrap();
        assert_eq!(jobs.value, 3.0);
        let written: Vec<_> = samples
            .iter()
            .filter(|s| s.sensor == "job_written_bytes")
            .map(|s| (s.instance.as_str(), s.value))
            .collect();
        assert_eq!(
            written,
            [
                ("db-2:/data/home", 550.0),
                ("web-1:/data/etc", 915.0),
                ("web-1:/data/etc,/data/home", 301341.0)
            ]
        );
        assert!(samples
            .iter()
            .filter(|s| s.sensor == "job_status")
            .all(|s| s.value == 0.0));
    }

    #[tokio::test]
    async fn a_wrong_password_is_a_login_failure_without_the_password() {
        let dir = folder();
        let samples = collect(fake(dir.path(), GROUPED, password()), &another_password()).await;
        assert_eq!(samples.len(), 1);
        let up = &samples[0];
        assert_eq!((up.sensor.as_str(), up.value), ("up", 0.0));
        assert_eq!(up.labels["reason"], "login");
        assert_eq!(up.labels["error"], "Fatal: wrong password or no key found");
    }

    #[tokio::test]
    async fn secrets_quoted_back_are_scrubbed() {
        let dir = folder();
        let path = dir.path().join("restic");
        monitorflow_sensors::testing::write_executable(
            &path,
            "#!/bin/sh\necho \"Fatal: cannot use $RESTIC_PASSWORD and $AWS_SECRET_ACCESS_KEY\" >&2\nexit 1\n",
            0o755,
        );
        let samples = collect(path, password()).await;
        assert_eq!(samples[0].labels["error"], "Fatal: cannot use *** and ***");
    }

    #[tokio::test]
    async fn a_missing_restic_says_so() {
        let mut restic = build(
            &[("repository", "/srv"), ("password", "pw")],
            Place::Agent(None),
        )
        .unwrap();
        restic.program = Some("/nonexistent/restic".into());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let samples = restic.collect(deadline).await.unwrap();
        assert_eq!(samples[0].labels["reason"], "not_installed");
    }
}

#[test]
fn the_password_and_storage_key_are_sealed_together() {
    let given = params(&[("password", "pw"), ("storage_key", "sk")]);
    let sealed = crate::seal_form(crate::RESTIC, &given);
    let mut opened = params(&[("repository", "s3:s3.example.com/backups")]);
    crate::open_into(crate::RESTIC, &sealed, &mut opened);
    assert_eq!(opened.get("password").map(String::as_str), Some("pw"));
    assert_eq!(opened.get("storage_key").map(String::as_str), Some("sk"));
    // Without a storage key, only the password comes back.
    let sealed = crate::seal_form(crate::RESTIC, &params(&[("password", "pw")]));
    let mut opened = BTreeMap::new();
    crate::open_into(crate::RESTIC, &sealed, &mut opened);
    assert_eq!(opened.len(), 1);
    assert_eq!(crate::destination_params(crate::RESTIC), ["repository"]);
    assert_eq!(crate::destination_params(crate::REDIS), ["host", "port"]);
}
