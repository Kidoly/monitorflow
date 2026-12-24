//! The Wazuh connection (ADR-0247): who manages it, the passwords sealed
//! and never answered, the test against a stand-in, and the audit. Never a
//! real Wazuh. Ignored without `DATABASE_URL`.

mod fake_wazuh;
#[macro_use]
mod alert_common;

use alert_common::{call, login};
use axum::http::StatusCode;
use fake_wazuh::{agent, FakeWazuh, PASSWORD, USER};
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::Role;
use monitorflow_server::secrets::{self, Column};
use serde_json::{json, Value};
use sqlx::PgPool;

const CONNECTION: &str = "/api/wazuh/connection";
const TEST: &str = "/api/wazuh/connection/test";

async fn wazuh() -> FakeWazuh {
    secrets::install_for_tests();
    FakeWazuh::start(
        "4.14.12",
        vec![agent("001", "web-01", "192.0.2.4", "active")],
    )
    .await
}

fn settings(wazuh: &FakeWazuh) -> Value {
    let service = json!({
        "url": wazuh.url, "user": USER, "password": PASSWORD, "fingerprint": wazuh.fingerprint,
    });
    json!({ "api": service, "indexer": service, "dashboard_url": "https://wazuh.example.com/" })
}

async fn admin(pool: &PgPool) -> String {
    login(pool, "root", Role::Administrator, GrantScope::Global).await
}

async fn ask(
    pool: &PgPool,
    cookie: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let (status, body, _) = call(pool, method, uri, Some(cookie), body).await;
    assert!(!body.to_string().contains(PASSWORD), "{method} {uri}");
    (status, body)
}

db_tests! {
    #[sqlx::test]
    async fn only_global_administrators_see_or_change_it(pool: PgPool) {
        let wazuh = wazuh().await;
        let customer: uuid::Uuid =
            sqlx::query_scalar("INSERT INTO customers (name) VALUES ('acme') RETURNING id")
                .fetch_one(&pool)
                .await
                .unwrap();
        for (name, role, scope) in [
            ("viewer", Role::Viewer, GrantScope::Global),
            ("operator", Role::Operator, GrantScope::Global),
            ("acme-admin", Role::Administrator, GrantScope::Customer(customer)),
        ] {
            let cookie = login(&pool, name, role, scope).await;
            for (method, uri, body) in [
                ("GET", CONNECTION, None),
                ("PUT", CONNECTION, Some(settings(&wazuh))),
                ("DELETE", CONNECTION, None),
                ("POST", TEST, Some(settings(&wazuh))),
            ] {
                assert_eq!(
                    ask(&pool, &cookie, method, uri, body).await.0,
                    StatusCode::FORBIDDEN,
                    "{name} {method} {uri}"
                );
            }
        }
        wazuh.set(|w| assert!(w.seen.is_empty()));
    }

    #[sqlx::test]
    async fn it_is_saved_sealed_changed_and_removed(pool: PgPool) {
        let wazuh = wazuh().await;
        let cookie = admin(&pool).await;
        let (_, body) = ask(&pool, &cookie, "GET", CONNECTION, None).await;
        assert_eq!(body, json!({ "connection": null }));

        let (status, saved) = ask(&pool, &cookie, "PUT", CONNECTION, Some(settings(&wazuh))).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        assert_eq!(saved["api"]["url"], json!(wazuh.url));
        assert_eq!(saved["dashboard_url"], "https://wazuh.example.com");
        let (api, indexer): (String, String) =
            sqlx::query_as("SELECT api_password, indexer_password FROM wazuh_connections")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(secrets::open(Column::WazuhApi, &api).unwrap().expose(), PASSWORD);
        assert_eq!(secrets::open(Column::WazuhIndexer, &indexer).unwrap().expose(), PASSWORD);

        // Without its password: kept for the same address, refused for another.
        let mut change = settings(&wazuh);
        change["api"]["password"] = json!("");
        change["indexer"] = Value::Null;
        let (status, saved) = ask(&pool, &cookie, "PUT", CONNECTION, Some(change.clone())).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        assert_eq!(saved["indexer"], Value::Null);
        change["api"]["url"] = json!("https://other.example.com");
        let (status, refused) = ask(&pool, &cookie, "PUT", CONNECTION, Some(change.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(refused["error"], "Server API: enter the password.");
        let (status, _) = ask(&pool, &cookie, "POST", TEST, Some(change)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        assert_eq!(ask(&pool, &cookie, "DELETE", CONNECTION, None).await.0, StatusCode::NO_CONTENT);
        assert_eq!(ask(&pool, &cookie, "DELETE", CONNECTION, None).await.0, StatusCode::NOT_FOUND);
        let audit: Vec<(String, Value)> = sqlx::query_as(
            "SELECT action, details FROM audit_log WHERE action LIKE 'wazuh.%' ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let actions: Vec<&str> = audit.iter().map(|(a, _)| a.as_str()).collect();
        assert_eq!(
            actions,
            ["wazuh.connection.create", "wazuh.connection.update", "wazuh.connection.delete"]
        );
        assert_eq!(audit[0].1["api"]["password_changed"], true);
        assert_eq!(audit[1].1["api"]["password_changed"], false);
        assert!(!json!(audit).to_string().contains(PASSWORD));
    }

    #[sqlx::test]
    async fn what_cannot_work_is_refused(pool: PgPool) {
        let wazuh = wazuh().await;
        let cookie = admin(&pool).await;
        for (path, value) in [
            ("/api/url", json!("http://wazuh.example.com")),
            ("/api/url", json!("https://u:p@wazuh.example.com")),
            ("/api/user", json!(" ")),
            ("/api/password", Value::Null),
            ("/api/fingerprint", json!("AB:CD")),
            ("/indexer/url", json!("")),
            ("/dashboard_url", json!("javascript:alert(1)")),
        ] {
            let mut ask_for = settings(&wazuh);
            *ask_for.pointer_mut(path).unwrap() = value;
            let (status, body) = ask(&pool, &cookie, "PUT", CONNECTION, Some(ask_for)).await;
            assert_eq!((status, &body["code"]), (StatusCode::BAD_REQUEST, &json!("invalid")), "{path}");
        }
    }

    #[sqlx::test]
    async fn the_test_says_what_is_wrong_on_each_side(pool: PgPool) {
        let wazuh = wazuh().await;
        let cookie = admin(&pool).await;
        let (status, body) = ask(&pool, &cookie, "POST", TEST, Some(settings(&wazuh))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            (&body["api"]["ok"], &body["indexer"]["ok"], &body["version"], &body["agents"]),
            (&json!(true), &json!(true), &json!("4.14.12"), &json!(1))
        );

        // An untrusted certificate is shown, to trust it.
        let mut untrusted = settings(&wazuh);
        untrusted["api"]["fingerprint"] = Value::Null;
        untrusted["indexer"]["password"] = json!("wrong");
        let (_, body) = ask(&pool, &cookie, "POST", TEST, Some(untrusted)).await;
        assert_eq!(body["api"]["reason"], "certificate");
        assert_eq!(body["api"]["certificate"]["fingerprint"], json!(wazuh.fingerprint));
        assert_eq!(body["indexer"]["reason"], "login");
        assert_eq!(body["agents"], Value::Null);

        // The stored connection keeps its outcome; a form's test does not.
        assert_eq!(ask(&pool, &cookie, "POST", TEST, Some(json!({}))).await.0, StatusCode::CONFLICT);
        ask(&pool, &cookie, "PUT", CONNECTION, Some(settings(&wazuh))).await;
        wazuh.set(|w| w.agents.clear());
        let (_, body) = ask(&pool, &cookie, "POST", TEST, Some(json!({}))).await;
        assert_eq!(body["api"]["reason"], "no_agents");
        let (_, body) = ask(&pool, &cookie, "GET", CONNECTION, None).await;
        assert_eq!(body["connection"]["api"]["error_reason"], "no_agents");
        assert!(body["connection"]["api"]["failing_since"].is_string());
        assert_eq!(body["connection"]["indexer"]["error"], Value::Null);
        wazuh.set(|w| w.agents.push(agent("001", "web-01", "192.0.2.4", "active")));
        ask(&pool, &cookie, "POST", TEST, Some(json!({}))).await;
        let (_, body) = ask(&pool, &cookie, "GET", CONNECTION, None).await;
        assert_eq!(body["connection"]["api"]["failing_since"], Value::Null);
    }
}
