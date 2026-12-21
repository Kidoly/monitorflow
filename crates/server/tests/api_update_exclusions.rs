//! Package exclusions of sites and servers through the API (ADR-0237): who
//! reads and changes them, what is audited, how the package lists mark
//! what they match, and what a single update carries. Ignored without
//! `DATABASE_URL`.

mod api_support;

use axum::http::StatusCode;
use monitorflow_common::proto::v1::package_manager_status::State;
use monitorflow_common::proto::v1::{
    Package, PackageManager, PackageManagerStatus, PackageReport, ThirdPartyPackage,
};
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::Role;
use monitorflow_server::commands::PackageStore;
use monitorflow_server::exclusions;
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
             VALUES ('agent-1', $1, 'web-01', 'debian') RETURNING id")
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
        api_support::send(&self.pool, method, uri, cookie, body).await
    }

    async fn login(&self, name: &str, role: Role, scope: GrantScope) -> String {
        api_support::login(&self.pool, name, role, scope).await
    }

    async fn audit(&self, action: &str) -> Vec<Value> {
        sqlx::query_scalar("SELECT details FROM audit_log WHERE action = $1 ORDER BY id")
            .bind(action)
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }
}

fn rule(manager: &str, pattern: &str) -> Value {
    json!({"manager": manager, "pattern": pattern})
}

db_tests! {
    #[sqlx::test]
    async fn customer_administrators_change_a_sites_exclusions_and_readers_read_them(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("admin", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let site_admin = h.login("siteadmin", Role::Administrator, GrantScope::Site(h.site)).await;
        let viewer = h.login("viewer", Role::Viewer, GrantScope::Site(h.site)).await;
        let uri = format!("/api/sites/{}/update-exclusions", h.site);

        let (status, empty) = h.send("GET", &uri, &viewer, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(empty, json!({"exclusions": []}));

        let body = json!({"exclusions": [rule("snap", "core*"), rule("os", "linux-image-*")]});
        for cookie in [&site_admin, &viewer] {
            assert_eq!(h.send("PUT", &uri, cookie, Some(body.clone())).await.0, StatusCode::FORBIDDEN);
        }
        let missing = format!("/api/sites/{}/update-exclusions", Uuid::new_v4());
        assert_eq!(h.send("PUT", &missing, &admin, Some(body.clone())).await.0, StatusCode::NOT_FOUND);
        for bad in [
            json!({"exclusions": [rule("apt", "bash")]}),
            json!({"exclusions": [rule("os", "-o")]}),
            json!({"exclusions": [rule("os", "*")]}),
            json!({"exclusions": [rule("os", "KB50*")]}),
            json!({"exclusions": [rule("winget", "Mozilla.*")]}),
            json!({"exclusions": [rule("os", "bash"), rule("os", "bash")]}),
            json!({"exclusions": [{"manager": "os"}]}),
            json!({"rules": []}),
        ] {
            assert_eq!(h.send("PUT", &uri, &admin, Some(bad.clone())).await.0, StatusCode::BAD_REQUEST, "{bad}");
        }

        let (status, set) = h.send("PUT", &uri, &admin, Some(body.clone())).await;
        assert_eq!(status, StatusCode::OK, "{set}");
        let sorted = json!({"exclusions": [rule("os", "linux-image-*"), rule("snap", "core*")]});
        assert_eq!(set, sorted);
        assert_eq!(h.send("GET", &uri, &viewer, None).await.1, sorted);
        assert_eq!(
            h.audit("site.update_exclusions").await,
            [json!({"added": [rule("os", "linux-image-*"), rule("snap", "core*")], "removed": []})]
        );

        // The same list again changes nothing and records nothing.
        assert_eq!(h.send("PUT", &uri, &admin, Some(body)).await.0, StatusCode::OK);
        assert_eq!(h.audit("site.update_exclusions").await.len(), 1);

        let next = json!({"exclusions": [rule("os", "linux-image-*"), rule("os", "KB5034441")]});
        assert_eq!(h.send("PUT", &uri, &admin, Some(next)).await.0, StatusCode::OK);
        assert_eq!(
            h.audit("site.update_exclusions").await[1],
            json!({"added": [rule("os", "KB5034441")], "removed": [rule("snap", "core*")]})
        );

        let (status, none) = h.send("PUT", &uri, &admin, Some(json!({"exclusions": []}))).await;
        assert_eq!((status, none), (StatusCode::OK, json!({"exclusions": []})));
        assert_eq!(h.audit("site.update_exclusions").await.len(), 3);
    }

    #[sqlx::test]
    async fn a_server_has_its_own_exclusions_and_its_sites(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("admin", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let viewer = h.login("viewer", Role::Viewer, GrantScope::Site(h.site)).await;
        let site_uri = format!("/api/sites/{}/update-exclusions", h.site);
        let uri = format!("/api/servers/{}/update-exclusions", h.server);
        let site_rules = json!({"exclusions": [rule("os", "linux-image-*")]});
        assert_eq!(h.send("PUT", &site_uri, &admin, Some(site_rules)).await.0, StatusCode::OK);

        let own = json!({"exclusions": [rule("flatpak", "org.mozilla.firefox")]});
        assert_eq!(h.send("PUT", &uri, &viewer, Some(own.clone())).await.0, StatusCode::FORBIDDEN);
        let (status, set) = h.send("PUT", &uri, &admin, Some(own)).await;
        assert_eq!(status, StatusCode::OK, "{set}");
        let expected = json!({
            "exclusions": [rule("flatpak", "org.mozilla.firefox")],
            "site_exclusions": [rule("os", "linux-image-*")],
        });
        assert_eq!(set, expected);
        assert_eq!(h.send("GET", &uri, &viewer, None).await.1, expected);
        assert_eq!(h.audit("server.update_exclusions").await.len(), 1);
        let missing = format!("/api/servers/{}/update-exclusions", Uuid::new_v4());
        assert_eq!(h.send("GET", &missing, &viewer, None).await.0, StatusCode::NOT_FOUND);

        // The package lists mark what the server's and its site's rules
        // match, and what the host holds.
        let package = |name: &str| Package {
            name: name.into(),
            arch: "amd64".into(),
            version: "1".into(),
            upgradable_version: "2".into(),
            ..Package::default()
        };
        let app = |manager: PackageManager, id: &str| ThirdPartyPackage {
            manager: manager.into(),
            id: id.into(),
            version: "1".into(),
            available_version: "2".into(),
            scope: 1,
            ..ThirdPartyPackage::default()
        };
        let report = PackageReport {
            packages: vec![package("linux-image-amd64"), package("openssl"), package("postgresql-16")],
            collected_at_unix_ms: 1_800_000_000_000,
            third_party: vec![
                app(PackageManager::Flatpak, "app/org.mozilla.firefox/x86_64/stable"),
                app(PackageManager::Snap, "core22"),
            ],
            managers: [PackageManager::Flatpak, PackageManager::Snap]
                .into_iter()
                .map(|manager| PackageManagerStatus {
                    manager: manager.into(),
                    state: State::Available.into(),
                    ..PackageManagerStatus::default()
                })
                .collect(),
            held: vec!["postgresql-16".into()],
            ..PackageReport::default()
        };
        assert!(PackageStore::new(pool.clone()).replace("agent-1", &report).await.unwrap());
        let (_, packages) = h.send("GET", &format!("/api/servers/{}/packages", h.server), &viewer, None).await;
        let marks: Vec<(&str, bool, bool)> = packages["packages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["name"].as_str().unwrap(), p["excluded"].as_bool().unwrap(), p["held"].as_bool().unwrap()))
            .collect();
        assert_eq!(
            marks,
            [("linux-image-amd64", true, false), ("openssl", false, false), ("postgresql-16", false, true)]
        );
        let (_, apps) = h.send("GET", &format!("/api/servers/{}/third-party", h.server), &viewer, None).await;
        let marks: Vec<(&str, bool)> = apps["packages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["id"].as_str().unwrap(), p["excluded"].as_bool().unwrap()))
            .collect();
        assert_eq!(
            marks,
            [("app/org.mozilla.firefox/x86_64/stable", true), ("core22", false)]
        );

        // A newer report without holds clears them.
        let later = PackageReport {
            collected_at_unix_ms: 1_800_000_060_000,
            held: Vec::new(),
            ..report
        };
        assert!(PackageStore::new(pool.clone()).replace("agent-1", &later).await.unwrap());
        let (_, packages) = h.send("GET", &format!("/api/servers/{}/packages", h.server), &viewer, None).await;
        assert!(packages["packages"].as_array().unwrap().iter().all(|p| p["held"] == false));
    }

    #[sqlx::test]
    async fn an_update_carries_the_rules_its_agent_applies(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("admin", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let site_rules = json!({"exclusions": [rule("os", "linux-image-*"), rule("os", "KB5034441")]});
        let site_uri = format!("/api/sites/{}/update-exclusions", h.site);
        assert_eq!(h.send("PUT", &site_uri, &admin, Some(site_rules)).await.0, StatusCode::OK);
        let own = json!({"exclusions": [rule("os", "postgresql-*")]});
        let server_uri = format!("/api/servers/{}/update-exclusions", h.server);
        assert_eq!(h.send("PUT", &server_uri, &admin, Some(own)).await.0, StatusCode::OK);
        let uri = format!("/api/servers/{}/commands", h.server);
        let update = json!({"kind": "apply_updates", "packages": ["openssl", "linux-image-amd64"]});

        // An agent that predates exclusions would install what they leave
        // alone.
        let (status, body) = h.send("POST", &uri, &admin, Some(update.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], exclusions::TOO_OLD);

        exclusions::store_hello(&pool, "agent-1", true).await.unwrap();
        let (status, created) = h.send("POST", &uri, &admin, Some(update)).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(created["parameters"]["packages"], json!(["openssl"]));
        assert_eq!(
            created["parameters"]["exclude"],
            json!([{"manager": "apt", "pattern": "linux-image-*"},
                   {"manager": "apt", "pattern": "postgresql-*"}])
        );
        let kernel = json!({"kind": "apply_updates", "packages": ["linux-image-amd64"]});
        let (status, body) = h.send("POST", &uri, &admin, Some(kernel)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], exclusions::ALL_EXCLUDED);
    }
}
