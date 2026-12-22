use super::*;

// What Proxmox Backup Server 3.4.9 answers a token with the `Audit` role
// on `/` and `RemoteAudit` on `/remote`, snapshots trimmed of their file
// lists. `store1` holds `host/web-1` (two backups) and `host/db-2`, whose
// next run was killed halfway; `store2` holds `host/mail-1` in namespace
// `clients`, and at its root what the sync job `s-pull` copied from
// `store1`. The sync job `s-broken` names a datastore that does not exist.
const DATASTORES: &str = include_str!("datastores.json");
const NAMESPACES: &str = include_str!("namespaces2.json");
const SNAPSHOTS_1: &str = include_str!("snapshots1.json");
const SNAPSHOTS_2: &str = include_str!("snapshots2.json");
const SNAPSHOTS_2_CLIENTS: &str = include_str!("snapshots2-clients.json");
/// `GET /nodes/localhost/tasks?typefilter=backup`.
const TASKS: &str = include_str!("tasks.json");
const SYNC: &str = include_str!("sync.json");
const VERIFY: &str = include_str!("verify.json");

fn listed(store: &str, ns: &str, json: &str) -> Listed {
    Listed {
        store: store.into(),
        ns: ns.into(),
        snapshots: data(json.as_bytes()).unwrap(),
    }
}

fn every() -> Vec<Listed> {
    vec![
        listed("store1", "", SNAPSHOTS_1),
        listed("store2", "", SNAPSHOTS_2),
        listed("store2", "clients", SNAPSHOTS_2_CLIENTS),
    ]
}

fn find<'a>(jobs: &'a [Job], name: &str) -> &'a Job {
    jobs.iter().find(|j| j.name == name).unwrap()
}

#[test]
fn answers_are_read() {
    let stores: Vec<Datastore> = data(DATASTORES.as_bytes()).unwrap();
    assert_eq!(
        stores.iter().map(|s| s.store.as_str()).collect::<Vec<_>>(),
        ["store1", "store2"]
    );
    let namespaces: Vec<Namespace> = data(NAMESPACES.as_bytes()).unwrap();
    assert_eq!(
        namespaces.iter().map(|n| n.ns.as_str()).collect::<Vec<_>>(),
        ["", "clients"]
    );
    let tasks: Vec<Task> = data(TASKS.as_bytes()).unwrap();
    assert_eq!(tasks.len(), 5);
    assert!(data::<Vec<Task>>(b"{\"data\": {}}").is_err());
    assert_eq!(
        data::<Vec<Datastore>>(b"authentication failed")
            .unwrap_err()
            .reason,
        Reason::Protocol
    );
    assert_eq!(
        upid_start("UPID:pbs:00000029:00538101:00000008:6B28A058:syncjob:x:root@pam:"),
        Some(1_797_824_600)
    );
    assert_eq!(upid_start("not a task"), None);
}

#[test]
fn each_backup_group_is_a_job_with_its_last_run() {
    let tasks: Vec<Task> = data(TASKS.as_bytes()).unwrap();
    let jobs = group_jobs(&every(), &tasks);
    let names: Vec<_> = jobs.iter().map(|j| j.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "store1/host/db-2",
            "store1/host/web-1",
            "store2/host/db-2",
            "store2/host/web-1",
            "store2/clients/host/mail-1"
        ]
    );
    // The newest backup, with the task that made it.
    let web = find(&jobs, "store1/host/web-1");
    let success = web.last_success.as_ref().unwrap();
    assert_eq!(
        (
            success.ended,
            success.duration_seconds,
            success.written_bytes
        ),
        (1_797_824_553.0, Some(1.0), Some(1_409_571.0))
    );
    assert_eq!(web.last, web.last_success);
    assert_eq!(
        web.labels,
        [
            ("datastore", "store1".to_owned()),
            ("type", "backup".to_owned())
        ]
    );
    // A run killed halfway left no snapshot: the last run failed.
    let db = find(&jobs, "store1/host/db-2");
    let last = db.last.as_ref().unwrap();
    assert_eq!(
        (last.outcome, last.ended),
        (Outcome::Failed, 1_797_824_563.0)
    );
    assert_eq!(
        last.message.as_deref(),
        Some("backup ended but finished flag is not set.")
    );
    assert_eq!(db.last_success.as_ref().unwrap().ended, 1_797_824_553.0);
    // A copy made by a sync job has no backup task: its own time.
    let copy = find(&jobs, "store2/host/web-1");
    let success = copy.last_success.as_ref().unwrap();
    assert_eq!(
        (success.ended, success.duration_seconds),
        (1_797_824_552.0, None)
    );
    let mail = find(&jobs, "store2/clients/host/mail-1");
    assert!(mail.labels.contains(&("namespace", "clients".to_owned())));
    assert_eq!(mail.last_success.as_ref().unwrap().ended, 1_797_824_562.0);
}

#[test]
fn a_backup_that_failed_its_verification_is_a_failed_run() {
    let mut store1 = listed("store1", "", SNAPSHOTS_1);
    for snapshot in &mut store1.snapshots {
        snapshot.verification = Some(Verification {
            state: "failed".into(),
        });
    }
    let jobs = group_jobs(&[store1], &[]);
    let web = find(&jobs, "store1/host/web-1");
    let last = web.last.as_ref().unwrap();
    assert_eq!(last.outcome, Outcome::Failed);
    assert!(last.message.as_deref().unwrap().contains("verification"));
    // The backup is there, so it still counts for its age.
    assert_eq!(web.last_success.as_ref().unwrap().ended, 1_797_824_552.0);
}

#[test]
fn a_group_in_two_namespaces_is_read_without_tasks() {
    let tasks: Vec<Task> = data(TASKS.as_bytes()).unwrap();
    let jobs = group_jobs(
        &[
            listed("store1", "", SNAPSHOTS_1),
            listed("store1", "copy", SNAPSHOTS_1),
        ],
        &tasks,
    );
    // Tasks name `store1:host/db-2` in either: neither gets them.
    let db = find(&jobs, "store1/host/db-2");
    assert_eq!(db.last, db.last_success);
    assert_eq!(db.last_success.as_ref().unwrap().duration_seconds, None);
}

#[test]
fn sync_and_verify_jobs_are_jobs_of_their_own() {
    let sync = scheduled_jobs("sync", &data::<Vec<Scheduled>>(SYNC.as_bytes()).unwrap());
    let pull = find(&sync, "sync/s-pull");
    assert_eq!(pull.last.as_ref().unwrap().outcome, Outcome::Succeeded);
    assert_eq!(pull.last, pull.last_success);
    assert_eq!(
        pull.labels,
        [
            ("datastore", "store2".to_owned()),
            ("type", "sync".to_owned())
        ]
    );
    let broken = find(&sync, "sync/s-broken");
    let last = broken.last.as_ref().unwrap();
    assert_eq!(last.outcome, Outcome::Failed);
    assert!(last
        .message
        .as_deref()
        .unwrap()
        .contains("no such datastore 'nope'"));
    assert_eq!(last.duration_seconds, Some(0.0));
    assert!(broken.last_success.is_none());
    let verify = scheduled_jobs(
        "verify",
        &data::<Vec<Scheduled>>(VERIFY.as_bytes()).unwrap(),
    );
    assert_eq!(verify.len(), 2);
    assert!(verify
        .iter()
        .all(|j| j.last.as_ref().unwrap().outcome == Outcome::Succeeded));
    // A job that never ran has no run yet.
    let new: Vec<Scheduled> = data(br#"{"data": [{"id": "v", "store": "s"}]}"#).unwrap();
    let new = scheduled_jobs("verify", &new);
    assert!(new[0].last.is_none() && new[0].last_success.is_none());
    // Warnings: the run succeeded, with its message.
    let warned: Vec<Scheduled> = data(
        br#"{"data": [{"id": "v", "store": "s", "last-run-state": "WARNINGS: 2", "last-run-endtime": 10}]}"#,
    )
    .unwrap();
    let warned = scheduled_jobs("verify", &warned);
    assert_eq!(warned[0].last.as_ref().unwrap().outcome, Outcome::Warning);
    assert!(warned[0].last_success.is_some());
}

fn build(pairs: &[(&str, &str)], place: Place<'_>) -> Result<Pbs, BuildError> {
    let map: std::collections::BTreeMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let mut p = Params::new(crate::PBS, &map);
    let pbs = Pbs::from_params(&mut p, place)?;
    p.finish()?;
    Ok(pbs)
}

fn error(pairs: &[(&str, &str)], place: Place<'_>) -> String {
    build(pairs, place).err().unwrap().to_string()
}

#[test]
fn parameters_are_checked() {
    let pbs = build(
        &[
            ("host", "pbs.example.com"),
            ("token", "6f1c-secret"),
            (
                "fingerprint",
                "8a:80:54:e6:64:1c:32:65:09:4d:64:c8:b7:5d:9f:01:73:28:9e:dc:2c:2e:15:44:8e:b4:0d:a5:b3:4d:31:c1",
            ),
        ],
        Place::Central,
    )
    .unwrap();
    assert_eq!(pbs.base, "https://pbs.example.com:8007/api2/json");
    assert!(pbs.authorization.is_sensitive());
    assert_eq!(
        pbs.authorization.to_str().unwrap(),
        "PBSAPIToken=monitorflow@pbs!monitorflow:6f1c-secret"
    );
    assert!(!format!("{pbs:?}").contains("6f1c-secret"));
    assert!(error(&[], Place::Relay).contains("token"));
    assert!(error(&[("token", "a b")], Place::Relay).contains("visible"));
    for bad in [
        "monitorflow@pbs",
        "monitorflow!x",
        "a@b!c:d",
        "@pbs!x",
        "a@pbs!",
    ] {
        assert!(
            error(&[("token", "t"), ("token_id", bad)], Place::Relay).contains("token_id"),
            "{bad}"
        );
    }
    assert!(build(
        &[("token", "t"), ("token_id", "root@pam!mon-1")],
        Place::Relay
    )
    .is_ok());
    assert!(error(&[("token", "t"), ("fingerprint", "ab")], Place::Relay).contains("SHA-256"));
    assert!(error(&[("token", "t")], Place::Agent(None)).contains("not by an agent"));
    // The central server never reaches a link-local address (ADR-0150);
    // a name is checked as it resolves.
    let metadata = [("token", "t"), ("host", "169.254.169.254")];
    assert!(error(&metadata, Place::Central).contains("link-local"));
    assert!(build(&metadata, Place::Relay).is_ok());
    assert!(error(&[("token", "t"), ("port", "0")], Place::Relay).contains("port"));
}

#[test]
fn the_token_is_sealed_alone() {
    assert_eq!(crate::secret_params(crate::PBS), ["token"]);
    let given = std::collections::BTreeMap::from([("token".to_owned(), "s3cret".to_owned())]);
    let sealed = crate::seal_form(crate::PBS, &given);
    assert_eq!(sealed, "s3cret");
    let mut opened = std::collections::BTreeMap::new();
    crate::open_into(crate::PBS, &sealed, &mut opened);
    assert_eq!(opened.get("token").map(String::as_str), Some("s3cret"));
    // A password stays a password.
    let mut opened = std::collections::BTreeMap::new();
    crate::open_into(crate::REDIS, "pw", &mut opened);
    assert_eq!(opened.get("password").map(String::as_str), Some("pw"));
}
