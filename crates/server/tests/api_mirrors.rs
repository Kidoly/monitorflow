//! Mirror endpoints (ADR-0030) against a real PostgreSQL and a fake tool
//! runner: global administrators only, jobs started in the background,
//! busy and never-synced mirrors refused. Ignored without `DATABASE_URL`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use monitorflow_common::proto::v1::configure_sources::DnfRepository;
use monitorflow_common::proto::v1::ConfigureSources;
use monitorflow_common::redact::Secret;
use monitorflow_server::api::auth::CSRF_HEADER;
use monitorflow_server::api::users::{self, GrantScope};
use monitorflow_server::api::{self, ApiSettings, ApiState, Role};
use monitorflow_server::commands::{CommandStore, NewCommand};
use monitorflow_server::grpc::Registry;
use monitorflow_server::mirror::{
    store, Family, Invocation, Layout, MirrorSpec, Mirrors, Output, RunError, Runner,
};
use monitorflow_server::repositories::store as repositories;
use prost::Message;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

#[macro_use]
mod shared;

const PASSWORD: &str = "correct horse battery";

/// Succeeds at everything, knows one signing key, and waits while `hold`
/// is set.
#[derive(Default)]
struct FakeTools {
    hold: AtomicBool,
    broken: AtomicBool,
}

#[async_trait::async_trait]
impl Runner for FakeTools {
    async fn run(&self, invocation: &Invocation) -> Result<Output, RunError> {
        while self.hold.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        if self.broken.load(Ordering::SeqCst) {
            return Err(RunError::Tools(
                "the mirror tools are not running: gone".into(),
            ));
        }
        let line = invocation.to_string();
        let stdout = if line.contains("--list-secret-keys") {
            "sec:u:4096:1:X:1::::::scESC:\nfpr:::::::::FPR1:\n".into()
        } else {
            format!("ran {line}\n")
        };
        Ok(Output {
            success: true,
            status: "exit status: 0".into(),
            stdout,
            stderr: String::new(),
        })
    }
}

struct Harness {
    pool: PgPool,
    tools: Arc<FakeTools>,
    mirrors: Mirrors,
    _dir: tempfile::TempDir,
}

impl Harness {
    fn new(pool: &PgPool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let tools = Arc::new(FakeTools::default());
        let mirrors = Mirrors::new(pool.clone(), tools.clone(), Layout::new(dir.path()));
        Self {
            pool: pool.clone(),
            tools,
            mirrors,
            _dir: dir,
        }
    }

    async fn call(
        &self,
        method: &str,
        uri: &str,
        cookie: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let state = ApiState::new(
            self.pool.clone(),
            Registry::default(),
            ApiSettings::default(),
        )
        .with_mirrors(self.mirrors.clone());
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(CSRF_HEADER, "1")
            .header("content-type", "application/json")
            .header("cookie", cookie)
            .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
            .unwrap();
        let response = api::router(state).oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 22)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn user(&self, name: &str, role: Role, scope: GrantScope) -> String {
        users::create_user_with(
            &self.pool,
            name,
            &Secret::new(PASSWORD),
            role,
            scope,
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
        let response = api::router(state).oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response
            .headers()
            .get("set-cookie")
            .unwrap()
            .to_str()
            .unwrap();
        cookie.split(';').next().unwrap().to_owned()
    }

    /// Waits until the mirror has no running run.
    async fn settle(&self, mirror: Uuid) {
        for _ in 0..200 {
            let runs = store::runs(&self.pool, mirror, 1).await.unwrap();
            if runs.first().is_none_or(|r| r.finished_at.is_some()) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the mirror job did not finish");
    }
}

fn dnf(name: &str) -> MirrorSpec {
    MirrorSpec {
        name: name.into(),
        family: Family::Dnf,
        upstream_url: "https://dl.rockylinux.org/pub/rocky/9/BaseOS/x86_64/os/".into(),
        distribution: String::new(),
        components: vec![],
        architectures: vec![],
        sync_interval_s: Some(86_400),
        auto_snapshot: true,
        mode: Default::default(),
    }
}

db_tests! {
    #[sqlx::test]
    async fn a_distribution_is_added_from_the_catalog(pool: PgPool) {
        let h = Harness::new(&pool);
        let admin = h.user("root", Role::Administrator, GrantScope::Global).await;

        let (status, catalog) = h.call("GET", "/api/mirrors/catalog", &admin, None).await;
        assert_eq!(status, StatusCode::OK, "{catalog}");
        assert_eq!(catalog["tools"]["available"], true);
        assert!(catalog["disk"]["free_bytes"].as_u64().unwrap() > 0);
        let rocky = catalog["distributions"].as_array().unwrap().iter()
            .find(|d| d["id"] == "rocky-9").unwrap();
        assert_eq!((rocky["family"].as_str(), rocky["added"].as_bool()), (Some("dnf"), Some(false)));
        assert!(rocky["size_bytes"].as_u64().unwrap() > 1 << 30);
        // On demand (ADR-0142) is a fraction of it, and needs its indexes.
        let on_demand = rocky["on_demand_size_bytes"].as_u64().unwrap();
        assert!(on_demand * 5 < rocky["size_bytes"].as_u64().unwrap());
        assert!(rocky["index_bytes"].as_u64().unwrap() < on_demand);

        let add = Some(json!({"distribution": "rocky-9"}));
        let free = catalog["disk"]["free_bytes"].as_u64().unwrap();
        let (status, body) = h.call("POST", "/api/mirrors", &admin, add.clone()).await;
        if free < rocky["index_bytes"].as_u64().unwrap() {
            // A small test disk: refused in plain words, nothing created.
            assert_eq!(status, StatusCode::CONFLICT);
            assert!(body["error"].as_str().unwrap().contains("needs about"), "{body}");
            assert!(store::list(&pool).await.unwrap().is_empty());
            return;
        }
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let names: Vec<_> = body["mirrors"].as_array().unwrap().iter()
            .map(|m| m["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["rocky-9-baseos", "rocky-9-appstream"]);
        assert_eq!(body["mirrors"][0]["sync_interval_s"], 86_400);
        assert_eq!(body["mirrors"][0]["mode"], "on_demand", "the default");
        let due: Vec<_> = store::due(&pool).await.unwrap().into_iter().map(|m| m.name).collect();
        assert_eq!(due.len(), 2, "the scheduler starts them: {due:?}");

        let (status, _) = h.call("POST", "/api/mirrors", &admin, add).await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (_, catalog) = h.call("GET", "/api/mirrors/catalog", &admin, None).await;
        let rocky = catalog["distributions"].as_array().unwrap().iter()
            .find(|d| d["id"] == "rocky-9").unwrap();
        assert_eq!(rocky["added"], true);

        let (status, _) = h.call("POST", "/api/mirrors", &admin, Some(json!({"distribution": "beos-5"}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[sqlx::test]
    async fn without_the_tools_nothing_is_added_and_the_catalog_says_why(pool: PgPool) {
        let h = Harness::new(&pool);
        let admin = h.user("root", Role::Administrator, GrantScope::Global).await;
        h.tools.broken.store(true, Ordering::SeqCst);
        let (_, catalog) = h.call("GET", "/api/mirrors/catalog", &admin, None).await;
        assert_eq!(catalog["tools"]["available"], false);
        assert_eq!(catalog["tools"]["problem"], "the mirror tools are not running: gone");
        let (status, body) = h.call("POST", "/api/mirrors", &admin, Some(json!({"distribution": "debian-13"}))).await;
        assert_eq!((status, body["error"].as_str()), (StatusCode::CONFLICT, Some("the mirror tools are not running: gone")));
        assert!(store::list(&pool).await.unwrap().is_empty());
    }

    #[sqlx::test]
    async fn the_catalog_is_for_global_administrators(pool: PgPool) {
        let h = Harness::new(&pool);
        let customer = Uuid::from_u128(1);
        let admin = h.user("c", Role::Administrator, GrantScope::Customer(customer)).await;
        let (status, _) = h.call("GET", "/api/mirrors/catalog", &admin, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = h.call("POST", "/api/mirrors", &admin, Some(json!({"distribution": "debian-13"}))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[sqlx::test]
    async fn global_administrators_sync_and_snapshot(pool: PgPool) {
        let h = Harness::new(&pool);
        let admin = h.user("root", Role::Administrator, GrantScope::Global).await;
        let mirror = store::create(&pool, &dnf("rocky"), ("system", "test")).await.unwrap();
        let path = format!("/api/mirrors/{}", mirror.id);

        let (status, body) = h.call("GET", "/api/mirrors", &admin, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["mirrors"][0]["name"], "rocky");
        assert_eq!(body["mirrors"][0]["family"], "dnf");
        assert_eq!(body["mirrors"][0]["current_snapshot"], Value::Null);
        assert_eq!(body["mirrors"][0]["last_run"], Value::Null);

        let (status, body) = h.call("POST", &format!("{path}/snapshots"), &admin, Some(json!({}))).await;
        assert_eq!((status, body["error"].as_str()), (StatusCode::CONFLICT, Some("the mirror has no successful sync to snapshot")));

        // While a sync runs, another job of the mirror is refused.
        h.tools.hold.store(true, Ordering::SeqCst);
        let (status, run) = h.call("POST", &format!("{path}/sync"), &admin, None).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{run}");
        assert_eq!((run["kind"].as_str(), run["state"].as_str(), run["trigger"].as_str()), (Some("sync"), Some("running"), Some("manual")));
        assert!(run["requested_by"].as_str().unwrap().starts_with("user:"));
        let (status, _) = h.call("POST", &format!("{path}/sync"), &admin, None).await;
        assert_eq!(status, StatusCode::CONFLICT);
        h.tools.hold.store(false, Ordering::SeqCst);
        h.settle(mirror.id).await;

        let (status, body) = h.call("GET", &path, &admin, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["runs"][0]["state"], "succeeded", "{body}");
        assert!(body["runs"][0]["output"].as_str().unwrap().contains("$ reposync"));
        let auto = body["snapshots"][0]["name"].as_str().unwrap().to_owned();
        assert_eq!(body["current_snapshot"], auto.as_str());
        assert_eq!(body["last_run"]["id"], run["id"]);
        assert!(body["last_run"].get("output").is_none());

        let (status, run) = h.call("POST", &format!("{path}/snapshots"), &admin, Some(json!({ "name": "pinned" }))).await;
        assert_eq!((status, run["kind"].as_str()), (StatusCode::ACCEPTED, Some("snapshot")));
        h.settle(mirror.id).await;
        let (_, body) = h.call("GET", &path, &admin, None).await;
        assert_eq!(body["current_snapshot"], "pinned");
        assert_eq!(body["snapshots"][0]["state"], "published");
        for bad in [json!({ "name": "current" }), json!({ "name": "../x" }), json!({ "nom": "x" })] {
            let (status, _) = h.call("POST", &format!("{path}/snapshots"), &admin, Some(bad.clone())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        }
        let actions: Vec<String> = sqlx::query_scalar(
            "SELECT action FROM audit_log WHERE target_kind = 'mirror' AND actor_kind = 'user' ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(actions, ["mirror.sync", "mirror.snapshot"]);

        let unknown = format!("/api/mirrors/{}", Uuid::from_u128(7));
        assert_eq!(h.call("GET", &unknown, &admin, None).await.0, StatusCode::NOT_FOUND);
        assert_eq!(h.call("GET", "/api/mirrors/nope", &admin, None).await.0, StatusCode::NOT_FOUND);
        assert_eq!(h.call("POST", &format!("{unknown}/sync"), &admin, None).await.0, StatusCode::NOT_FOUND);
    }

    #[sqlx::test]
    async fn everyone_else_is_forbidden(pool: PgPool) {
        let h = Harness::new(&pool);
        let mirror = store::create(&pool, &dnf("rocky"), ("system", "test")).await.unwrap();
        let customer = Uuid::from_u128(1);
        let users = [
            h.user("viewer", Role::Viewer, GrantScope::Global).await,
            h.user("operator", Role::Operator, GrantScope::Global).await,
            h.user("customer-admin", Role::Administrator, GrantScope::Customer(customer)).await,
        ];
        let path = format!("/api/mirrors/{}", mirror.id);
        for cookie in &users {
            for (method, uri, body) in [
                ("GET", "/api/mirrors".to_owned(), None),
                ("GET", path.clone(), None),
                ("POST", format!("{path}/sync"), None),
                ("POST", format!("{path}/snapshots"), Some(json!({}))),
                ("DELETE", path.clone(), None),
            ] {
                assert_eq!(h.call(method, &uri, cookie, body).await.0, StatusCode::FORBIDDEN, "{method} {uri}");
            }
        }
        assert!(store::runs(&pool, mirror.id, 10).await.unwrap().is_empty());
        assert!(store::get(&pool, mirror.id).await.unwrap().unwrap().deleting_at.is_none());
    }

    #[sqlx::test]
    async fn any_vendor_repository_is_mirrored_with_its_own_key(pool: PgPool) {
        let h = Harness::new(&pool);
        let admin = h.user("root", Role::Administrator, GrantScope::Global).await;
        let customer: Uuid = sqlx::query_scalar("INSERT INTO customers (name) VALUES ('acme') RETURNING id")
            .fetch_one(&pool).await.unwrap();
        let local = h.user("local", Role::Administrator, GrantScope::Customer(customer)).await;
        let (armored, fingerprint) = monitorflow_common::openpgp::testing::key(1);
        let grafana = json!({
            "delivery": "mirror", "name": "Grafana", "family": "apt",
            "url": "https://apt.grafana.com", "suite": "stable", "components": ["main"],
            "key": { "armored": armored, "fingerprint": fingerprint },
        });

        // Shared by every customer: global administrators only, and one
        // tree a mirror can copy.
        let h = &h;
        let add = |cookie: String, body: Value| async move {
            h.call("POST", "/api/repositories", &cookie, Some(body)).await
        };
        assert_eq!(add(local.clone(), grafana.clone()).await.0, StatusCode::FORBIDDEN);
        let mut owned = grafana.clone();
        owned["customer_id"] = json!(customer);
        assert_eq!(add(admin.clone(), owned).await.0, StatusCode::BAD_REQUEST);
        let docker = json!({
            "delivery": "mirror", "name": "Docker", "family": "dnf",
            "url": "https://download.docker.com/linux/rhel/$releasever/$basearch/stable",
            "key": { "armored": armored, "fingerprint": fingerprint },
        });
        let (status, error) = add(admin.clone(), docker).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error["error"].as_str().unwrap().contains("dnf variables"), "{error}");

        let (status, created) = add(admin.clone(), grafana).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!((created["delivery"].as_str(), &created["customer_id"]), (Some("mirror"), &Value::Null));
        let mirror = format!("/api/mirrors/{}", created["mirror_id"].as_str().unwrap());
        let (status, detail) = h.call("GET", &mirror, &admin, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!((detail["name"].as_str(), detail["mode"].as_str()), (Some("grafana"), Some("on_demand")));
        assert_eq!(detail["upstream_keys"], json!([fingerprint]));
        let audited: Vec<String> = sqlx::query_scalar("SELECT action FROM audit_log WHERE action IN ('mirror.create', 'repository.create') ORDER BY id")
            .fetch_all(&pool).await.unwrap();
        assert_eq!(audited, ["mirror.create", "repository.create"]);

        // Every customer sees it; only global administrators change it,
        // and its source stays.
        let (_, list) = h.call("GET", "/api/repositories", &local, None).await;
        assert_eq!(list["repositories"][0]["slug"], "grafana");
        let path = format!("/api/repositories/{}", created["id"].as_str().unwrap());
        let rename = json!({ "name": "Grafana Labs" });
        assert_eq!(h.call("PATCH", &path, &local, Some(rename.clone())).await.0, StatusCode::FORBIDDEN);
        assert_eq!(h.call("PATCH", &path, &admin, Some(rename)).await.0, StatusCode::OK);
        let beta = json!({ "suite": "beta" });
        assert_eq!(h.call("PATCH", &path, &admin, Some(beta)).await.0, StatusCode::BAD_REQUEST);

        // Removing it removes its mirror.
        assert_eq!(h.call("DELETE", &path, &admin, None).await.0, StatusCode::NO_CONTENT);
        assert_eq!(h.call("GET", &path, &admin, None).await.0, StatusCode::NOT_FOUND);
        for _ in 0..500 {
            if h.call("GET", &mirror, &admin, None).await.0 == StatusCode::NOT_FOUND {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(h.call("GET", &mirror, &admin, None).await.0, StatusCode::NOT_FOUND);
    }

    #[sqlx::test]
    async fn a_mirrored_repository_with_a_login_is_copied_on_demand_only(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let h = Harness::new(&pool);
        let admin = h.user("root", Role::Administrator, GrantScope::Global).await;
        let (armored, fingerprint) = monitorflow_common::openpgp::testing::key(1);
        let pve = json!({
            "delivery": "mirror", "name": "Proxmox VE Enterprise", "slug": "pve-enterprise",
            "family": "apt", "url": "https://enterprise.proxmox.com/debian/pve",
            "suite": "trixie", "components": ["pve-enterprise"],
            "key": { "armored": armored, "fingerprint": fingerprint },
            "credentials": { "username": "pve1c-0123", "password": "s3cr3t" },
        });
        let h = &h;
        let send = |method: &'static str, path: String, body: Value| {
            let admin = admin.clone();
            async move { h.call(method, &path, &admin, Some(body)).await }
        };

        let mut full = pve.clone();
        full["mode"] = json!("full");
        let (status, error) = send("POST", "/api/repositories".into(), full).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error["error"].as_str().unwrap().contains("full mode"), "{error}");
        let mut clear = pve.clone();
        clear["url"] = json!("http://enterprise.proxmox.com/debian/pve");
        let (status, error) = send("POST", "/api/repositories".into(), clear).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error["error"].as_str().unwrap().contains("https"), "{error}");

        let (status, created) = send("POST", "/api/repositories".into(), pve).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(created["credentials"], true);
        let mirror = format!("/api/mirrors/{}", created["mirror_id"].as_str().unwrap());
        let (status, _) = send("PATCH", mirror.clone(), json!({ "mode": "full" })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // A renewed subscription: the next download reads it.
        let path = format!("/api/repositories/{}", created["id"].as_str().unwrap());
        let renewed = json!({ "credentials": { "username": "pve1c-4567", "password": "n3w" } });
        assert_eq!(send("PATCH", path.clone(), renewed).await.0, StatusCode::OK);
        let login = repositories::mirror_login(&pool, "pve-enterprise").await.unwrap().unwrap();
        assert_eq!((login.username.as_str(), login.password.as_str()), ("pve1c-4567", "n3w"));

        // Without a login, full mode is allowed again.
        assert_eq!(send("PATCH", path, json!({ "credentials": null })).await.0, StatusCode::OK);
        assert!(repositories::mirror_login(&pool, "pve-enterprise").await.unwrap().is_none());
        let (status, switched) = send("PATCH", mirror, json!({ "mode": "full" })).await;
        assert_eq!(status, StatusCode::OK, "{switched}");
    }

    #[sqlx::test]
    async fn a_global_administrator_deletes_a_mirror_nothing_uses(pool: PgPool) {
        let h = Harness::new(&pool);
        let admin = h.user("root", Role::Administrator, GrantScope::Global).await;
        let mirror = store::create(&pool, &dnf("rocky"), ("system", "test")).await.unwrap();
        let path = format!("/api/mirrors/{}", mirror.id);

        let (status, detail) = h.call("GET", &path, &admin, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(detail["deleting_at"], Value::Null);
        assert_eq!(detail["used_by"], json!({ "campaigns": [], "servers": [] }));

        let (status, answer) = h.call("DELETE", &path, &admin, None).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert!(answer["deleting_at"].is_string(), "{answer}");
        for _ in 0..500 {
            if h.call("GET", &path, &admin, None).await.0 == StatusCode::NOT_FOUND {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(h.call("GET", &path, &admin, None).await.0, StatusCode::NOT_FOUND);
        assert_eq!(h.call("DELETE", &path, &admin, None).await.0, StatusCode::NOT_FOUND);
        let (status, list) = h.call("GET", "/api/mirrors", &admin, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list["mirrors"], json!([]));
    }

    #[sqlx::test]
    async fn a_mirror_switches_modes_and_the_cache_cap_is_set(pool: PgPool) {
        let h = Harness::new(&pool);
        let admin = h.user("root", Role::Administrator, GrantScope::Global).await;
        let mirror = store::create(&pool, &dnf("rocky"), ("system", "test")).await.unwrap();
        let path = format!("/api/mirrors/{}", mirror.id);
        let (status, body) = h.call("PATCH", &path, &admin, Some(json!({"mode": "on_demand"}))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["mode"], "on_demand");
        let (status, _) = h.call("PATCH", &path, &admin, Some(json!({"mode": "partial"}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, body) = h.call("PATCH", &path, &admin, Some(json!({"mode": "full"}))).await;
        assert_eq!((status, body["mode"].as_str()), (StatusCode::OK, Some("full")));
        let changes: Vec<serde_json::Value> = sqlx::query_scalar(
            "SELECT details FROM audit_log WHERE action = 'mirror.mode' ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(changes.len(), 2);
        assert_eq!((changes[1]["from"].as_str(), changes[1]["to"].as_str()), (Some("on_demand"), Some("full")));

        let (status, cache) = h.call("GET", "/api/mirrors/cache", &admin, None).await;
        assert_eq!(status, StatusCode::OK, "{cache}");
        assert_eq!(cache["cap_set"], false);
        assert_eq!(cache["used_bytes"], 0);
        let (status, _) = h.call("PUT", "/api/mirrors/cache", &admin, Some(json!({"cap_bytes": 1}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let cap = 20u64 << 30;
        let (status, cache) = h.call("PUT", "/api/mirrors/cache", &admin, Some(json!({"cap_bytes": cap}))).await;
        assert_eq!(status, StatusCode::OK, "{cache}");
        assert_eq!((cache["cap_bytes"].as_u64(), cache["cap_set"].as_bool()), (Some(cap), Some(true)));
        let (_, cache) = h.call("PUT", "/api/mirrors/cache", &admin, Some(json!({"cap_bytes": null}))).await;
        assert_eq!(cache["cap_set"], false);

        // Removing it: no switching any more.
        let viewer = h.user("someone", Role::Viewer, GrantScope::Global).await;
        assert_eq!(h.call("PATCH", &path, &viewer, Some(json!({"mode": "full"}))).await.0, StatusCode::FORBIDDEN);
        sqlx::query("UPDATE mirrors SET deleting_at = now() WHERE id = $1").bind(mirror.id).execute(&pool).await.unwrap();
        assert_eq!(h.call("PATCH", &path, &admin, Some(json!({"mode": "on_demand"}))).await.0, StatusCode::CONFLICT);
    }

    #[sqlx::test]
    async fn a_mirror_being_deleted_says_so_and_starts_no_job(pool: PgPool) {
        let h = Harness::new(&pool);
        let admin = h.user("root", Role::Administrator, GrantScope::Global).await;
        let mirror = store::create(&pool, &dnf("rocky"), ("system", "test")).await.unwrap();
        let path = format!("/api/mirrors/{}", mirror.id);
        h.tools.hold.store(true, Ordering::SeqCst);
        assert_eq!(h.call("POST", &format!("{path}/sync"), &admin, None).await.0, StatusCode::ACCEPTED);
        // A job of another mirror keeps the deletion waiting. The sync's
        // own job may already have stopped: its watch looks once as its
        // tool starts, which can come after the request below.
        let other = store::create(&pool, &dnf("alma"), ("system", "test")).await.unwrap();
        let running = store::MirrorLock::try_acquire(&pool, other.id).await.unwrap().unwrap();

        assert_eq!(h.call("DELETE", &path, &admin, None).await.0, StatusCode::ACCEPTED);
        let (status, list) = h.call("GET", "/api/mirrors", &admin, None).await;
        assert_eq!(status, StatusCode::OK);
        let listed = list["mirrors"].as_array().unwrap().iter().find(|m| m["name"] == "rocky").unwrap();
        assert!(listed["deleting_at"].is_string(), "{list}");
        let (status, body) = h.call("POST", &format!("{path}/sync"), &admin, None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        running.release().await;

        // The job ends by the watch, not by its tool, and the rest follows.
        for _ in 0..1000 {
            if store::get(&pool, mirror.id).await.unwrap().is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(store::get(&pool, mirror.id).await.unwrap(), None);
    }

    #[sqlx::test]
    async fn a_mirror_in_use_is_refused_with_what_uses_it(pool: PgPool) {
        let h = Harness::new(&pool);
        let admin = h.user("root", Role::Administrator, GrantScope::Global).await;
        let mirror = store::create(&pool, &dnf("rocky"), ("system", "test")).await.unwrap();
        let path = format!("/api/mirrors/{}", mirror.id);
        let customer: Uuid = sqlx::query_scalar("INSERT INTO customers (name) VALUES ('c') RETURNING id")
            .fetch_one(&pool).await.unwrap();
        let site: Uuid = sqlx::query_scalar("INSERT INTO sites (name, customer_id) VALUES ('s', $1) RETURNING id")
            .bind(customer).fetch_one(&pool).await.unwrap();
        let server: Uuid = sqlx::query_scalar(
            "INSERT INTO servers (peer_id, site_id, hostname, os_family)
             VALUES ('web-01', $1, 'web-01', 'rhel') RETURNING id",
        )
        .bind(site).fetch_one(&pool).await.unwrap();
        let spec = ConfigureSources {
            dnf: vec![DnfRepository {
                mirror: "rocky".into(),
                snapshot: "current".into(),
                ..DnfRepository::default()
            }],
            ..ConfigureSources::default()
        };
        CommandStore::enqueue_in(&pool, &NewCommand {
            server_id: server,
            kind: "configure_sources".into(),
            payload: spec.encode_to_vec(),
            ttl: Duration::from_secs(3600),
            requested_by: None,
            campaign_id: None,
        })
        .await
        .unwrap();

        let (status, body) = h.call("DELETE", &path, &admin, None).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["error"], "rocky is still used by 1 server (web-01)", "{body}");
        let (_, detail) = h.call("GET", &path, &admin, None).await;
        assert_eq!(detail["deleting_at"], Value::Null);
        assert_eq!(detail["used_by"]["servers"][0]["hostname"], "web-01");
        assert_eq!(detail["used_by"]["servers"][0]["id"], server.to_string());
    }
}
