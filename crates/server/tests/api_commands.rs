//! Commands and package reports through the API (ADR-0031): who may queue
//! an update, what is stored and audited, listings and the package
//! inventory. Ignored without `DATABASE_URL`.

mod api_support;

use axum::http::StatusCode;
use monitorflow_common::proto::v1::package_manager_status::State;
use monitorflow_common::proto::v1::windows_update_source::{Automatic, Origin};
use monitorflow_common::proto::v1::{
    ApplyUpdates, Package, PackageManager, PackageManagerStatus, PackageReport, PackageScope,
    ThirdPartyPackage, WindowsUpdateSource,
};
use monitorflow_server::agent_releases::ReleaseCache;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::{ApiSettings, Role};
use monitorflow_server::commands::PackageStore;
use monitorflow_server::live_settings::Live;
use prost::Message;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

macro_rules! db_tests {
    ($($item:item)*) => {
        $(
            #[cfg_attr(
                not(db_tests),
                ignore = "DATABASE_URL is not set; run `docker compose -f deploy/docker-compose.dev.yml up -d postgres` and export DATABASE_URL from .env.example"
            )]
            $item
        )*
    };
}

struct Harness {
    pool: PgPool,
    customer: Uuid,
    site: Uuid,
    server: Uuid,
}

impl Harness {
    async fn new(pool: &PgPool) -> Self {
        let one = |sql: &'static str| sqlx::query_scalar::<_, Uuid>(sql);
        let customer = one("INSERT INTO customers (name) VALUES ('acme') RETURNING id")
            .fetch_one(pool)
            .await
            .unwrap();
        let site = one("INSERT INTO sites (name, customer_id) VALUES ('paris', $1) RETURNING id")
            .bind(customer)
            .fetch_one(pool)
            .await
            .unwrap();
        let server = one("INSERT INTO servers (peer_id, site_id, hostname, os_family)
             VALUES ('agent-1', $1, 'web-1', 'debian') RETURNING id")
        .bind(site)
        .fetch_one(pool)
        .await
        .unwrap();
        Self {
            pool: pool.clone(),
            customer,
            site,
            server,
        }
    }

    async fn send(
        &self,
        method: &str,
        uri: &str,
        cookie: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        self.send_with(ApiSettings::default(), method, uri, cookie, body)
            .await
    }

    async fn send_with(
        &self,
        settings: ApiSettings,
        method: &str,
        uri: &str,
        cookie: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        api_support::send_with(&self.pool, settings, method, uri, cookie, body).await
    }

    async fn login(&self, name: &str, role: Role, scope: GrantScope) -> String {
        api_support::login(&self.pool, name, role, scope).await
    }

    async fn audit_count(&self, action: &str) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = $1")
            .bind(action)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

fn package(name: &str, upgradable: &str) -> Package {
    Package {
        name: name.into(),
        version: "1.0".into(),
        arch: "amd64".into(),
        upgradable_version: upgradable.into(),
        ..Package::default()
    }
}

db_tests! {
    #[sqlx::test]
    async fn customer_administrators_queue_updates_and_readers_follow_them(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("admin", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let site_admin = h.login("siteadmin", Role::Administrator, GrantScope::Site(h.site)).await;
        let viewer = h.login("viewer", Role::Viewer, GrantScope::Site(h.site)).await;
        let uri = format!("/api/servers/{}/commands", h.server);
        let body = json!({"kind": "apply_updates", "packages": ["libc6"], "security_only": true, "ttl_s": 600});

        for cookie in [&site_admin, &viewer] {
            assert_eq!(h.send("POST", &uri, cookie, Some(body.clone())).await.0, StatusCode::FORBIDDEN);
        }
        let bad = json!({"kind": "shell", "command": "id"});
        assert_eq!(h.send("POST", &uri, &admin, Some(bad)).await.0, StatusCode::BAD_REQUEST);
        let bad = json!({"kind": "apply_updates", "packages": ["--force-yes"]});
        assert_eq!(h.send("POST", &uri, &admin, Some(bad)).await.0, StatusCode::BAD_REQUEST);
        let missing = format!("/api/servers/{}/commands", Uuid::new_v4());
        assert_eq!(h.send("POST", &missing, &admin, Some(body.clone())).await.0, StatusCode::NOT_FOUND);

        let (status, created) = h.send("POST", &uri, &admin, Some(body.clone())).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(created["state"], "queued");
        assert_eq!(created["kind"], "apply_updates");
        assert_eq!(
            created["parameters"],
            json!({"packages": ["libc6"], "security_only": true, "allow_reboot": false, "include_os": true,
                   "third_party": [], "classifications": [], "hold": [], "exclude": []})
        );
        assert!(created["requested_by"].as_str().is_some());
        let id: Uuid = created["id"].as_str().unwrap().parse().unwrap();
        let payload: Vec<u8> = sqlx::query_scalar("SELECT payload FROM commands WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(ApplyUpdates::decode(payload.as_slice()).unwrap().packages, ["libc6"]);
        assert_eq!(h.audit_count("command.create").await, 1);

        // Readers of the site see it, with its output in the detail.
        sqlx::query("UPDATE commands SET state = 'sent', sent_at = now() WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE commands SET state = 'succeeded', started_at = now(), finished_at = now(),
                 exit_code = 0, stdout = 'upgraded' WHERE id = $1",
        )
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
        let (status, detail) = h.send("GET", &format!("/api/commands/{id}"), &viewer, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!((detail["state"].as_str(), detail["stdout"].as_str()), (Some("succeeded"), Some("upgraded")));
        assert_eq!(h.send("GET", &format!("/api/commands/{}", Uuid::new_v4()), &viewer, None).await.0, StatusCode::NOT_FOUND);

        // Newest first, paginated.
        let (_, second) = h.send("POST", &uri, &admin, Some(json!({"kind": "apply_updates"}))).await;
        let (status, page) = h.send("GET", &format!("{uri}?limit=1"), &viewer, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(page["commands"][0]["id"], second["id"]);
        assert!(page["commands"][0].get("stdout").is_none());
        let cursor = page["next_cursor"].as_str().unwrap();
        let (_, page) = h.send("GET", &format!("{uri}?limit=1&cursor={cursor}"), &viewer, None).await;
        assert_eq!(page["commands"][0]["id"], created["id"]);
        assert_eq!(page["next_cursor"], Value::Null);

        // A revoked server takes no new command.
        sqlx::query("UPDATE servers SET revoked_at = now()").execute(&pool).await.unwrap();
        assert_eq!(h.send("POST", &uri, &admin, Some(body)).await.0, StatusCode::CONFLICT);
    }

    #[sqlx::test]
    async fn package_reports_replace_the_inventory_and_list_by_page(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let viewer = h.login("viewer", Role::Viewer, GrantScope::Site(h.site)).await;
        let uri = format!("/api/servers/{}/packages", h.server);
        let (status, empty) = h.send("GET", &uri, &viewer, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!((empty["reboot_required"].clone(), empty["packages"].clone()), (Value::Null, json!([])));

        let store = PackageStore::new(pool.clone());
        let first = PackageReport {
            packages: vec![package("old", "")],
            reboot_required: false,
            collected_at_unix_ms: 1_800_000_000_000,
            windows_update_source: None,
            storage: None,
            third_party: Vec::new(),
            managers: Vec::new(),
            major_upgrade: None,
            held: Vec::new(),
        };
        assert!(store.replace("agent-1", &first).await.unwrap());
        let report = PackageReport {
            packages: vec![
                package("libc6", "2.36-9+deb12u4"),
                package("bash", ""),
                package("bash", ""),
                package("", "x"),
                package("zlib1g", "1:1.3"),
            ],
            reboot_required: true,
            collected_at_unix_ms: 1_800_000_060_000,
            windows_update_source: None,
            storage: None,
            third_party: Vec::new(),
            managers: Vec::new(),
            major_upgrade: None,
            // A hold of a package the host does not have marks nothing.
            held: vec!["libc6".into(), "absent".into()],
        };
        assert!(store.replace("agent-1", &report).await.unwrap());
        // Older or unknown: ignored.
        assert!(!store.replace("agent-1", &first).await.unwrap());
        assert!(!store.replace("nobody", &report).await.unwrap());

        let (_, all) = h.send("GET", &uri, &viewer, None).await;
        let names: Vec<&str> = all["packages"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["bash", "libc6", "zlib1g"]);
        assert_eq!(all["reboot_required"], true);
        assert_eq!(all["reported_at"], "2027-01-15T08:01:00Z");
        assert_eq!(all["packages"][0]["upgradable_version"], Value::Null);
        let held: Vec<bool> = all["packages"].as_array().unwrap().iter().map(|p| p["held"].as_bool().unwrap()).collect();
        assert_eq!(held, [false, true, false]);
        assert!(all["packages"].as_array().unwrap().iter().all(|p| p["excluded"] == false));

        let (_, page) = h.send("GET", &format!("{uri}?upgradable=true&limit=1"), &viewer, None).await;
        assert_eq!(page["packages"][0]["name"], "libc6");
        let cursor = page["next_cursor"].as_str().unwrap();
        let (_, page) = h.send("GET", &format!("{uri}?upgradable=true&limit=1&cursor={cursor}"), &viewer, None).await;
        assert_eq!(page["packages"][0]["upgradable_version"], "1:1.3");
        assert_eq!(page["next_cursor"], Value::Null);
        assert_eq!(h.send("GET", &format!("{uri}?limit=0"), &viewer, None).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(h.send("GET", &format!("{uri}?upgradeable=true"), &viewer, None).await.0, StatusCode::BAD_REQUEST);
    }

    #[sqlx::test]
    async fn third_party_apps_are_listed_by_manager_and_cleared_by_older_reports(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let viewer = h.login("viewer", Role::Viewer, GrantScope::Site(h.site)).await;
        let uri = format!("/api/servers/{}/third-party", h.server);
        let (status, empty) = h.send("GET", &uri, &viewer, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(empty, json!({"reported": false, "managers": [], "packages": [], "next_cursor": null}));

        let app = |manager: PackageManager, id: &str, available: &str, scope: PackageScope| ThirdPartyPackage {
            manager: manager.into(),
            id: id.into(),
            name: String::new(),
            version: "1.0".into(),
            available_version: available.into(),
            scope: scope.into(),
            origin: "flathub".into(),
        };
        let firefox = "app/org.mozilla.firefox/x86_64/stable";
        let report = PackageReport {
            packages: vec![package("libc6", "2.36-9+deb12u4")],
            collected_at_unix_ms: 1_800_000_000_000,
            third_party: vec![
                ThirdPartyPackage { name: "Firefox".into(), ..app(PackageManager::Flatpak, firefox, "132.0", PackageScope::Machine) },
                app(PackageManager::Flatpak, "runtime/org.freedesktop.Platform/x86_64/23.08", "", PackageScope::Machine),
                app(PackageManager::Flatpak, firefox, "", PackageScope::User),
                // Snap is unusable: its apps are not kept.
                app(PackageManager::Snap, "firefox", "132", PackageScope::Machine),
            ],
            managers: vec![
                PackageManagerStatus { manager: PackageManager::Snap.into(), state: State::Unusable.into(), version: String::new(), error: "snapd is not running".into() },
                PackageManagerStatus { manager: PackageManager::Flatpak.into(), state: State::Available.into(), version: "1.14.10".into(), error: String::new() },
            ],
            ..PackageReport::default()
        };
        let store = PackageStore::new(pool.clone());
        assert!(store.replace("agent-1", &report).await.unwrap());

        let (_, all) = h.send("GET", &uri, &viewer, None).await;
        assert_eq!(all["reported"], true);
        assert_eq!(
            all["managers"],
            json!([
                {"manager": "flatpak", "state": "available", "version": "1.14.10", "error": null, "installed": 3, "pending": 1},
                {"manager": "snap", "state": "unusable", "version": null, "error": "snapd is not running", "installed": 0, "pending": 0},
            ])
        );
        assert_eq!(
            all["packages"][0],
            json!({"manager": "flatpak", "id": firefox, "name": "Firefox", "version": "1.0", "available_version": "132.0", "scope": "machine", "origin": "flathub", "excluded": false})
        );
        assert_eq!(all["packages"][1]["scope"], "user");
        assert_eq!(all["packages"].as_array().unwrap().len(), 3);

        let (_, pending) = h.send("GET", &format!("{uri}?pending=true"), &viewer, None).await;
        assert_eq!(pending["packages"].as_array().unwrap().len(), 1);
        let (_, snaps) = h.send("GET", &format!("{uri}?manager=snap"), &viewer, None).await;
        assert_eq!((snaps["packages"].clone(), snaps["managers"].as_array().unwrap().len()), (json!([]), 2));
        let (_, page) = h.send("GET", &format!("{uri}?limit=2"), &viewer, None).await;
        assert_eq!(page["packages"].as_array().unwrap().len(), 2);
        let cursor = page["next_cursor"].as_str().unwrap();
        let (_, page) = h.send("GET", &format!("{uri}?limit=2&cursor={cursor}"), &viewer, None).await;
        assert_eq!(page["packages"][0]["id"], "runtime/org.freedesktop.Platform/x86_64/23.08");
        assert_eq!(page["next_cursor"], Value::Null);
        for bad in ["manager=os", "manager=chocolatey", "limit=0", "pendings=true"] {
            assert_eq!(h.send("GET", &format!("{uri}?{bad}"), &viewer, None).await.0, StatusCode::BAD_REQUEST, "{bad}");
        }
        let unknown = format!("/api/servers/{}/third-party", Uuid::new_v4());
        assert_eq!(h.send("GET", &unknown, &viewer, None).await.0, StatusCode::NOT_FOUND);

        // An older agent, or an older relay on the way: OS packages only,
        // and third-party apps are not known any more.
        let older = PackageReport {
            packages: vec![package("libc6", "")],
            collected_at_unix_ms: 1_800_000_060_000,
            ..PackageReport::default()
        };
        assert!(store.replace("agent-1", &older).await.unwrap());
        let (_, cleared) = h.send("GET", &uri, &viewer, None).await;
        assert_eq!(cleared, json!({"reported": false, "managers": [], "packages": [], "next_cursor": null}));
        let (_, os) = h.send("GET", &format!("/api/servers/{}/packages", h.server), &viewer, None).await;
        assert_eq!(os["packages"][0]["name"], "libc6");
    }

    #[sqlx::test]
    async fn third_party_updates_go_only_to_agents_that_report_them(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("admin", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let uri = format!("/api/servers/{}/commands", h.server);
        let snap = json!({"kind": "apply_updates", "include_os": false, "third_party": [{"manager": "snap", "packages": ["firefox"]}]});
        // An older agent would run an OS update instead.
        let (status, body) = h.send("POST", &uri, &admin, Some(snap.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["error"], "this agent does not report third-party apps yet");

        sqlx::query("INSERT INTO server_package_managers (server_id, manager, state) VALUES ($1, 'snap', 'available')")
            .bind(h.server)
            .execute(&pool)
            .await
            .unwrap();
        for bad in [
            json!({"kind": "apply_updates", "include_os": false}),
            json!({"kind": "apply_updates", "third_party": [{"manager": "winget"}]}),
            json!({"kind": "apply_updates", "third_party": [{"manager": "snap", "packages": ["-x"]}]}),
            json!({"kind": "apply_updates", "third_party": [{"manager": "brew"}]}),
            json!({"kind": "apply_updates", "include_os": false, "packages": ["libc6"], "third_party": [{"manager": "snap"}]}),
            json!({"kind": "self_update", "version": "0.3.0", "include_os": true}),
        ] {
            let (status, body) = h.send("POST", &uri, &admin, Some(bad.clone())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
        }
        let (status, created) = h.send("POST", &uri, &admin, Some(snap)).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(
            created["parameters"],
            json!({"packages": [], "security_only": false, "allow_reboot": false, "include_os": false,
                   "third_party": [{"manager": "snap", "packages": ["firefox"], "hold": []}],
                   "classifications": [], "hold": [], "exclude": []})
        );
        let id: Uuid = created["id"].as_str().unwrap().parse().unwrap();
        let payload: Vec<u8> = sqlx::query_scalar("SELECT payload FROM commands WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        let apply = ApplyUpdates::decode(payload.as_slice()).unwrap();
        assert!(apply.skip_os);
        assert_eq!(apply.third_party[0].manager(), PackageManager::Snap);
    }

    #[sqlx::test]
    async fn administrators_queue_self_updates_with_the_cache_first(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("admin", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let viewer = h.login("viewer", Role::Viewer, GrantScope::Site(h.site)).await;
        let uri = format!("/api/servers/{}/commands", h.server);
        let mirrors = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(mirrors.path().join("agent/0.3.0")).unwrap();
        std::fs::write(mirrors.path().join("agent/0.3.0/VERSION"), "0.3.0\n").unwrap();
        let settings = || {
            let mut settings = ApiSettings::default();
            settings.agent_releases.cache = ReleaseCache::in_mirror_dir(mirrors.path());
            settings.agent_releases.live = Live::default().with_mirror_url(Some("http://mf.example:7480"));
            settings
        };

        let update = json!({"kind": "self_update", "version": "0.3.0", "health_timeout_s": 60});
        assert_eq!(h.send_with(settings(), "POST", &uri, &viewer, Some(update.clone())).await.0, StatusCode::FORBIDDEN);
        for bad in [
            json!({"kind": "self_update"}),
            json!({"kind": "self_update", "version": "latest"}),
            json!({"kind": "self_update", "version": "0.3.0", "packages": ["x"]}),
            json!({"kind": "self_update", "version": "0.3.0", "health_timeout_s": 5}),
            json!({"kind": "apply_updates", "version": "0.3.0"}),
        ] {
            let (status, body) = h.send_with(settings(), "POST", &uri, &admin, Some(bad.clone())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
        }
        let (status, created) = h.send_with(settings(), "POST", &uri, &admin, Some(update)).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(
            created["parameters"],
            json!({
                "version": "0.3.0",
                "base_urls": [
                    "http://mf.example:7480/agent/0.3.0/",
                    "https://github.com/Kidoly/monitorflow/releases/download/v0.3.0/"
                ],
                "allow_downgrade": false,
                "health_timeout_seconds": 60
            })
        );
        assert_eq!(h.audit_count("command.create").await, 1);
        // A version the server does not hold: GitHub only.
        let (_, other) = h
            .send_with(settings(), "POST", &uri, &admin, Some(json!({"kind": "self_update", "version": "0.4.0", "allow_downgrade": true})))
            .await;
        assert_eq!(other["parameters"]["base_urls"].as_array().unwrap().len(), 1);
        assert_eq!(other["parameters"]["allow_downgrade"], true);

        let (status, releases) = h.send_with(settings(), "GET", "/api/agent-releases", &viewer, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(releases, json!({"versions": ["0.3.0"], "latest": "0.3.0"}));
    }

    #[sqlx::test]
    async fn devices_take_no_command(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("admin", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let device: Uuid = sqlx::query_scalar(
            "INSERT INTO servers (peer_id, site_id, hostname, os_family, kind, address, package_updates)
             VALUES ('sw-01', $1, 'sw-01', 'device', 'device', '192.0.2.10', false) RETURNING id")
            .bind(h.site).fetch_one(&pool).await.unwrap();
        for command in [
            json!({"kind": "self_update", "version": "0.3.0"}),
            json!({"kind": "apply_updates"}),
        ] {
            let (status, body) = h.send("POST", &format!("/api/servers/{device}/commands"), &admin, Some(command)).await;
            assert_eq!(status, StatusCode::CONFLICT, "{body}");
            assert!(body["error"].as_str().unwrap().contains("no MonitorFlow agent"), "{body}");
        }
        let (status, body) = h.send("POST", &format!("/api/servers/{device}/ai-commands"), &admin, Some(json!({"on": true}))).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert!(body["error"].as_str().unwrap().contains("no MonitorFlow agent"), "{body}");
        // A whole site: devices are not even listed as skipped.
        let (status, body) = h.send("POST", &format!("/api/sites/{}/ai-commands", h.site), &admin, Some(json!({"on": true}))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["skipped"].as_array().unwrap().len(), 1, "only web-1: {body}");
        let queued: i64 = sqlx::query_scalar("SELECT count(*) FROM commands").fetch_one(&pool).await.unwrap();
        assert_eq!(queued, 0);
    }

    /// ADR-0076: `null` until the agent reports, then its words, for those
    /// who may read the server and nobody else.
    #[sqlx::test]
    async fn servers_show_what_their_agent_said_about_commands(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let viewer = h.login("viewer", Role::Viewer, GrantScope::Customer(h.customer)).await;
        let uri = format!("/api/servers/{}", h.server);
        let (status, server) = h.send("GET", &uri, &viewer, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(server["command_kinds"], Value::Null);
        let (_, list) = h.send("GET", "/api/servers", &viewer, None).await;
        assert_eq!(list["servers"][0]["command_kinds"], Value::Null);

        let kinds = json!({"apply_updates": "accepted", "shell": "off"});
        sqlx::query("UPDATE servers SET command_kinds = $2 WHERE id = $1")
            .bind(h.server)
            .bind(&kinds)
            .execute(&pool)
            .await
            .unwrap();
        let (_, server) = h.send("GET", &uri, &viewer, None).await;
        assert_eq!(server["command_kinds"], kinds);
        let (_, list) = h.send("GET", "/api/servers", &viewer, None).await;
        assert_eq!(list["servers"][0]["command_kinds"], kinds);

        let other: Uuid = sqlx::query_scalar("INSERT INTO customers (name) VALUES ('globex') RETURNING id")
            .fetch_one(&pool)
            .await
            .unwrap();
        let outsider = h.login("outsider", Role::Administrator, GrantScope::Customer(other)).await;
        let (status, _) = h.send("GET", &uri, &outsider, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (_, list) = h.send("GET", "/api/servers", &outsider, None).await;
        assert_eq!(list["servers"], json!([]));
    }

    #[sqlx::test]
    async fn hosts_without_a_package_manager_take_no_updates_or_sources(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("admin", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let alpine: Uuid = sqlx::query_scalar(
            "INSERT INTO servers (peer_id, site_id, hostname, os_family, package_updates)
             VALUES ('agent-2', $1, 'edge-1', 'linux', false) RETURNING id",
        )
        .bind(h.site)
        .fetch_one(&pool)
        .await
        .unwrap();
        let unavailable = "package updates aren't available on this system";

        let (status, server) = h.send("GET", &format!("/api/servers/{alpine}"), &admin, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(server["os_family"], "linux");
        assert_eq!(server["package_updates"], false);
        let (_, other) = h.send("GET", &format!("/api/servers/{}", h.server), &admin, None).await;
        assert_eq!(other["package_updates"], true);

        let commands = format!("/api/servers/{alpine}/commands");
        let (status, body) = h.send("POST", &commands, &admin, Some(json!({"kind": "apply_updates"}))).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"], unavailable);
        let sources = format!("/api/servers/{alpine}/sources");
        for (method, body) in [("POST", Some(json!({"mirrors": [{"name": "debian-12"}]}))), ("DELETE", None)] {
            let (status, body) = h.send(method, &sources, &admin, body).await;
            assert_eq!(status, StatusCode::CONFLICT, "{method}");
            assert_eq!(body["error"], unavailable);
        }

        // Its agent still updates itself.
        let (status, body) = h.send("POST", &commands, &admin, Some(json!({"kind": "self_update", "version": "0.3.0"}))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    #[sqlx::test]
    async fn windows_servers_take_windows_update_names_and_no_sources(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("admin", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let windows: Uuid = sqlx::query_scalar(
            "INSERT INTO servers (peer_id, site_id, hostname, os_family)
             VALUES ('agent-2', $1, 'win-1', 'windows') RETURNING id",
        )
        .bind(h.site)
        .fetch_one(&pool)
        .await
        .unwrap();
        let commands = |id: Uuid| format!("/api/servers/{id}/commands");
        let named = |names: &[&str]| json!({"kind": "apply_updates", "packages": names});

        let (status, body) = h.send("POST", &commands(windows), &admin, Some(named(&["openssl"]))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "`openssl` is not a KB number or update ID, which windows servers need");
        let (status, body) = h.send("POST", &commands(h.server), &admin, Some(named(&["KB5034441"]))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "`KB5034441` is a windows update name, which debian servers cannot take");
        let (status, created) = h.send("POST", &commands(windows), &admin, Some(named(&["KB5034441"]))).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let (status, _) = h.send("POST", &commands(windows), &admin, Some(json!({"kind": "apply_updates", "security_only": true}))).await;
        assert_eq!(status, StatusCode::CREATED);

        // Windows agents update through their update service (ADR-0053).
        let (status, body) = h.send("POST", &commands(windows), &admin, Some(json!({"kind": "self_update", "version": "0.3.0"}))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");

        let sources = format!("/api/servers/{windows}/sources");
        for (method, body) in [("POST", Some(json!({"mirrors": [{"name": "debian-12"}]}))), ("DELETE", None)] {
            let (status, body) = h.send(method, &sources, &admin, body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{method}");
            assert_eq!(body["error"], "package sources are not supported on windows servers");
        }

        let report = PackageReport {
            packages: vec![Package {
                name: "KB5034441".into(),
                upgradable_version: "200".into(),
                title: "2024-01 Security Update".into(),
                classification: "Security Updates".into(),
                severity: "Critical".into(),
                size_bytes: 4096,
                reboot_required: true,
                ..Package::default()
            }],
            reboot_required: false,
            collected_at_unix_ms: 1_800_000_000_000,
            windows_update_source: None,
            storage: None,
            third_party: Vec::new(),
            managers: Vec::new(),
            major_upgrade: None,
            held: Vec::new(),
        };
        // Agents before ADR-0086 say nothing of the update source.
        assert!(PackageStore::new(pool.clone()).replace("agent-2", &report).await.unwrap());
        let (status, body) = h.send("GET", &sources, &admin, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["windows_update_source"], Value::Null);
        assert_eq!(body["problem"], "Mirrors carry Linux packages only. It keeps its own package sources.");

        let report = PackageReport {
            collected_at_unix_ms: 1_800_000_000_001,
            windows_update_source: Some(WindowsUpdateSource {
                origin: Origin::Wsus.into(),
                wsus_url: "http://wsus.example:8530".into(),
                managed: true,
                automatic: Automatic::Download.into(),
                quality_from_microsoft: true,
                quality_deferral_days: 7,
                ..WindowsUpdateSource::default()
            }),
            ..report
        };
        assert!(PackageStore::new(pool.clone()).replace("agent-2", &report).await.unwrap());
        let (_, body) = h.send("GET", &sources, &admin, None).await;
        assert_eq!(
            body["windows_update_source"],
            json!({"origin": "wsus", "wsus_url": "http://wsus.example:8530", "status_url": null,
                   "download_url": null, "managed": true, "automatic": "download", "no_internet": false,
                   "quality_from_microsoft": true, "feature_from_microsoft": false,
                   "quality_deferral_days": 7, "feature_deferral_days": 0})
        );
        let (_, site) = h.send("GET", &format!("/api/sites/{}/sources", h.site), &admin, None).await;
        let row = |id: Uuid| site["servers"].as_array().unwrap().iter().find(|s| s["id"] == json!(id)).unwrap().clone();
        assert_eq!(row(windows)["windows_update_source"]["origin"], "wsus");
        assert_eq!(row(windows)["os_family"], "windows");
        assert_eq!(row(h.server)["windows_update_source"], Value::Null);

        // A report without it, as after a downgrade, clears it.
        let report = PackageReport {
            collected_at_unix_ms: 1_800_000_000_002,
            windows_update_source: None,
            ..report
        };
        assert!(PackageStore::new(pool.clone()).replace("agent-2", &report).await.unwrap());
        let (_, body) = h.send("GET", &sources, &admin, None).await;
        assert_eq!(body["windows_update_source"], Value::Null);
        let (_, list) = h.send("GET", &format!("/api/servers/{windows}/packages"), &admin, None).await;
        assert_eq!(
            list["packages"],
            json!([{"name": "KB5034441", "arch": "", "version": "", "upgradable_version": "200",
                    "title": "2024-01 Security Update", "classification": "Security Updates",
                    "severity": "Critical", "size_bytes": 4096, "reboot_required": true, "held": false,
                    "excluded": false}])
        );
    }
}
