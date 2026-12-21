//! How often a site's agents look at what runs, and "Scan now" (ADR-0232),
//! against a real PostgreSQL: roles, bounds, audit, and when a scan is
//! refused. Ignored without `DATABASE_URL`.

use api_support::{login, send, send_to};
use axum::http::StatusCode;
use monitorflow_common::time::Timestamp;
use monitorflow_common::tls::PeerRole;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::{ApiSettings, ApiState, Role};
use monitorflow_server::grpc::{Counters, PeerInfo, Registry};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

#[macro_use]
mod shared;
mod api_support;

/// The site paris with the server of agent `web-01`, and whether its
/// agent takes discovery settings.
async fn paris(pool: &PgPool, takes: bool) -> (Uuid, Uuid) {
    let site: Uuid = sqlx::query_scalar("INSERT INTO sites (name) VALUES ('paris') RETURNING id")
        .fetch_one(pool)
        .await
        .unwrap();
    let server: Uuid = sqlx::query_scalar(
        "INSERT INTO servers (peer_id, site_id, hostname, os_family, discovery_settings)
         VALUES ('web-01', $1, 'web-01', 'debian', $2) RETURNING id",
    )
    .bind(site)
    .bind(takes)
    .fetch_one(pool)
    .await
    .unwrap();
    (site, server)
}

/// A router whose registry sees `web-01` connected to another instance.
fn connected(pool: &PgPool) -> ApiState {
    let registry = Registry::default();
    let now = Timestamp::now();
    registry.set_remote(vec![PeerInfo {
        id: "web-01".into(),
        role: PeerRole::Agent,
        via_relay: None,
        relay_path: Vec::new(),
        connection: 0,
        cert_serial: None,
        agent_version: String::new(),
        hostname: "web-01".into(),
        connected_at: now,
        last_seen: now,
        last_sequence: 0,
        counters: Counters::default(),
        sensor_revision_sent: None,
        sensor_revision_applied: None,
    }]);
    ApiState::new(pool.clone(), registry, ApiSettings::default())
}

async fn audit(pool: &PgPool, action: &str) -> Vec<(Option<String>, Value)> {
    sqlx::query_as("SELECT target_id, details FROM audit_log WHERE action = $1 ORDER BY id")
        .bind(action)
        .fetch_all(pool)
        .await
        .unwrap()
}

db_tests! {
    #[sqlx::test]
    async fn operators_set_the_interval_of_a_site(pool: PgPool) {
        let (site, _) = paris(&pool, true).await;
        let uri = format!("/api/sites/{site}/discovery-interval");
        let viewer = login(&pool, "paris-viewer", Role::Viewer, GrantScope::Site(site)).await;
        let operator = login(&pool, "paris-op", Role::Operator, GrantScope::Site(site)).await;

        assert_eq!(send(&pool, "GET", &uri, &viewer, None).await, (StatusCode::OK, json!({ "interval_s": 300 })));
        let hourly = Some(json!({ "interval_s": 3600 }));
        assert_eq!(send(&pool, "PUT", &uri, &viewer, hourly.clone()).await.0, StatusCode::FORBIDDEN);
        for bad in [json!({ "interval_s": 59 }), json!({ "interval_s": 86_401 }), json!({ "interval_s": "1h" }), json!({})] {
            let (status, _) = send(&pool, "PUT", &uri, &operator, Some(bad.clone())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        }
        assert_eq!(send(&pool, "PUT", &uri, &operator, hourly.clone()).await, (StatusCode::OK, json!({ "interval_s": 3600 })));
        // The same again changes nothing and is not audited twice.
        assert_eq!(send(&pool, "PUT", &uri, &operator, hourly).await.0, StatusCode::OK);
        assert_eq!(send(&pool, "GET", &uri, &viewer, None).await.1, json!({ "interval_s": 3600 }));
        assert_eq!(
            audit(&pool, "site.discovery_interval").await,
            [(Some(site.to_string()), json!({ "before": 300, "after": 3600 }))]
        );
        let other = format!("/api/sites/{}/discovery-interval", Uuid::new_v4());
        assert_eq!(send(&pool, "GET", &other, &viewer, None).await.0, StatusCode::NOT_FOUND);
    }

    #[sqlx::test]
    async fn scan_now_asks_a_connected_agent_that_takes_it(pool: PgPool) {
        let (site, server) = paris(&pool, true).await;
        let viewer = login(&pool, "paris-viewer", Role::Viewer, GrantScope::Site(site)).await;
        let operator = login(&pool, "paris-op", Role::Operator, GrantScope::Site(site)).await;
        let state_uri = format!("/api/servers/{server}/discovery");
        let scan_uri = format!("/api/servers/{server}/discovery/scan");

        assert_eq!(
            send(&pool, "GET", &state_uri, &viewer, None).await,
            (StatusCode::OK, json!({ "interval_s": 300, "takes_settings": true, "scan": null }))
        );
        assert_eq!(send_to(connected(&pool), "POST", &scan_uri, &viewer, None).await.0, StatusCode::FORBIDDEN);
        // Not connected: the request would wait unseen.
        let (status, body) = send(&pool, "POST", &scan_uri, &operator, None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");

        let (status, body) = send_to(connected(&pool), "POST", &scan_uri, &operator, None).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        assert_eq!((body["scan"]["waiting"].clone(), body["scan"]["answered_at"].clone()), (json!(true), Value::Null));
        let scan_id: Uuid = sqlx::query_scalar("SELECT scan_id FROM discovery_scans WHERE server_id = $1")
            .bind(server)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            audit(&pool, "discovery.scan").await,
            [(Some(server.to_string()), json!({ "scan_id": scan_id, "agent_id": "web-01" }))]
        );

        // The agent's answer ends the wait.
        assert!(monitorflow_server::discovery_settings::answered(&pool, "web-01", &scan_id.to_string()).await.unwrap());
        let (_, body) = send(&pool, "GET", &state_uri, &viewer, None).await;
        assert_eq!(body["scan"]["waiting"], json!(false));
        assert!(body["scan"]["answered_at"].is_string());

        // Another scan replaces it.
        assert_eq!(send_to(connected(&pool), "POST", &scan_uri, &operator, None).await.0, StatusCode::ACCEPTED);
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM discovery_scans WHERE answered_at IS NULL")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[sqlx::test]
    async fn an_older_agent_cannot_scan_now(pool: PgPool) {
        let (site, server) = paris(&pool, false).await;
        let operator = login(&pool, "paris-op", Role::Operator, GrantScope::Site(site)).await;
        let (_, body) = send(&pool, "GET", &format!("/api/servers/{server}/discovery"), &operator, None).await;
        assert_eq!(body["takes_settings"], json!(false));
        let uri = format!("/api/servers/{server}/discovery/scan");
        let (status, body) = send_to(connected(&pool), "POST", &uri, &operator, None).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(body["error"].as_str().unwrap().contains("Update the agent"), "{body}");
        assert!(audit(&pool, "discovery.scan").await.is_empty());
    }
}
