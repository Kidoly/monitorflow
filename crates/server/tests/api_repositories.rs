//! Package repositories through the API (ADR-0238): who may add, change
//! and remove them, the key checked against the fingerprint confirmed,
//! and the login never returned.
//! Ignored without `DATABASE_URL`.

mod api_support;

use axum::http::StatusCode;
use monitorflow_common::openpgp::testing;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::Role;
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
    other: Uuid,
}

impl Harness {
    async fn new(pool: &PgPool) -> Self {
        monitorflow_server::secrets::install_for_tests();
        let customer = |name: &'static str| {
            sqlx::query_scalar::<_, Uuid>("INSERT INTO customers (name) VALUES ($1) RETURNING id")
                .bind(name)
                .fetch_one(pool)
        };
        Self {
            pool: pool.clone(),
            customer: customer("acme").await.unwrap(),
            other: customer("globex").await.unwrap(),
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

fn docker(customer: Uuid, seed: u8) -> Value {
    let (armored, fingerprint) = testing::key(seed);
    json!({
        "customer_id": customer,
        "name": "Docker CE",
        "family": "apt",
        "url": "https://download.docker.com/linux/debian",
        "suite": "bookworm",
        "components": ["stable"],
        "key": {"armored": armored, "fingerprint": fingerprint},
    })
}

db_tests! {
    #[sqlx::test]
    async fn administrators_of_the_customer_add_change_and_remove_direct_repositories(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("admin", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let operator = h.login("op", Role::Operator, GrantScope::Customer(h.customer)).await;
        let stranger = h.login("other", Role::Administrator, GrantScope::Customer(h.other)).await;
        let global = h.login("root", Role::Administrator, GrantScope::Global).await;

        let (status, _) = h.send("POST", "/api/repositories", &operator, Some(docker(h.customer, 1))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = h.send("POST", "/api/repositories", &stranger, Some(docker(h.customer, 1))).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let mut body = docker(h.customer, 1);
        body["credentials"] = json!({"username": "pve1c-0123", "password": "s3cr3t"});
        let (status, created) = h.send("POST", "/api/repositories", &admin, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(created["slug"], "docker-ce");
        assert_eq!(created["delivery"], "direct");
        assert_eq!(created["credentials"], true);
        assert_eq!(created["key"]["fingerprint"], testing::key(1).1);
        assert_eq!(created["key"]["user_ids"], json!(["MonitorFlow test <test@example.net>"]));
        assert!(!created.to_string().contains("s3cr3t") && !created.to_string().contains("pve1c"));
        let id = created["id"].as_str().unwrap().to_owned();

        let audit = h.audit("repository.create").await;
        assert_eq!(audit[0]["key_fingerprint"], testing::key(1).1);

        // The same short name for the same customer is taken; another
        // customer may use it.
        let (status, error) = h.send("POST", "/api/repositories", &admin, Some(docker(h.customer, 1))).await;
        assert_eq!(status, StatusCode::CONFLICT, "{error}");
        assert_eq!(error["code"], "name_taken");
        let (status, _) = h.send("POST", "/api/repositories", &stranger, Some(docker(h.other, 1))).await;
        assert_eq!(status, StatusCode::CREATED);

        // Each sees the shared repositories and its own customer's.
        let (_, list) = h.send("GET", "/api/repositories", &operator, None).await;
        assert_eq!(list["repositories"].as_array().unwrap().len(), 1);
        let (_, list) = h.send("GET", "/api/repositories", &global, None).await;
        assert_eq!(list["repositories"].as_array().unwrap().len(), 2);
        let (status, _) = h.send("GET", &format!("/api/repositories/{id}"), &stranger, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // A change: only operators are refused, and the login can go.
        let uri = format!("/api/repositories/{id}");
        let (status, _) = h.send("PATCH", &uri, &operator, Some(json!({"suite": "trixie"}))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, changed) = h.send("PATCH", &uri, &admin, Some(json!({"suite": "trixie", "credentials": null}))).await;
        assert_eq!(status, StatusCode::OK, "{changed}");
        assert_eq!(changed["suite"], "trixie");
        assert_eq!(changed["credentials"], false);
        assert_eq!(h.audit("repository.update").await[0]["changed"], json!(["suite", "credentials"]));
        let (status, _) = h.send("PATCH", &uri, &admin, Some(json!({"url": "https://u:p@x.example.com/"}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // A new key needs its own fingerprint confirmed.
        let (armored, _) = testing::key(2);
        let wrong = json!({"key": {"armored": armored, "fingerprint": testing::key(1).1}});
        let (status, error) = h.send("PATCH", &uri, &admin, Some(wrong)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
        let right = json!({"key": {"armored": armored, "fingerprint": testing::key(2).1}});
        let (status, changed) = h.send("PATCH", &uri, &admin, Some(right)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(changed["key"]["fingerprint"], testing::key(2).1);

        let (status, _) = h.send("DELETE", &uri, &operator, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = h.send("DELETE", &uri, &admin, None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(h.audit("repository.delete").await[0]["slug"], "docker-ce");
        let (status, _) = h.send("GET", &uri, &admin, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[sqlx::test]
    async fn only_technical_checks_refuse_a_repository(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("admin", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let add = |body: Value| h.send("POST", "/api/repositories", &admin, Some(body));

        // A dnf repository with dnf's variables, and a flat apt one.
        let (armored, fingerprint) = testing::key(3);
        let epel = json!({
            "customer_id": h.customer, "name": "EPEL 9", "family": "dnf",
            "url": "https://dl.fedoraproject.org/pub/epel/$releasever/Everything/$basearch/",
            "key": {"armored": armored, "fingerprint": fingerprint},
        });
        let (status, created) = add(epel).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(created["slug"], "epel-9");
        let mut flat = docker(h.customer, 4);
        flat["name"] = json!("Vendor");
        flat["suite"] = json!("./");
        flat["components"] = json!([]);
        let (status, created) = add(flat).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");

        let mut wrong = docker(h.customer, 5);
        wrong["key"]["fingerprint"] = json!(testing::key(6).1);
        let mut login_in_url = docker(h.customer, 5);
        login_in_url["url"] = json!("https://user:pw@enterprise.proxmox.com/debian/pve");
        let mut spaced_login = docker(h.customer, 5);
        spaced_login["credentials"] = json!({"username": "a b", "password": "x"});
        let mut reserved = docker(h.customer, 5);
        reserved["slug"] = json!("archive");
        let mut secret_key = docker(h.customer, 5);
        secret_key["key"]["armored"] = json!(monitorflow_common::openpgp::armor(&[0xc5, 1, 4]));
        for body in [wrong, login_in_url, spaced_login, reserved, secret_key] {
            let (status, error) = add(body.clone()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body} {error}");
        }
    }

    #[sqlx::test]
    async fn a_key_is_read_before_anyone_trusts_it(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("admin", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let operator = h.login("op", Role::Operator, GrantScope::Customer(h.customer)).await;
        let (armored, fingerprint) = testing::key(8);
        let pasted = json!({"armored": format!("Docker's key:\n{armored}")});
        let (status, _) = h.send("POST", "/api/repositories/key", &operator, Some(pasted.clone())).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, key) = h.send("POST", "/api/repositories/key", &admin, Some(pasted)).await;
        assert_eq!(status, StatusCode::OK, "{key}");
        assert_eq!(key["fingerprint"], fingerprint);
        assert_eq!(key["armored"], armored);

        // Downloaded by the central server: from its own network only for
        // a global administrator, as for webhooks.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let served = armored.clone();
        tokio::spawn(async move {
            let app = axum::Router::new().route("/key.asc", axum::routing::get(move || async move { served }));
            axum::serve(listener, app).await.unwrap();
        });
        let local = json!({"url": format!("http://{address}/key.asc")});
        let global = h.login("root", Role::Administrator, GrantScope::Global).await;
        let (status, key) = h.send("POST", "/api/repositories/key", &global, Some(local.clone())).await;
        assert_eq!(status, StatusCode::OK, "{key}");
        assert_eq!(key["fingerprint"], fingerprint);
        let (status, error) = h.send("POST", "/api/repositories/key", &admin, Some(local)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error.to_string().contains("private address"), "{error}");
        let both = json!({"armored": armored, "url": "https://example.com/k"});
        let (status, _) = h.send("POST", "/api/repositories/key", &admin, Some(both)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let unknown = json!({"template": "nothing"});
        let (status, error) = h.send("POST", "/api/repositories/key", &admin, Some(unknown)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error.to_string().contains("no template"), "{error}");
        let (status, _) = h.send("POST", "/api/repositories/key", &admin, Some(json!({"armored": "hello"}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[sqlx::test]
    async fn a_template_takes_its_vendor_key_only(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("admin", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let viewer = h.login("viewer", Role::Viewer, GrantScope::Customer(h.customer)).await;
        let (status, list) = h.send("GET", "/api/repositories/templates", &viewer, None).await;
        assert_eq!(status, StatusCode::OK);
        let listed = list["templates"].as_array().unwrap().iter().find(|t| t["key"] == "docker-ce-debian").unwrap();
        assert_eq!(listed["fingerprint"], "9DC858229FC7DD38854AE2D88D81803C0EBFCD88");
        assert_eq!(listed["vendor"], "Docker");
        assert_eq!(listed["releases"][0]["name"], "Debian 13");
        assert_eq!(listed["releases"][0]["suite"], "trixie");

        let refused = |template: &str| {
            let mut body = docker(h.customer, 1);
            body["template"] = json!(template);
            h.send("POST", "/api/repositories", &admin, Some(body))
        };
        // The test key is not Docker's.
        let (status, error) = refused("docker-ce-debian").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error.to_string().contains("https://download.docker.com/linux/debian/gpg"), "{error}");
        let (status, error) = refused("proxmox-ve-9-enterprise").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error.to_string().contains("needs a login"), "{error}");
        let (status, _) = refused("nothing").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
