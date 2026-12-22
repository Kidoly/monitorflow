//! Server update endpoints (ADR-0056) against a real PostgreSQL, a
//! directory standing in for the updater's volume and an HTTP server
//! serving signed releases. Ignored without `DATABASE_URL`.

use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use jiff::SignedDuration;
use monitorflow_common::redact::Secret;
use monitorflow_common::release::{sha256, PublicKey};
use monitorflow_common::server_update::backup::{
    file_name, BackupFile, BackupKind, BackupRun, BackupState, Backups,
};
use monitorflow_common::server_update::channel::Channel;
use monitorflow_common::server_update::database::{DatabaseUpgrade, DatabaseUpgradeState};
use monitorflow_common::server_update::{Running, Status, Step, UpdateRun, UpdateState};
use monitorflow_common::time::Timestamp;
use monitorflow_server::agent_releases::ReleaseCache;
use monitorflow_server::api::auth::CSRF_HEADER;
use monitorflow_server::api::server_update::ServerUpdateSettings;
use monitorflow_server::api::users::{self, GrantScope};
use monitorflow_server::api::{self, ApiSettings, ApiState, Role};
use monitorflow_server::grpc::Registry;
use monitorflow_server::release_check;
use monitorflow_server::server_auto_update::{self, Outcome};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{json, Value};
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;

const PASSWORD: &str = "correct horse battery";
const NEWER: &str = "99.0.0";
const AGENT: &str = "monitorflow-agent-linux-x86_64";

#[macro_use]
mod shared;

fn image(name: &str) -> String {
    format!("registry.test/monitorflow-{name}@sha256:{}", "a".repeat(64))
}

/// A signed release of `version` in a directory, and the key that trusts
/// it.
fn release(version: &str) -> (TempDir, PublicKey) {
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let mut der = vec![
        0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
    ];
    der.extend_from_slice(pair.public_key().as_ref());
    let dir = TempDir::new().unwrap();
    let images = json!({"version": version, "images": {
        "server": image("server"), "web": image("web"), "updater": image("updater")}});
    let files = [
        ("VERSION", format!("{version}\n").into_bytes()),
        ("images.json", images.to_string().into_bytes()),
        // Past the API's usual body limit, as real binaries are.
        (AGENT, vec![b'x'; 256 * 1024]),
    ];
    let mut sums = String::new();
    for (name, bytes) in &files {
        std::fs::write(dir.path().join(name), bytes).unwrap();
        let hex: String = sha256(bytes).iter().map(|b| format!("{b:02x}")).collect();
        sums.push_str(&format!("{hex}  {name}\n"));
    }
    std::fs::write(dir.path().join("SHA256SUMS"), &sums).unwrap();
    std::fs::write(
        dir.path().join("SHA256SUMS.sig"),
        pair.sign(sums.as_bytes()).as_ref(),
    )
    .unwrap();
    (dir, PublicKey::from_spki(&der).unwrap())
}

/// Serves `dir` at `http://…/mf/`.
async fn serve(dir: PathBuf) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = axum::Router::new().route(
        "/mf/{name}",
        axum::routing::get(
            move |axum::extract::Path(name): axum::extract::Path<String>| {
                let path = dir.join(name);
                async move { std::fs::read(path).map_err(|_| StatusCode::NOT_FOUND) }
            },
        ),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}/mf")
}

struct Harness {
    pool: PgPool,
    settings: ApiSettings,
    volume: TempDir,
}

impl Harness {
    fn new(pool: &PgPool, source: &str, keys: Vec<PublicKey>) -> Self {
        let volume = TempDir::new().unwrap();
        std::fs::create_dir(volume.path().join("inbox")).unwrap();
        std::fs::create_dir(volume.path().join("backups")).unwrap();
        let settings = ApiSettings {
            server_update: ServerUpdateSettings {
                dir: Some(volume.path().to_owned()),
                backup_dir: Some(volume.path().join("backups")),
                source: source.into(),
                keys,
                client: reqwest::Client::new(),
            },
            ..ApiSettings::default()
        };
        Self {
            pool: pool.clone(),
            settings,
            volume,
        }
    }

    fn dir(&self) -> &Path {
        self.volume.path()
    }

    /// What the updater would write.
    fn write_status(&self, age_s: i64, update: Option<UpdateRun>) {
        self.write_full_status(age_s, update, Backups::default());
    }

    fn write_full_status(&self, age_s: i64, update: Option<UpdateRun>, backups: Backups) {
        self.write_status_with(age_s, update, backups, None);
    }

    fn write_status_with(
        &self,
        age_s: i64,
        update: Option<UpdateRun>,
        backups: Backups,
        database: Option<DatabaseUpgrade>,
    ) {
        let status = Status {
            updater_version: "0.1.0".into(),
            heartbeat_at: Timestamp::now() - SignedDuration::from_secs(age_s),
            running: Some(Running {
                version: monitorflow_common::VERSION.into(),
                server_image: None,
                web_image: Some(image("web")),
                updater_image: None,
                database: Some("19.0".into()),
            }),
            update,
            backups,
            retention: None,
            database,
        };
        std::fs::write(
            self.dir().join("status.json"),
            serde_json::to_vec(&status).unwrap(),
        )
        .unwrap();
    }

    async fn call(
        &self,
        method: &str,
        uri: &str,
        cookie: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let (status, _, bytes) = self.call_raw(method, uri, cookie, body).await;
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn call_raw(
        &self,
        method: &str,
        uri: &str,
        cookie: &str,
        body: Option<Value>,
    ) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let state = ApiState::new(
            self.pool.clone(),
            Registry::default(),
            self.settings.clone(),
        );
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(CSRF_HEADER, "1")
            .header("content-type", "application/json")
            .header("cookie", cookie)
            .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
            .unwrap();
        // As served: `/api` and the public `/api/v1`.
        let response = api::v1::app(state).oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 22)
            .await
            .unwrap();
        (status, headers, bytes.to_vec())
    }

    /// Posts `names` from `dir` as the web page does, with a stray file.
    async fn upload(&self, cookie: &str, dir: &Path, names: &[&str]) -> (StatusCode, Value) {
        let mut body = Vec::new();
        for name in names.iter().chain(&["notes.txt"]) {
            let head = format!(
                "--xx\r\ncontent-disposition: form-data; name=\"files\"; filename=\"{name}\"\r\n\r\n"
            );
            body.extend_from_slice(head.as_bytes());
            body.extend_from_slice(&std::fs::read(dir.join(name)).unwrap_or_default());
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(b"--xx--\r\n");
        let state = ApiState::new(
            self.pool.clone(),
            Registry::default(),
            self.settings.clone(),
        );
        let request = Request::builder()
            .method("POST")
            .uri("/api/agent-releases/import")
            .header(CSRF_HEADER, "1")
            .header("content-type", "multipart/form-data; boundary=xx")
            .header("cookie", cookie)
            .body(Body::from(body))
            .unwrap();
        // As served: `/api` and the public `/api/v1`.
        let response = api::v1::app(state).oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 22)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// Imports go to a cache of this harness, trusting `key`.
    fn with_cache(mut self, key: PublicKey) -> Self {
        let mirror = self.volume.path().join("mirror");
        self.settings.agent_releases.cache = ReleaseCache::in_mirror_dir(&mirror);
        self.settings.agent_releases.keys = vec![key];
        self
    }

    fn cached(&self) -> Vec<String> {
        let cache = &self.settings.agent_releases.cache;
        let versions = cache.versions().unwrap();
        versions.iter().map(ToString::to_string).collect()
    }

    /// Nothing but versions is left in the cache.
    fn assert_no_leftovers(&self) {
        let cache = &self.settings.agent_releases.cache;
        let names: Vec<_> = std::fs::read_dir(cache.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert!(names.iter().all(|n| !n.starts_with('.')), "{names:?}");
    }

    async fn user(&self, name: &str, role: Role) -> String {
        users::create_user_with(
            &self.pool,
            name,
            &Secret::new(PASSWORD),
            role,
            GrantScope::Global,
            "test",
        )
        .await
        .unwrap();
        let state = ApiState::new(
            self.pool.clone(),
            Registry::default(),
            ApiSettings::default(),
        );
        let request = Request::builder()
            .method("POST")
            .uri("/api/auth/login")
            .header(CSRF_HEADER, "1")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "username": name, "password": PASSWORD }).to_string(),
            ))
            .unwrap();
        // As served: `/api` and the public `/api/v1`.
        let response = api::v1::app(state).oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response
            .headers()
            .get("set-cookie")
            .unwrap()
            .to_str()
            .unwrap();
        cookie.split(';').next().unwrap().to_owned()
    }
}

fn run(state: UpdateState) -> UpdateRun {
    UpdateRun {
        id: "r0".into(),
        from: Some("0.0.9".into()),
        to: monitorflow_common::VERSION.into(),
        requested_by: "root".into(),
        state,
        steps: vec![],
        error: None,
        backup: Some("monitorflow-0.0.9-to-x.dump".into()),
        migrated: false,
        started_at: Timestamp::now(),
        finished_at: None,
    }
}

db_tests! {
    #[sqlx::test]
    async fn only_global_administrators_see_and_start_updates(pool: PgPool) {
        let h = Harness::new(&pool, "http://127.0.0.1:9/mf", vec![]);
        let viewer = h.user("viewer", Role::Viewer).await;
        for (method, uri) in [
            ("GET", "/api/server-update"),
            ("POST", "/api/server-update/check"),
            ("POST", "/api/server-update"),
            ("PUT", "/api/server-update/automatic"),
        ] {
            let body = (method == "POST").then(|| json!({ "version": NEWER }));
            let (status, _) = h.call(method, uri, &viewer, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
        }
        let (status, _) = h.call("GET", "/api/server-update", "", None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test]
    async fn the_status_is_the_updaters(pool: PgPool) {
        let h = Harness::new(&pool, "http://127.0.0.1:9/mf", vec![]);
        let admin = h.user("root", Role::Administrator).await;
        let (status, body) = h.call("GET", "/api/server-update", &admin, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["running_version"], monitorflow_common::VERSION);
        assert_eq!(body["enabled"], true);
        assert_eq!(body["updater"], Value::Null);
        assert_eq!(body["requested"], false);
        assert_eq!(body["milestones"], json!([]));

        let mut done = run(UpdateState::RolledBack);
        done.migrated = true;
        let at = Timestamp::now();
        done.steps = ["release 0.1.0 verified: server a, web b, updater c", "images pulled", "the new version did not start"]
            .map(|message| Step { at, message: message.into() })
            .to_vec();
        h.write_status(10, Some(done));
        let (_, body) = h.call("GET", "/api/server-update", &admin, None).await;
        // The milestones reached, in order, told from the updater's steps.
        let milestones: Vec<(&str, bool)> = body["milestones"].as_array().unwrap().iter()
            .map(|m| (m["kind"].as_str().unwrap(), m["done_at"].is_string()))
            .collect();
        assert_eq!(milestones, [
            ("verified", true), ("images_pulled", true), ("backed_up", false),
            ("database_migrated", false), ("server_restarted", false), ("agents_ready", false),
        ]);
        assert_eq!(body["updater"]["alive"], true);
        assert_eq!(body["updater"]["running"]["web_image"], image("web"));
        assert_eq!(body["updater"]["running"]["database"], "19.0");
        assert_eq!(body["update"]["state"], "rolled_back");
        assert_eq!(body["update"]["migrated"], true);
        assert_eq!(body["database"], Value::Null);

        // A move of the database to PostgreSQL 19 (ADR-0196), as the
        // updater reports it.
        let finished = Timestamp::now();
        h.write_status_with(10, None, Backups::default(), Some(DatabaseUpgrade {
            from: 17,
            to: 19,
            state: DatabaseUpgradeState::Succeeded,
            error: None,
            backup: Some("monitorflow-backup-20261208T200000Z-update.tar.gz".into()),
            tables_checked: 120,
            rows_checked: 48_000,
            previous_volume: Some("monitorflow_pgdata".into()),
            previous_kept_until: Some(finished + SignedDuration::from_hours(7 * 24)),
            started_at: finished - SignedDuration::from_mins(3),
            finished_at: Some(finished),
        }));
        let (_, body) = h.call("GET", "/api/server-update", &admin, None).await;
        assert_eq!(body["database"]["state"], "succeeded");
        assert_eq!((body["database"]["from"].as_u64(), body["database"]["to"].as_u64()), (Some(17), Some(19)));
        assert_eq!(body["database"]["previous_volume"], "monitorflow_pgdata");
        assert_eq!(body["database"]["rows_checked"], 48_000);

        h.write_status(3600, None);
        let (_, body) = h.call("GET", "/api/server-update", &admin, None).await;
        assert_eq!(body["updater"]["alive"], false);

        let mut off = Harness::new(&pool, "http://127.0.0.1:9/mf", vec![]);
        off.settings.server_update.dir = None;
        let (_, body) = off.call("GET", "/api/server-update", &admin, None).await;
        assert_eq!(body["enabled"], false);
    }

    #[sqlx::test]
    async fn checks_verify_the_latest_release_and_say_what_changes(pool: PgPool) {
        let (files, key) = release(NEWER);
        let url = serve(files.path().to_owned()).await;
        let h = Harness::new(&pool, &url, vec![key.clone()]);
        h.write_status(5, None);
        let admin = h.user("root", Role::Administrator).await;
        let (status, body) = h.call("POST", "/api/server-update/check", &admin, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["reachable"], true);
        assert_eq!(body["error"], Value::Null);
        let latest = &body["latest"];
        assert_eq!(latest["version"], NEWER);
        assert_eq!(latest["newer"], true);
        assert_eq!(latest["release_notes_url"], Value::Null, "not GitHub");
        assert_eq!(latest["images"]["server"], image("server"));
        assert_eq!(latest["web_changes"], false, "the same web image runs");
        assert_eq!(latest["updater_changes"], true, "a local build runs");
        assert_eq!(latest["agent_release_cached"], false);

        // Another key signed it: no release is offered.
        let (_, other) = release(NEWER);
        let h = Harness::new(&pool, &url, vec![other]);
        let (_, body) = h.call("POST", "/api/server-update/check", &admin, None).await;
        assert_eq!((body["reachable"].clone(), body["latest"].clone()), (json!(true), Value::Null));
        assert!(body["error"].as_str().unwrap().contains("does not verify"), "{body}");

        // An offline server.
        let h = Harness::new(&pool, "http://127.0.0.1:9/mf", vec![key]);
        let (status, body) = h.call("POST", "/api/server-update/check", &admin, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["reachable"], false);
        assert!(body["error"].as_str().unwrap().contains("127.0.0.1:9"), "{body}");
    }

    #[sqlx::test]
    async fn starting_an_update_writes_one_audited_request(pool: PgPool) {
        let h = Harness::new(&pool, "http://127.0.0.1:9/mf", vec![]);
        let admin = h.user("root", Role::Administrator).await;
        let start = |version: &str| json!({ "version": version });

        let (status, body) = h.call("POST", "/api/server-update", &admin, Some(start(NEWER))).await;
        assert_eq!((status, body["error"].as_str()), (StatusCode::CONFLICT, Some("the updater is not running")));

        h.write_status(5, Some(run(UpdateState::Succeeded)));
        for (version, why) in [("0.0.1", "older"), (monitorflow_common::VERSION, "the same"), ("latest", "not a version")] {
            let (status, _) = h.call("POST", "/api/server-update", &admin, Some(start(version))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{why}");
        }
        let (status, _) = h.call("POST", "/api/server-update", &admin, Some(json!({ "version": NEWER, "image": "evil" }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (status, body) = h.call("POST", "/api/server-update", &admin, Some(start(NEWER))).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        let id = body["id"].as_str().unwrap().to_owned();
        let written: Value = serde_json::from_slice(&std::fs::read(h.dir().join("inbox/request.json")).unwrap()).unwrap();
        assert_eq!(written["id"], id.as_str());
        assert_eq!(written["version"], NEWER);
        assert_eq!(written["requested_by"], "root");

        // One at a time: while the request waits, and while it runs.
        let (status, _) = h.call("POST", "/api/server-update", &admin, Some(start(NEWER))).await;
        assert_eq!(status, StatusCode::CONFLICT);
        std::fs::remove_file(h.dir().join("inbox/request.json")).unwrap();
        h.write_status(5, Some(run(UpdateState::BackingUp)));
        let (status, _) = h.call("POST", "/api/server-update", &admin, Some(start(NEWER))).await;
        assert_eq!(status, StatusCode::CONFLICT);

        let (details,): (Value,) = sqlx::query_as("SELECT details FROM audit_log WHERE action = 'server.update'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(details["request_id"], id.as_str());
        assert_eq!(details["to"], NEWER);
        assert_eq!(details["from"], monitorflow_common::VERSION);

        let mut off = Harness::new(&pool, "http://127.0.0.1:9/mf", vec![]);
        off.settings.server_update.dir = None;
        let (status, _) = off.call("POST", "/api/server-update", &admin, Some(start(NEWER))).await;
        assert_eq!(status, StatusCode::CONFLICT);
    }

    #[sqlx::test]
    async fn the_history_keeps_each_update(pool: PgPool) {
        let h = Harness::new(&pool, "http://127.0.0.1:9/mf", vec![]);
        let admin = h.user("root", Role::Administrator).await;
        // Two updates from before the history, as the migration copies
        // them from the audit log: how they ended is not recorded.
        let current = monitorflow_common::VERSION;
        for (id, from, to, days) in [("old-1", "0.0.7", "0.0.8", 9), ("old-2", "0.0.8", current, 5)] {
            sqlx::query(
                "INSERT INTO server_updates (id, from_version, to_version, requested_by, state, started_at)
                 VALUES ($1, $2, $3, 'admin', 'unknown', now() - make_interval(days => $4))",
            )
            .bind(id).bind(from).bind(to).bind(days)
            .execute(&pool).await.unwrap();
        }
        let history = || async { h.call("GET", "/api/server-update/history", &admin, None).await };
        let results = |body: &Value| -> Vec<(String, String, bool)> {
            body["updates"].as_array().unwrap().iter()
                .map(|u| (u["to"].as_str().unwrap().to_owned(), u["result"].as_str().unwrap().to_owned(), u["inferred"].as_bool().unwrap()))
                .collect()
        };
        let row = |to: &str, result: &str, inferred: bool| (to.to_owned(), result.to_owned(), inferred);

        // The server runs what old-2 installed, which old-1 led to.
        let (status, body) = history().await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(results(&body), [row(current, "succeeded", true), row("0.0.8", "succeeded", true)]);

        // A request waits for the updater: in progress, by who asked.
        h.write_status(5, None);
        let (status, started) = h.call("POST", "/api/server-update", &admin, Some(json!({ "version": NEWER }))).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{started}");
        let id = started["id"].as_str().unwrap().to_owned();
        let (_, body) = history().await;
        assert_eq!(body["updates"][0]["id"], id.as_str());
        assert_eq!(body["updates"][0]["requested_by"], "root");
        assert_eq!(body["updates"][0]["from"], current);
        assert_eq!(results(&body)[0], row(NEWER, "in_progress", false));

        // The updater took it and rolled back: the history copies its run,
        // also when only the dispatcher reads the status.
        std::fs::remove_file(h.dir().join("inbox/request.json")).unwrap();
        let mut taken = run(UpdateState::RolledBack);
        taken.id = id.clone();
        taken.from = Some(current.into());
        taken.to = NEWER.into();
        taken.requested_by = "root".into();
        taken.error = Some("the new version did not start".into());
        taken.finished_at = Some(Timestamp::now());
        h.write_status(5, Some(taken));
        monitorflow_server::notify::backup::check(&pool, h.dir()).await.unwrap();
        let (_, body) = history().await;
        let newest = &body["updates"][0];
        assert_eq!(results(&body)[0], row(NEWER, "rolled_back", false));
        assert_eq!(newest["error"], "the new version did not start");
        assert!(newest["finished_at"].is_string());
        // It did not install `current` again: old-2 still stands inferred.
        assert_eq!(results(&body)[1], row(current, "succeeded", true));

        // An update from the command line has no request and no user.
        let mut cli = run(UpdateState::Succeeded);
        cli.id = "cli".into();
        cli.requested_by = String::new();
        cli.started_at = Timestamp::now() + SignedDuration::from_secs(1);
        h.write_status(5, Some(cli));
        let (_, body) = history().await;
        assert_eq!(body["updates"][0]["id"], "cli");
        assert_eq!(body["updates"][0]["requested_by"], Value::Null);
        assert_eq!(body["updates"].as_array().unwrap().len(), 4);

        // Bounded, and the same through the public API.
        let (_, body) = h.call("GET", "/api/server-update/history?limit=1", &admin, None).await;
        assert_eq!(body["updates"].as_array().unwrap().len(), 1);
        let (status, _) = h.call("GET", "/api/server-update/history?limit=201", &admin, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, v1) = h.call("GET", "/api/v1/server-update/history", &admin, None).await;
        assert_eq!(status, StatusCode::OK, "{v1}");
        assert_eq!(v1, history().await.1);
    }

    #[sqlx::test]
    async fn the_server_updates_itself_at_the_time_chosen(pool: PgPool) {
        let (files, key) = release(NEWER);
        let url = serve(files.path().to_owned()).await;
        let h = Harness::new(&pool, &url, vec![key]);
        let admin = h.user("root", Role::Administrator).await;
        let uri = "/api/v1/server-update/automatic";
        let set = |enabled: bool, time: &str, zone: &str| json!({ "enabled": enabled, "time": time, "time_zone": zone });
        let (_, body) = h.call("GET", "/api/server-update", &admin, None).await;
        assert_eq!(body["automatic"], json!({ "enabled": false, "time": "03:00", "time_zone": "UTC", "next_at": null }));

        for (time, zone) in [("25:00", "UTC"), ("3h", "UTC"), ("03:00", "Mars/Olympus")] {
            let (status, _) = h.call("PUT", uri, &admin, Some(set(true, time, zone))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{time} {zone}");
        }
        let mut off = Harness::new(&pool, &url, vec![]);
        off.settings.server_update.dir = None;
        let (status, _) = off.call("PUT", uri, &admin, Some(set(true, "03:00", "UTC"))).await;
        assert_eq!(status, StatusCode::CONFLICT, "no updater");

        let (status, body) = h.call("PUT", uri, &admin, Some(set(true, "04:30", "UTC"))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!((&body["enabled"], &body["time"], &body["time_zone"]), (&json!(true), &json!("04:30"), &json!("UTC")));
        let next: Timestamp = body["next_at"].as_str().unwrap().parse().unwrap();

        let running = release_check::running_version();
        let settings = &h.settings.server_update;
        let tick = |now: Timestamp| server_auto_update::tick(&pool, settings, &running, now);
        let minutes = SignedDuration::from_mins;
        let request = h.dir().join("inbox/request.json");

        // Not the time yet.
        h.write_status(5, None);
        assert_eq!(tick(next - minutes(1)).await.unwrap(), Outcome::Idle);
        // The updater does not answer: later in the hour, not lost.
        h.write_status(3600, None);
        assert_eq!(tick(next).await.unwrap(), Outcome::Retry("the updater is not running".into()));
        assert!(!request.exists());
        h.write_status(5, None);
        let newer: monitorflow_common::release::Version = NEWER.parse().unwrap();
        assert_eq!(tick(next + minutes(5)).await.unwrap(), Outcome::Requested(newer.clone()));
        let written: Value = serde_json::from_slice(&std::fs::read(&request).unwrap()).unwrap();
        assert_eq!((&written["version"], &written["requested_by"]), (&json!(NEWER), &json!("automatic-update")));
        let audited: Vec<(String, String)> = sqlx::query_as(
            "SELECT actor_kind, action FROM audit_log WHERE action LIKE 'server.%update' ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(audited, [
            ("user".to_owned(), "server.automatic_update".to_owned()),
            ("system".to_owned(), "server.update".to_owned()),
        ]);
        let (_, body) = h.call("GET", "/api/server-update/history", &admin, None).await;
        assert_eq!(body["updates"][0]["requested_by"], "automatic-update");
        // Once a day.
        std::fs::remove_file(&request).unwrap();
        assert_eq!(tick(next + minutes(6)).await.unwrap(), Outcome::Idle);

        // It was rolled back: the next night leaves it to a person.
        let mut undone = run(UpdateState::RolledBack);
        undone.id = written["id"].as_str().unwrap().into();
        undone.to = NEWER.into();
        h.write_status(5, Some(undone));
        let tomorrow = next + minutes(24 * 60);
        assert_eq!(tick(tomorrow).await.unwrap(), Outcome::RolledBackBefore(newer));
        assert!(!request.exists());

        // Off: never.
        let (_, body) = h.call("PUT", uri, &admin, Some(set(false, "04:30", "UTC"))).await;
        assert_eq!(body["next_at"], Value::Null);
        assert_eq!(tick(tomorrow + minutes(24 * 60)).await.unwrap(), Outcome::Idle);
    }

    #[sqlx::test]
    async fn an_up_to_date_server_is_left_alone(pool: PgPool) {
        let (files, key) = release(monitorflow_common::VERSION);
        let url = serve(files.path().to_owned()).await;
        let h = Harness::new(&pool, &url, vec![key.clone()]);
        let admin = h.user("root", Role::Administrator).await;
        let body = json!({ "enabled": true, "time": "04:30", "time_zone": "Europe/Paris" });
        let (_, body) = h.call("PUT", "/api/server-update/automatic", &admin, Some(body)).await;
        let next: Timestamp = body["next_at"].as_str().unwrap().parse().unwrap();
        h.write_status(5, None);
        let running = release_check::running_version();
        // The release source is down: tried again within the hour.
        let down = Harness::new(&pool, "http://127.0.0.1:9/mf", vec![key]);
        let outcome = server_auto_update::tick(&pool, &down.settings.server_update, &running, next).await.unwrap();
        assert!(matches!(outcome, Outcome::Retry(_)), "{outcome:?}");
        let settings = &h.settings.server_update;
        for expected in [Outcome::UpToDate, Outcome::Idle] {
            assert_eq!(server_auto_update::tick(&pool, settings, &running, next).await.unwrap(), expected);
        }
        assert!(!h.dir().join("inbox/request.json").exists());
    }

    #[sqlx::test]
    async fn the_history_starts_from_the_audit_log(pool: PgPool) {
        let h = Harness::new(&pool, "http://127.0.0.1:9/mf", vec![]);
        let admin = h.user("root", Role::Administrator).await;
        sqlx::query(
            "INSERT INTO audit_log (actor_kind, actor_id, action, details, occurred_at)
             SELECT 'user', id::text, 'server.update', $1, now() - interval '3 days' FROM users WHERE username = 'root'
             UNION ALL
             SELECT 'user', '00000000-0000-4000-8000-000000000000', 'server.update', $2, now() - interval '2 days'
             UNION ALL
             SELECT 'user', 'x', 'server.update', '{\"from\": \"0.0.1\"}', now()",
        )
        .bind(json!({ "request_id": "a1", "from": "0.0.7", "to": "0.0.8" }))
        .bind(json!({ "request_id": "a2", "from": "0.0.8", "to": "0.0.9" }))
        .execute(&pool)
        .await
        .unwrap();
        // The copy the migration makes, run again on these entries.
        let migration = include_str!("../migrations/20261211000000_server_updates.sql");
        let copy = &migration[migration.find("INSERT INTO server_updates").unwrap()..];
        sqlx::raw_sql(copy).execute(&pool).await.unwrap();
        sqlx::raw_sql(copy).execute(&pool).await.unwrap();
        let (_, body) = h.call("GET", "/api/server-update/history", &admin, None).await;
        let rows: Vec<(&str, &str, &Value, &str)> = body["updates"].as_array().unwrap().iter()
            .map(|u| (u["id"].as_str().unwrap(), u["to"].as_str().unwrap(), &u["requested_by"], u["result"].as_str().unwrap()))
            .collect();
        // Newest first; a user gone is not named; the first led to the second.
        assert_eq!(rows, [
            ("a2", "0.0.9", &Value::Null, "unknown"),
            ("a1", "0.0.8", &json!("root"), "succeeded"),
        ]);
    }

    #[sqlx::test]
    async fn backups_are_shown_requested_and_downloaded_by_global_administrators(pool: PgPool) {
        let h = Harness::new(&pool, "http://127.0.0.1:9/mf", vec![]);
        let admin = h.user("root", Role::Administrator).await;
        let viewer = h.user("viewer", Role::Viewer).await;
        let name = file_name(Timestamp::now(), BackupKind::Daily);
        for (method, uri) in [("GET", "/api/backups".to_owned()), ("POST", "/api/backups".to_owned()), ("GET", format!("/api/backups/{name}"))] {
            let (status, _, _) = h.call_raw(method, &uri, &viewer, None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
        }

        let (status, body) = h.call("POST", "/api/backups", &admin, None).await;
        assert_eq!((status, body["error"].as_str()), (StatusCode::CONFLICT, Some("the updater is not running")));

        std::fs::write(h.dir().join("backups").join(&name), b"archive").unwrap();
        let failed = BackupRun {
            id: "d1".into(),
            kind: BackupKind::Daily,
            requested_by: String::new(),
            state: BackupState::Failed,
            error: Some("pg_dump: connection refused".into()),
            warning: None,
            file: None,
            started_at: Timestamp::now(),
            finished_at: Some(Timestamp::now()),
        };
        let backups = Backups {
            last: Some(failed),
            last_success_at: Some(Timestamp::now()),
            next_at: Some(Timestamp::now()),
            files: vec![BackupFile { name: name.clone(), size: 7, created_at: Timestamp::now(), kind: BackupKind::Daily }],
        };
        h.write_full_status(5, None, backups.clone());
        let (status, body) = h.call("GET", "/api/backups", &admin, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!((body["enabled"].clone(), body["downloads"].clone(), body["updater_alive"].clone()), (json!(true), json!(true), json!(true)));
        assert_eq!(body["host_dir"], false);
        assert_eq!(body["keep"], 7);
        assert_eq!(body["last"]["state"], "failed");
        assert_eq!(body["last"]["error"], "pg_dump: connection refused");
        assert_eq!(body["files"][0]["name"], name.as_str());

        let (status, body) = h.call("POST", "/api/backups", &admin, None).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        let written: Value = serde_json::from_slice(&std::fs::read(h.dir().join("inbox/backup.json")).unwrap()).unwrap();
        assert_eq!((written["id"].as_str(), written["requested_by"].as_str()), (body["id"].as_str(), Some("root")));
        let (_, body) = h.call("GET", "/api/backups", &admin, None).await;
        assert_eq!(body["requested"], true);
        let (status, _) = h.call("POST", "/api/backups", &admin, None).await;
        assert_eq!(status, StatusCode::CONFLICT, "one at a time");

        let (status, headers, bytes) = h.call_raw("GET", &format!("/api/backups/{name}"), &admin, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(bytes, b"archive");
        assert_eq!(headers["content-disposition"], format!("attachment; filename=\"{name}\"").as_str());
        assert_eq!(headers["cache-control"], "no-store");
        for bad in ["status.json", "..%2Fstatus.json", "monitorflow-backup-20260101T000000Z-daily.tar.gz"] {
            let (status, _, _) = h.call_raw("GET", &format!("/api/backups/{bad}"), &admin, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{bad}");
        }
        let audited: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action IN ('server.backup', 'server.backup.download')")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(audited, 2);

        // A host directory (BACKUP_DIR) is root's alone (ADR-0129): the
        // server says so and serves nothing. Root reads it anyway.
        if !rustix::process::geteuid().is_root() {
            use std::os::unix::fs::PermissionsExt;
            let dir = h.dir().join("backups");
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
            let (_, body) = h.call("GET", "/api/backups", &admin, None).await;
            let (status, download) = h.call("GET", &format!("/api/backups/{name}"), &admin, None).await;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!((body["downloads"].clone(), body["host_dir"].clone()), (json!(false), json!(true)));
            assert_eq!(status, StatusCode::CONFLICT, "{download}");
            assert!(download["error"].as_str().unwrap().contains("BACKUP_DIR"), "{download}");
        }
    }

    #[sqlx::test]
    async fn the_release_check_tells_of_a_version_once(pool: PgPool) {
        let (files, key) = release(NEWER);
        let url = serve(files.path().to_owned()).await;
        let h = Harness::new(&pool, &url, vec![key.clone()]);
        let admin = h.user("root", Role::Administrator).await;
        let settings = &h.settings.server_update;
        let running = release_check::running_version();
        let told = || async {
            let rows: Vec<(Value,)> = sqlx::query_as(
                "SELECT details FROM notification_outbox WHERE event = 'update.available'",
            )
            .fetch_all(&pool)
            .await
            .unwrap();
            rows.into_iter().map(|r| r.0).collect::<Vec<_>>()
        };

        let (_, body) = h.call("GET", "/api/server-update", &admin, None).await;
        assert_eq!(body["available"], Value::Null);

        assert!(release_check::check(&pool, settings, Channel::Regular, &running).await);
        let events = told().await;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["release"]["version"], NEWER);
        assert_eq!(events[0]["release"]["running_version"], monitorflow_common::VERSION);
        let (_, body) = h.call("GET", "/api/server-update", &admin, None).await;
        assert_eq!(body["available"]["version"], NEWER);

        // Once per version, even after the outbox forgot it or from a
        // check by hand.
        sqlx::query("DELETE FROM notification_outbox").execute(&pool).await.unwrap();
        assert!(release_check::check(&pool, settings, Channel::Regular, &running).await);
        let (status, _) = h.call("POST", "/api/server-update/check", &admin, None).await;
        assert_eq!(status, StatusCode::OK);
        assert!(told().await.is_empty());

        // The running version catches up: the banner goes.
        let same: monitorflow_common::release::Version = NEWER.parse().unwrap();
        assert_eq!(release_check::available(&pool, &same).await.unwrap(), None);

        // A release that is no newer tells nobody, and replaces what the
        // source offered before.
        let (files, key) = release(monitorflow_common::VERSION);
        let url = serve(files.path().to_owned()).await;
        let current = Harness::new(&pool, &url, vec![key]);
        assert!(release_check::check(&pool, &current.settings.server_update, Channel::Regular, &running).await);
        assert!(told().await.is_empty());
        let (_, body) = h.call("GET", "/api/server-update", &admin, None).await;
        assert_eq!(body["available"], Value::Null);
    }

    #[sqlx::test]
    async fn a_failed_release_check_is_quiet(pool: PgPool) {
        let (files, _) = release(NEWER);
        let (_, other) = release(NEWER);
        let url = serve(files.path().to_owned()).await;
        let running = release_check::running_version();
        for h in [
            Harness::new(&pool, "http://127.0.0.1:9/mf", vec![other.clone()]),
            Harness::new(&pool, &url, vec![other.clone()]),
        ] {
            assert!(!release_check::check(&pool, &h.settings.server_update, Channel::Regular, &running).await);
        }
        assert_eq!(release_check::available(&pool, &running).await.unwrap(), None);
        let (count,): (i64,) = sqlx::query_as("SELECT count(*) FROM notification_outbox")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }

    #[sqlx::test]
    async fn releases_import_from_files_the_browser_uploads(pool: PgPool) {
        let (files, key) = release("0.3.0");
        let h = Harness::new(&pool, "http://127.0.0.1:9/mf", vec![]).with_cache(key);
        let viewer = h.user("viewer", Role::Viewer).await;
        let admin = h.user("root", Role::Administrator).await;
        let all = ["SHA256SUMS", "SHA256SUMS.sig", "VERSION", AGENT];

        let (status, _) = h.upload(&viewer, files.path(), &all).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, body) = h.upload(&admin, files.path(), &all[1..]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body["error"].as_str().unwrap().contains("SHA256SUMS:"), "{body}");

        let (status, body) = h.upload(&admin, files.path(), &all).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["version"], "0.3.0");
        assert!(body["missing"].as_array().unwrap().contains(&json!("install.sh")));
        assert_eq!(h.cached(), ["0.3.0"]);
        h.assert_no_leftovers();

        let (actor, target, details): (String, String, Value) = sqlx::query_as(
            "SELECT actor_id, target_id, details FROM audit_log
             WHERE action = 'agent_release.import'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(!actor.is_empty());
        assert_eq!(target, "0.3.0");
        assert_eq!(details["from"], "upload");
    }

    #[sqlx::test]
    async fn uploads_that_do_not_verify_leave_no_trace(pool: PgPool) {
        let (files, _) = release("0.3.0");
        let (_, other) = release("0.3.0");
        let h = Harness::new(&pool, "http://127.0.0.1:9/mf", vec![]).with_cache(other);
        let admin = h.user("root", Role::Administrator).await;
        let all = ["SHA256SUMS", "SHA256SUMS.sig", "VERSION", AGENT];
        let (status, body) = h.upload(&admin, files.path(), &all).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body["error"].as_str().unwrap().contains("not a genuine"), "{body}");
        assert!(h.cached().is_empty());
        h.assert_no_leftovers();
    }

    #[sqlx::test]
    async fn releases_import_from_a_url(pool: PgPool) {
        let (files, key) = release("0.3.0");
        let url = serve(files.path().to_owned()).await;
        let h = Harness::new(&pool, "http://127.0.0.1:9/mf", vec![]).with_cache(key);
        let admin = h.user("root", Role::Administrator).await;
        let import = "/api/agent-releases/import-url";

        let (status, body) = h.call("POST", import, &admin, Some(json!({ "url": "nope" }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body["error"].as_str().unwrap().contains("not a URL"));

        let (status, body) = h
            .call("POST", import, &admin, Some(json!({ "url": "http://127.0.0.1:9/mf" })))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body["error"].as_str().unwrap().contains("Could not download"), "{body}");

        // A directory without a release.
        let empty = TempDir::new().unwrap();
        let nothing = serve(empty.path().to_owned()).await;
        let (status, body) = h.call("POST", import, &admin, Some(json!({ "url": nothing }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body["error"].as_str().unwrap().contains("A release needs"), "{body}");

        let (status, body) = h
            .call("POST", import, &admin, Some(json!({ "url": format!("{url}/") })))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["version"], "0.3.0");
        assert_eq!(h.cached(), ["0.3.0"]);
        h.assert_no_leftovers();
    }
}
