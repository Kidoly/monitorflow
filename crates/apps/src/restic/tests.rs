use super::*;

/// `restic snapshots --json --no-lock --latest 1 --group-by host,paths`
/// of restic 0.18.1, on a repository two hosts back up to.
const GROUPED: &str = include_str!("grouped.json");

/// A snapshot of restic 0.16, which kept no summary, in local time.
const OLD: &str = r#"[{"group_key":{"hostname":"nas","paths":["/srv"],"tags":null},"snapshots":[{"time":"2026-12-20T23:00:04.1+01:00","paths":["/srv"],"hostname":"nas","id":"aa","short_id":"aa"}]}]"#;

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
