//! Asking the AI for the checks a server lacks and adding them
//! (ADR-0239), through the API against PostgreSQL, with a scripted AI:
//! never a real call.
//! Ignored without `DATABASE_URL`.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use monitorflow_ai::testing::MockProvider;
use monitorflow_ai::{AiError, CheckSuggestion, Suggestions};
use monitorflow_common::time::Timestamp;
use monitorflow_server::api::auth::CSRF_HEADER;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::{self, ApiSettings, ApiState, Role};
use monitorflow_server::discovery::{self, Discovered};
use monitorflow_server::grpc::Registry;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;

#[macro_use]
mod alert_common;

use alert_common::{audited, login, server, session, site};

async fn call(
    pool: &PgPool,
    settings: &ApiSettings,
    method: &str,
    uri: &str,
    cookie: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let state = ApiState::new(pool.clone(), Registry::default(), settings.clone());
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
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn suggestion(kind: &str, params: &[(&str, &str)], metric: &str) -> CheckSuggestion {
    CheckSuggestion {
        kind: kind.into(),
        params: params
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect::<BTreeMap<_, _>>(),
        interval_seconds: 60,
        metric: metric.into(),
        comparison: "<",
        warning: None,
        critical: Some(1.0),
        duration_minutes: 2,
        justification: format!("{kind} runs and nothing checks it."),
    }
}

fn names(list: &Value) -> Vec<&str> {
    list["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect()
}

db_tests! {
    #[sqlx::test]
    async fn a_person_asks_and_gets_the_valid_checks_the_server_lacks(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let web = server(&pool, "web-01", paris).await;
        let found = Discovered { services: vec!["nginx.service".into()], ..Discovered::default() };
        discovery::record(&pool, "web-01", Timestamp::now(), &found, 0).await.unwrap();
        sqlx::query(
            "INSERT INTO sensor_configs (server_id, kind, name, interval_ms, params)
             VALUES ($1, 'port', 'port_5432', 60000, '{\"port\": \"5432\"}')",
        )
        .bind(web)
        .execute(&pool)
        .await
        .unwrap();
        let ai = Arc::new(MockProvider::new([]));
        let mut settings = ApiSettings::default();
        settings.ai.suggestions_by = Some(ai.clone());
        let root = login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        let operator = session(&pool, "alice", Role::Operator, Some(paris)).await;
        let viewer = session(&pool, "bob", Role::Viewer, Some(paris)).await;
        let uri = format!("/api/servers/{web}/ai-suggestions");

        // Off by default: nothing is asked.
        let (status, list) = call(&pool, &settings, "GET", &uri, &viewer, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!((list["available"].clone(), list["asking"].clone()), (json!(false), json!(false)));
        let (status, _) = call(&pool, &settings, "POST", &uri, &operator, None).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(ai.suggest_requests().is_empty());

        let switch = Some(json!({ "enabled": true }));
        let (status, _) =
            call(&pool, &settings, "PUT", "/api/settings/ai/check-suggestions", &root, switch).await;
        assert_eq!(status, StatusCode::OK);
        let (_, list) = call(&pool, &settings, "GET", &uri, &viewer, None).await;
        assert_eq!(list["available"], true);
        let (status, _) = call(&pool, &settings, "POST", &uri, &viewer, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        ai.push_suggestions(Ok(Suggestions {
            checks: vec![
                suggestion("systemd", &[("units", "nginx.service")], "active"),
                // The server has it.
                suggestion("port", &[("port", "5432")], "up"),
                // Not a kind the AI may suggest.
                suggestion("script", &[("script", "/tmp/x.sh")], "status"),
                // Not a metric of its kind.
                suggestion("systemd", &[("units", "cron.service")], "up"),
            ],
            left_out: 1,
        }));
        let (status, asked) = call(&pool, &settings, "POST", &uri, &operator, None).await;
        assert_eq!(status, StatusCode::CREATED, "{asked}");
        assert_eq!(names(&asked), ["service_nginx"]);
        assert_eq!(asked["left_out"], 4);
        let nginx = &asked["suggestions"][0];
        assert_eq!(nginx["metric"], "monitorflow_service_nginx_active");
        assert_eq!(nginx["params"], json!({ "units": "nginx.service" }));
        assert_eq!((nginx["duration_s"].clone(), nginx["interval_ms"].clone()), (json!(120), json!(60000)));
        assert_eq!((nginx["source"].clone(), nginx["asked_by"].clone()), (json!("mock"), json!("alice")));

        let requests = ai.suggest_requests();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].system_prompt.contains("`systemd`"));
        assert!(requests[0].context[1].content.contains("nginx.service"));

        // A new ask replaces what still waits.
        ai.push_suggestions(Ok(Suggestions {
            checks: vec![suggestion("redis", &[("port", "6379")], "up")],
            left_out: 0,
        }));
        let (status, asked) = call(&pool, &settings, "POST", &uri, &operator, None).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(names(&asked), ["redis"]);
        let (_, list) = call(&pool, &settings, "GET", &uri, &viewer, None).await;
        assert_eq!(names(&list), ["redis"]);
        assert!(requests_mention(&ai, "service_nginx"));

        // A failing AI changes nothing and says why.
        ai.push_suggestions(Err(AiError::Refused { category: None }));
        let (status, error) = call(&pool, &settings, "POST", &uri, &operator, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
        let (_, list) = call(&pool, &settings, "GET", &uri, &viewer, None).await;
        assert_eq!(names(&list), ["redis"]);

        // Refused, it leaves the list, and the AI sees it refused.
        let redis = list["suggestions"][0]["id"].as_str().unwrap().to_owned();
        let refuse = format!("{uri}/{redis}/refuse");
        let (status, _) = call(&pool, &settings, "POST", &refuse, &viewer, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = call(&pool, &settings, "POST", &refuse, &operator, None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = call(&pool, &settings, "POST", &refuse, &operator, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (_, list) = call(&pool, &settings, "GET", &uri, &viewer, None).await;
        assert!(names(&list).is_empty());
        let refused = audited(&pool, "ai_check_suggestion.refuse").await;
        assert_eq!(refused, [json!({
            "id": redis, "kind": "redis", "name": "redis", "metric": "monitorflow_redis_up",
            "source": "mock",
        })]);
        ai.push_suggestions(Ok(Suggestions::default()));
        let (status, _) = call(&pool, &settings, "POST", &uri, &operator, None).await;
        assert_eq!(status, StatusCode::CREATED);
        assert!(requests_mention(&ai, "\"refused\""));

        let asks = audited(&pool, "ai_check_suggestion.ask").await;
        assert_eq!(asks, [
            json!({ "source": "mock", "suggested": ["service_nginx"], "left_out": 4, "replaced": 0 }),
            json!({ "source": "mock", "suggested": ["redis"], "left_out": 0, "replaced": 1 }),
            json!({ "source": "mock", "suggested": [], "left_out": 0, "replaced": 0 }),
        ]);
    }

    #[sqlx::test]
    async fn a_person_adds_a_suggestion_as_written_or_changed(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let web = server(&pool, "web-01", paris).await;
        let ai = Arc::new(MockProvider::new([]));
        let mut settings = ApiSettings::default();
        settings.ai.suggestions_by = Some(ai.clone());
        let root = login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        let operator = session(&pool, "alice", Role::Operator, Some(paris)).await;
        let viewer = session(&pool, "bob", Role::Viewer, Some(paris)).await;
        let switch = Some(json!({ "enabled": true }));
        call(&pool, &settings, "PUT", "/api/settings/ai/check-suggestions", &root, switch).await;
        let uri = format!("/api/servers/{web}/ai-suggestions");
        ai.push_suggestions(Ok(Suggestions {
            checks: vec![
                suggestion("systemd", &[("units", "nginx.service")], "active"),
                suggestion("systemd", &[("units", "cron.service")], "active"),
                suggestion("systemd", &[("units", "ssh.service")], "active"),
            ],
            left_out: 0,
        }));
        let (status, asked) = call(&pool, &settings, "POST", &uri, &operator, None).await;
        assert_eq!(status, StatusCode::CREATED, "{asked}");
        let id = |name: &str| {
            let found = asked["suggestions"].as_array().unwrap().iter().find(|s| s["name"] == name);
            found.unwrap()["id"].as_str().unwrap().to_owned()
        };
        let (nginx, cron, ssh) = (id("service_nginx"), id("service_cron"), id("service_ssh"));

        // As the AI wrote it.
        let accept = format!("{uri}/{nginx}/accept");
        let (status, _) = call(&pool, &settings, "POST", &accept, &viewer, Some(json!({}))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, added) = call(&pool, &settings, "POST", &accept, &operator, Some(json!({}))).await;
        assert_eq!(status, StatusCode::CREATED, "{added}");
        assert_eq!(added["check"]["name"], "service_nginx");
        assert_eq!(added["check"]["server_id"], json!(web));
        assert_eq!(added["check"]["interval_ms"], 60000);
        assert_eq!(added["alerts"][0]["metric"], "monitorflow_service_nginx_active");
        assert_eq!(added["alerts"][0]["critical"], 1.0);
        let (status, _) = call(&pool, &settings, "POST", &accept, &operator, Some(json!({}))).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // Changed: checked again as a check added by hand.
        let accept = format!("{uri}/{cron}/accept");
        let too_often = Some(json!({ "interval_ms": 1000 }));
        let (status, _) = call(&pool, &settings, "POST", &accept, &operator, too_often).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let changes = json!({
            "params": { "units": "crond.service" },
            "interval_ms": 300000,
            "levels": { "warning": 1, "critical": null },
        });
        let (status, added) = call(&pool, &settings, "POST", &accept, &operator, Some(changes)).await;
        assert_eq!(status, StatusCode::CREATED, "{added}");
        assert_eq!(added["check"]["name"], "service_crond");
        assert_eq!(added["check"]["params"], json!({ "units": "crond.service" }));
        assert_eq!(added["check"]["interval_ms"], 300000);
        let alert = &added["alerts"][0];
        assert_eq!((alert["warning"].clone(), alert["critical"].clone()), (json!(1.0), json!(null)));

        // A name the server has meanwhile.
        sqlx::query(
            "INSERT INTO sensor_configs (server_id, kind, name, interval_ms, params)
             VALUES ($1, 'systemd', 'service_ssh', 60000, '{\"units\": \"ssh.service\"}')",
        )
        .bind(web)
        .execute(&pool)
        .await
        .unwrap();
        let accept = format!("{uri}/{ssh}/accept");
        let (status, _) = call(&pool, &settings, "POST", &accept, &operator, Some(json!({}))).await;
        assert_eq!(status, StatusCode::CONFLICT);

        let (_, list) = call(&pool, &settings, "GET", &uri, &viewer, None).await;
        assert_eq!(names(&list), ["service_ssh"]);
        let checks: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sensor_configs WHERE server_id = $1 ORDER BY name",
        )
        .bind(web)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(checks, ["service_crond", "service_nginx", "service_ssh"]);
        let accepted = audited(&pool, "ai_check_suggestion.accept").await;
        let summary: Vec<_> = accepted
            .iter()
            .map(|a| (a["id"].clone(), a["changed"].clone(), a["added"]["check"]["name"].clone()))
            .collect();
        assert_eq!(summary, [
            (json!(nginx), json!(false), json!("service_nginx")),
            (json!(cron), json!(true), json!("service_crond")),
        ]);
        assert!(accepted.iter().all(|a| a["source"] == "mock"));
    }
}

/// Whether the AI's last request listed `name` among earlier suggestions.
fn requests_mention(ai: &MockProvider, name: &str) -> bool {
    let requests = ai.suggest_requests();
    let last = requests.last().unwrap();
    last.context
        .iter()
        .any(|b| b.title == "Checks suggested by the AI before" && b.content.contains(name))
}
