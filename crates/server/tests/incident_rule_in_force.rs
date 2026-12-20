//! The rule in force on an incident (ADR-0226): `threshold_now` of the
//! incident detail is the rule the engine judges the series with, after
//! an edit and with an override for one instance, while `threshold` keeps
//! the copy taken when the incident opened. Ignored without
//! `DATABASE_URL`.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use monitorflow_common::proto::v1::{Sample, SampleBatch};
use monitorflow_common::time::Timestamp;
use monitorflow_server::alerting::{AlertStore, Alerts, EngineSettings, LogNotifier, SeriesKey};
use monitorflow_server::api::{v1, ApiSettings, ApiState, Role};
use monitorflow_server::grpc::Registry;
use monitorflow_server::ingest::{check_batch, Identity};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

#[macro_use]
mod alert_common;

use alert_common::{base, call_as, server, session, site, threshold, DISK, S};

async fn engine(pool: &PgPool) -> Alerts {
    let settings = EngineSettings {
        poll_interval: Duration::from_millis(50),
        ..EngineSettings::default()
    };
    Alerts::start(
        AlertStore::new(pool.clone()),
        settings,
        Arc::new(LogNotifier),
    )
    .await
    .unwrap()
}

/// Submits `(instance, seconds after t0, value)` disk samples of web-01.
async fn feed(alerts: &Alerts, t0: i64, samples: &[(&str, i64, f64)]) {
    let identity = Identity {
        peer: "web-01".into(),
        site: "paris".into(),
    };
    for &(instance, t, value) in samples {
        let batch = SampleBatch {
            samples: vec![Sample {
                sensor: "disk_used_ratio".into(),
                instance: instance.into(),
                timestamp_unix_ms: t0 + t * S,
                value,
                labels: Default::default(),
            }],
        };
        let checked = check_batch(&identity, batch, Timestamp::now().as_millisecond());
        assert_eq!(checked.invalid, 0);
        assert!(alerts.submit(&checked.series));
    }
    alerts.flush().await;
}

/// The incident of `instance` and its state, severity.
async fn incident(pool: &PgPool, instance: &str) -> (Uuid, String, String) {
    sqlx::query_as(
        "SELECT id, state, severity FROM incidents WHERE instance = $1
         ORDER BY opened_at DESC LIMIT 1",
    )
    .bind(instance)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn detail(pool: &PgPool, cookie: &str, id: Uuid) -> Value {
    let (status, body) = call_as(pool, cookie, "GET", &format!("/api/incidents/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

/// What the shared helper answers for a disk series of `server`.
async fn in_force(pool: &PgPool, server: Uuid, instance: &str) -> Value {
    let key = SeriesKey::value(server, DISK, instance);
    let rule = AlertStore::new(pool.clone())
        .rule_in_force(&key)
        .await
        .unwrap();
    rule.map_or(Value::Null, |r| r.snapshot())
}

/// Waits for the engine to take a threshold change.
async fn reloaded() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

db_tests! {
    #[sqlx::test]
    async fn the_detail_shows_the_rule_the_engine_judges_with(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let web = server(&pool, "web-01", paris).await;
        // Every disk of the site at 85%; web-01's /data at 60%.
        let every = threshold(&pool, (Some(paris), None), None, Some(0.85), 0, true).await;
        let data = threshold(&pool, (None, Some(web)), Some("/data"), Some(0.6), 0, true).await;
        let alice = session(&pool, "alice", Role::Viewer, None).await;
        let alerts = engine(&pool).await;
        let t0 = base();
        feed(&alerts, t0, &[("/", 0, 0.9), ("/data", 0, 0.7)]).await;
        let (root, state, _) = incident(&pool, "/").await;
        assert_eq!(state, "open");

        // Unchanged: the copy and the rule in force agree.
        let body = detail(&pool, &alice, root).await;
        assert_eq!(body["threshold"]["warning"], 0.85);
        assert_eq!(body["threshold_now"], body["threshold"]);
        assert_eq!(body["threshold_now"], in_force(&pool, web, "/").await);

        // The rule for the exact instance wins over the site's.
        let (data_id, _, _) = incident(&pool, "/data").await;
        let body = detail(&pool, &alice, data_id).await;
        assert_eq!(body["threshold_now"]["instance"], "/data");
        assert_eq!(body["threshold_now"]["warning"], 0.6);
        assert_eq!(body["threshold_now"], in_force(&pool, web, "/data").await);

        // Lowered after the incident opened: the copy stays, the rule in
        // force moves, and only for the series it judges.
        sqlx::query("UPDATE thresholds SET warning = 0.8, critical = 0.9 WHERE id = $1")
            .bind(every)
            .execute(&pool)
            .await
            .unwrap();
        reloaded().await;
        let body = detail(&pool, &alice, root).await;
        assert_eq!((&body["threshold"]["warning"], &body["threshold"]["critical"]), (&json!(0.85), &json!(0.95)));
        assert_eq!((&body["threshold_now"]["warning"], &body["threshold_now"]["critical"]), (&json!(0.8), &json!(0.9)));
        assert_eq!(body["threshold_now"], in_force(&pool, web, "/").await);
        let body = detail(&pool, &alice, data_id).await;
        assert_eq!(body["threshold_now"]["warning"], 0.6);

        // The engine judges by it: 82% would resolve under the copy (85%)
        // and stays a warning; 92% is critical only under the new 90%.
        feed(&alerts, t0, &[("/", 60, 0.82)]).await;
        assert_eq!(incident(&pool, "/").await, (root, "open".into(), "warning".into()));
        let body = detail(&pool, &alice, root).await;
        assert_eq!(body["reason"], "82% used is above the warning limit of 80%");
        feed(&alerts, t0, &[("/", 120, 0.92)]).await;
        assert_eq!(incident(&pool, "/").await, (root, "open".into(), "critical".into()));
        let body = detail(&pool, &alice, root).await;
        assert_eq!(body["reason"], "92% used is above the critical limit of 90%");
        // The list keeps the copy.
        let (_, list) = call_as(&pool, &alice, "GET", "/api/incidents", None).await;
        let listed = list["incidents"].as_array().unwrap().iter().find(|i| i["id"] == json!(root)).unwrap();
        assert!(listed.get("threshold_now").is_none());
        assert_eq!(listed["threshold"]["critical"], 0.95);
        // Below the new warning limit it resolves.
        feed(&alerts, t0, &[("/", 180, 0.79)]).await;
        assert_eq!(incident(&pool, "/").await.1, "resolved");

        // Muted: no rule judges /data any more.
        sqlx::query("UPDATE thresholds SET enabled = false WHERE id = $1")
            .bind(data)
            .execute(&pool)
            .await
            .unwrap();
        let body = detail(&pool, &alice, data_id).await;
        assert_eq!(body["threshold_now"], Value::Null);
        assert_eq!(in_force(&pool, web, "/data").await, Value::Null);
        assert_eq!(body["threshold"]["warning"], 0.6);
    }

    #[sqlx::test]
    async fn no_rule_is_in_force_for_offline_or_unwatched_series(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let web = server(&pool, "web-01", paris).await;
        let alice = session(&pool, "alice", Role::Viewer, None).await;
        let offline: Uuid = sqlx::query_scalar(
            "INSERT INTO incidents (server_id, metric, instance, severity, opened_at, last_value,
                                    last_value_at, peak_value, threshold)
             VALUES ($1, 'offline', '', 'critical', now(), 0, now(), 0,
                     '{\"metric\": \"offline\", \"after_s\": 300}')
             RETURNING id",
        )
        .bind(web)
        .fetch_one(&pool)
        .await
        .unwrap();
        let body = detail(&pool, &alice, offline).await;
        assert_eq!(body["threshold_now"], Value::Null);
        assert_eq!(body["threshold"]["after_s"], 300);

        // A metric no row and no default watches.
        let load: Uuid = sqlx::query_scalar(
            "INSERT INTO incidents (server_id, metric, instance, severity, opened_at, last_value,
                                    last_value_at, peak_value, threshold)
             VALUES ($1, 'monitorflow_cpu_load1', '', 'warning', now(), 9, now(), 9,
                     '{\"metric\": \"monitorflow_cpu_load1\", \"comparison\": \">\", \"warning\": 8}')
             RETURNING id",
        )
        .bind(web)
        .fetch_one(&pool)
        .await
        .unwrap();
        let body = detail(&pool, &alice, load).await;
        assert_eq!(body["threshold_now"], Value::Null);
        // Its reason still comes from the copy.
        let reason = body["reason"].as_str().unwrap();
        assert!(reason.ends_with("above the warning limit of 8"), "{reason}");
    }

    #[sqlx::test]
    async fn a_key_reads_the_rule_in_force_through_v1(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let web = server(&pool, "web-01", paris).await;
        threshold(&pool, (None, Some(web)), None, Some(0.7), 0, true).await;
        let alerts = engine(&pool).await;
        feed(&alerts, base(), &[("/", 0, 0.75)]).await;
        let (id, _, _) = incident(&pool, "/").await;
        let app = v1::app(ApiState::new(pool.clone(), Registry::default(), ApiSettings::default()));
        let admin = session(&pool, "alice", Role::Administrator, None).await;
        let (status, made) =
            call_as(&pool, &admin, "POST", "/api/api-keys", Some(json!({"name": "ci"}))).await;
        assert_eq!(status, StatusCode::CREATED, "{}", made["error"]);
        let key = made["secret"].as_str().unwrap();
        let request = Request::get(format!("/api/v1/incidents/{id}"))
            .header("authorization", format!("Bearer {key}"))
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["threshold_now"]["warning"], 0.7);
        assert_eq!(body["threshold_now"], in_force(&pool, web, "/").await);
    }
}
