//! What Wazuh says of servers through the API (ADR-0247): the coverage,
//! a server's page, and who decides which agent is whose. Ignored without
//! `DATABASE_URL`.

mod fake_wazuh;
#[macro_use]
mod alert_common;

use alert_common::{audited, call, login, server};
use axum::http::StatusCode;
use fake_wazuh::{agent, FakeWazuh, PASSWORD, USER};
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::Role;
use monitorflow_server::grpc::Registry;
use monitorflow_server::ingest::Ingest;
use monitorflow_server::secrets;
use monitorflow_server::wazuh::sync::Syncer;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// Two customers: acme's web-01, whose address agrees, and globex's db-01
/// and app-01, whose addresses do not.
struct World {
    wazuh: FakeWazuh,
    root: String,
    acme: String,
    web: Uuid,
    db: Uuid,
    app: Uuid,
}

async fn world(pool: &PgPool) -> World {
    secrets::install_for_tests();
    let wazuh = FakeWazuh::start(
        "4.14.12",
        vec![
            agent("001", "web-01", "192.0.2.4", "active"),
            agent("002", "db-01", "192.0.2.5", "disconnected"),
            agent("003", "other", "192.0.2.6", "active"),
        ],
    )
    .await;
    wazuh.set(|w| w.vulnerabilities = vec![("001".into(), "High".into(), 4)]);
    let mut ids = Vec::new();
    let mut customers = Vec::new();
    for (customer, names) in [
        ("acme", vec!["web-01"]),
        ("globex", vec!["db-01", "app-01"]),
    ] {
        let id: Uuid = sqlx::query_scalar("INSERT INTO customers (name) VALUES ($1) RETURNING id")
            .bind(customer)
            .fetch_one(pool)
            .await
            .unwrap();
        customers.push(id);
        let site: Uuid = sqlx::query_scalar(
            "INSERT INTO sites (name, customer_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(customer)
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap();
        for name in names {
            ids.push(server(pool, name, site).await);
        }
    }
    sqlx::query("INSERT INTO server_inventory_items VALUES ($1, 'nic', 'eth0', $2)")
        .bind(ids[0])
        .bind(json!({ "addresses": "192.0.2.4/24" }))
        .execute(pool)
        .await
        .unwrap();
    let root = login(pool, "root", Role::Administrator, GrantScope::Global).await;
    let acme = login(
        pool,
        "acme",
        Role::Viewer,
        GrantScope::Customer(customers[0]),
    )
    .await;
    let service = json!({
        "url": wazuh.url, "user": USER, "password": PASSWORD, "fingerprint": wazuh.fingerprint,
    });
    let body = json!({ "api": service, "indexer": service });
    let (status, _) = ask(pool, &root, "PUT", "/api/wazuh/connection", Some(body)).await;
    assert_eq!(status, StatusCode::OK);
    read(pool).await;
    World {
        wazuh,
        root,
        acme,
        web: ids[0],
        db: ids[1],
        app: ids[2],
    }
}

async fn read(pool: &PgPool) {
    let mut syncer = Syncer::new(pool.clone(), Registry::default(), Ingest::default(), None);
    syncer.pass().await.unwrap();
}

async fn ask(
    pool: &PgPool,
    cookie: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let (status, body, _) = call(pool, method, uri, Some(cookie), body).await;
    (status, body)
}

/// `hostname:state` of the coverage `cookie` sees.
async fn coverage(pool: &PgPool, cookie: &str) -> Vec<String> {
    let (status, body) = ask(pool, cookie, "GET", "/api/wazuh/servers", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let servers = body["servers"].as_array().unwrap();
    let text = |v: &Value| v.as_str().unwrap().to_owned();
    servers
        .iter()
        .map(|s| format!("{}:{}", text(&s["hostname"]), text(&s["state"])))
        .collect()
}

db_tests! {
    #[sqlx::test]
    async fn each_person_sees_their_servers_and_only_sure_agents(pool: PgPool) {
        let w = world(&pool).await;
        assert_eq!(
            coverage(&pool, &w.root).await,
            ["app-01:missing", "db-01:to_confirm", "web-01:connected"]
        );
        assert_eq!(coverage(&pool, &w.acme).await, ["web-01:connected"]);

        let (_, body) = ask(&pool, &w.root, "GET", "/api/wazuh/servers", None).await;
        let db = &body["servers"][1];
        assert_eq!((&db["agent"], &db["vulnerabilities"]), (&Value::Null, &Value::Null));
        assert_eq!(db["candidate"]["id"], "002");
        assert_eq!(body["servers"][2]["vulnerabilities"]["high"], 4);

        // A server's page, and what is read from Wazuh for it.
        let page = format!("/api/servers/{}/wazuh", w.web);
        let (status, body) = ask(&pool, &w.acme, "GET", &page, None).await;
        assert_eq!((status, &body["server"]["agent"]["id"]), (StatusCode::OK, &json!("001")));
        w.wazuh.set(|w| {
            w.documents = vec![json!({"vulnerability": {"id": "CVE-2022-1271", "severity": "High"}})];
        });
        let list = format!("{page}/vulnerabilities");
        let (status, body) = ask(&pool, &w.acme, "GET", &list, None).await;
        assert_eq!((status, &body["total"]), (StatusCode::OK, &json!(1)), "{body}");
        assert!(w.wazuh.searches().last().unwrap().1.to_string().contains(r#"{"agent.id":"001"}"#));
        let theirs = format!("/api/servers/{}/wazuh", w.db);
        assert_eq!(ask(&pool, &w.acme, "GET", &theirs, None).await.0, StatusCode::NOT_FOUND);
        // Not confirmed yet: nothing to read, even for an administrator.
        let list = format!("{theirs}/alerts");
        assert_eq!(ask(&pool, &w.root, "GET", &list, None).await.0, StatusCode::CONFLICT);

        // A failure names Wazuh's address to administrators only.
        w.wazuh.set(|w| w.indexer_status = Some(500));
        let list = format!("{page}/alerts");
        let (status, body) = ask(&pool, &w.acme, "GET", &list, None).await;
        assert_eq!((status, &body["code"]), (StatusCode::BAD_GATEWAY, &json!("wazuh_unavailable")));
        assert!(!body.to_string().contains("127.0.0.1"), "{body}");
        let (_, body) = ask(&pool, &w.root, "GET", &list, None).await;
        assert!(body.to_string().contains("127.0.0.1"), "{body}");
    }

    #[sqlx::test]
    async fn a_person_settles_which_agent_is_whose(pool: PgPool) {
        let w = world(&pool).await;
        let link = |id: Uuid| format!("/api/wazuh/links/{id}");
        let confirm = Some(json!({ "server_ids": [w.db, w.app] }));
        let uri = "/api/wazuh/links/confirm";
        assert_eq!(ask(&pool, &w.acme, "POST", uri, confirm.clone()).await.0, StatusCode::FORBIDDEN);
        let (_, body) = ask(&pool, &w.root, "POST", uri, confirm).await;
        assert_eq!(body, json!({ "confirmed": 1 }));

        let linked = |agent: &str| Some(json!({ "state": "linked", "agent_id": agent }));
        let (status, body) = ask(&pool, &w.root, "PUT", &link(w.app), linked("003")).await;
        assert_eq!((status, &body["state"]), (StatusCode::OK, &json!("connected")), "{body}");
        let (status, body) = ask(&pool, &w.root, "PUT", &link(w.web), linked("002")).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        for wrong in [json!({"state": "linked"}), json!({"state": "linked", "agent_id": "999"}),
                      json!({"state": "auto"}), json!({"state": "none", "agent_id": "001"})] {
            let (status, _) = ask(&pool, &w.root, "PUT", &link(w.web), Some(wrong)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
        }
        ask(&pool, &w.root, "PUT", &link(w.web), Some(json!({ "state": "excluded" }))).await;
        read(&pool).await;
        assert_eq!(
            coverage(&pool, &w.root).await,
            ["app-01:connected", "db-01:disconnected", "web-01:excluded"]
        );
        // An automatic match gives way to a person's choice.
        assert_eq!(ask(&pool, &w.root, "DELETE", &link(w.web), None).await.0, StatusCode::NO_CONTENT);
        assert_eq!(ask(&pool, &w.root, "DELETE", &link(w.web), None).await.0, StatusCode::NOT_FOUND);
        let (status, _) = ask(&pool, &w.root, "PUT", &link(w.app), linked("001")).await;
        assert_eq!(status, StatusCode::OK);
        read(&pool).await;
        assert_eq!(
            coverage(&pool, &w.root).await,
            ["app-01:connected", "db-01:disconnected", "web-01:missing"]
        );
        let (_, body) = ask(&pool, &w.root, "GET", "/api/wazuh/agents", None).await;
        let on: Vec<&Value> = body["agents"].as_array().unwrap().iter().map(|a| &a["server_name"]).collect();
        assert_eq!(on, [&json!("db-01"), &Value::Null, &json!("app-01")]);
        assert_eq!(audited(&pool, "wazuh.link.update").await.len(), 3);
        assert_eq!(audited(&pool, "wazuh.link.confirm").await.len(), 1);
    }

    #[sqlx::test]
    async fn counts_nothing_keeps_up_to_date_are_not_shown(pool: PgPool) {
        let w = world(&pool).await;
        w.wazuh.set(|w| w.indexer_status = Some(403));
        read(&pool).await;
        let (_, body) = ask(&pool, &w.acme, "GET", "/api/wazuh/servers", None).await;
        assert!(body["indexer_failing_since"].is_string());
        assert_eq!(body["servers"][0]["state"], "connected");
        assert_eq!(body["servers"][0]["vulnerabilities"], Value::Null);
        assert_eq!(body["servers"][0]["alerts"], Value::Null);

        ask(&pool, &w.root, "DELETE", "/api/wazuh/connection", None).await;
        let (_, body) = ask(&pool, &w.acme, "GET", "/api/wazuh/servers", None).await;
        assert_eq!((&body["enabled"], &body["servers"]), (&json!(false), &json!([])));
    }
}
