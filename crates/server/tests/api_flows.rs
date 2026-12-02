//! Traffic flows through the API and PostgreSQL (ADR-0184): who
//! receives a device's flows, what probes are sent, reports written,
//! summed into hours and read back. Ignored without `DATABASE_URL`.

use api_support::{login, send};
use axum::http::StatusCode;
use jiff::SignedDuration;
use monitorflow_common::proto::v1::{FlowConversation, FlowReport, FlowTop};
use monitorflow_common::time::Timestamp;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::Role;
use monitorflow_server::flows::store;
use monitorflow_server::probes::ProbeStore;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

#[macro_use]
mod shared;
mod api_support;

async fn site(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO sites (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn relay(pool: &PgPool, site: Uuid, peer: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO relays (peer_id, site_id, name) VALUES ($1, $2, $1) RETURNING id",
    )
    .bind(peer)
    .bind(site)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn top(dimension: &str, key: &str, bytes: u64) -> FlowTop {
    FlowTop {
        dimension: dimension.into(),
        key: key.into(),
        bytes,
        packets: 1,
    }
}

fn report(device: &str, start_ms: i64) -> FlowReport {
    FlowReport {
        device: device.into(),
        start_unix_ms: start_ms,
        seconds: 60,
        bytes: 10_000,
        packets: 10,
        tops: vec![
            top("src", "192.0.2.15", 8_000),
            top("src", "192.0.2.16", 1_000),
            top("dst", "198.51.100.1", 9_000),
            top("app", "tcp/443", 9_000),
            top("protocol", "tcp", 10_000),
            top("in", "3", 10_000),
            top("out", "0", 10_000),
            top("nonsense", "x", 1),
        ],
        conversations: vec![FlowConversation {
            src: "192.0.2.15".into(),
            dst: "198.51.100.1".into(),
            app: "tcp/443".into(),
            input: 3,
            output: 0,
            bytes: 8_000,
            packets: 8,
        }],
    }
}

db_tests! {
    #[sqlx::test]
    async fn exporters_are_set_sent_to_their_probe_and_read(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let lyon = site(&pool, "lyon").await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(paris)).await;
        let viewer = login(&pool, "viewer", Role::Viewer, GrantScope::Site(paris)).await;
        let stranger = login(&pool, "lyon-op", Role::Operator, GrantScope::Site(lyon)).await;
        let relay_id = relay(&pool, paris, "relay-paris").await;
        let (status, router) = send(&pool, "POST", "/api/devices", &operator, Some(json!({"site_id": paris, "name": "Router", "address": "192.0.2.1", "ping": false}))).await;
        assert_eq!(status, StatusCode::CREATED, "{router}");
        let id = router["id"].as_str().unwrap().to_owned();
        let path = format!("/api/devices/{id}/flow-exporter");

        assert_eq!(send(&pool, "GET", &path, &viewer, None).await.0, StatusCode::NOT_FOUND);
        assert_eq!(send(&pool, "PUT", &path, &viewer, Some(json!({}))).await.0, StatusCode::FORBIDDEN);
        assert_eq!(send(&pool, "GET", &path, &stranger, None).await.0, StatusCode::NOT_FOUND);
        let (status, error) = send(&pool, "PUT", &path, &operator, Some(json!({"source_address": "a b"}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");

        // The site's relay by default.
        let (status, view) = send(&pool, "PUT", &path, &operator, Some(json!({}))).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!(view["probe"], json!(relay_id));
        assert_eq!(view["relay_name"], "relay-paris");
        assert_eq!(view["address"], "192.0.2.1");
        assert_eq!(view["last_flow_at"], Value::Null);
        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        let set = &sets["relay-paris"];
        assert_eq!(set.exporters.len(), 1);
        assert_eq!(set.exporters[0].addresses, ["192.0.2.1"]);
        assert_eq!(set.sites[&set.exporters[0].device], "paris");
        assert!(set.to_proto().flow_exporters.len() == 1);

        // The central server, from a loopback.
        let (_, view) = send(&pool, "PUT", &path, &operator, Some(json!({"probe": "central", "source_address": "192.0.2.254"}))).await;
        assert_eq!((view["probe"].as_str(), view["address"].as_str()), (Some("central"), Some("192.0.2.254")));
        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        assert!(sets.get("relay-paris").is_none_or(|s| s.exporters.is_empty()));
        assert_eq!(sets["central"].exporters[0].addresses, ["192.0.2.254"]);
        let actions: Vec<String> = sqlx::query_scalar(
            "SELECT action FROM audit_log WHERE action LIKE 'device.flow%' ORDER BY id")
            .fetch_all(&pool).await.unwrap();
        assert_eq!(actions, ["device.flow_exporter_update", "device.flow_exporter_update"]);

        // Reports are written, out-of-time ones and other devices dropped.
        let peer = router["peer_id"].as_str().unwrap().to_owned();
        let now = Timestamp::now();
        let minute = now.floor(SignedDuration::from_mins(1)) - SignedDuration::from_mins(2);
        let ms = minute.as_millisecond();
        store::insert(&pool, &[report(&peer, ms), report(&peer, ms), report("unknown", ms),
                               report(&peer, ms - 3 * 3_600_000)], now).await.unwrap();
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM flow_tops").fetch_one(&pool).await.unwrap();
        assert_eq!(rows, 8, "total and 7 keys, the unknown dimension left out");
        let bytes: i64 = sqlx::query_scalar("SELECT bytes FROM flow_tops WHERE dimension = 'total'")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(bytes, 20_000, "the same window twice adds up");

        let flows = format!("/api/devices/{id}/flows?by=app");
        let (status, view) = send(&pool, "GET", &flows, &viewer, None).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!(view["bytes"], 20_000);
        let src = view["dimensions"].as_array().unwrap().iter().find(|d| d["dimension"] == "src").unwrap();
        assert_eq!(src["keys"][0]["key"], "192.0.2.15");
        assert_eq!(src["other_bytes"], 2_000);
        let app = view["dimensions"].as_array().unwrap().iter().find(|d| d["dimension"] == "app").unwrap();
        assert_eq!(app["keys"][0]["label"], "HTTPS");
        assert_eq!(view["chart"]["keys"][0]["key"], "tcp/443");
        let points = view["chart"]["points"].as_array().unwrap();
        assert!((60..=61).contains(&points.len()), "{}", points.len());
        assert!(points.iter().any(|p| p["values"][0].as_f64() == Some(18_000.0 * 8.0 / 60.0)), "{points:?}");
        let (_, filtered) = send(&pool, "GET", &format!("/api/devices/{id}/flows?address=192.0.2.15&by=dst"), &viewer, None).await;
        assert_eq!(filtered["address"], "192.0.2.15");
        assert_eq!(filtered["bytes"], 16_000);
        assert_eq!(filtered["chart"]["keys"][0]["key"], "198.51.100.1");
        let (status, _) = send(&pool, "GET", &format!("/api/devices/{id}/flows?by=port"), &viewer, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(send(&pool, "GET", &flows, &stranger, None).await.0, StatusCode::NOT_FOUND);
        let (_, view) = send(&pool, "GET", &path, &viewer, None).await;
        assert!(view["last_flow_at"].is_string());

        // Stopped: no probe gets it, what was stored stays.
        assert_eq!(send(&pool, "DELETE", &path, &operator, None).await.0, StatusCode::NO_CONTENT);
        assert_eq!(send(&pool, "DELETE", &path, &operator, None).await.0, StatusCode::NOT_FOUND);
        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        assert!(sets.values().all(|s| s.exporters.is_empty()));
        assert_eq!(send(&pool, "GET", &flows, &viewer, None).await.1["bytes"], 20_000);
    }

    #[sqlx::test]
    async fn old_minutes_become_hours_then_expire(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO servers (peer_id, site_id, hostname, os_family, kind, address, package_updates)
             VALUES ('router', $1, 'router', 'device', 'device', '192.0.2.1', false) RETURNING id")
            .bind(paris).fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO flow_exporters (server_id, probe) VALUES ($1, 'central')")
            .bind(id).execute(&pool).await.unwrap();
        // Three minutes of one hour, 50 hours ago; written as if then.
        let now = Timestamp::now();
        let hour = (now - SignedDuration::from_hours(50)).floor(SignedDuration::from_hours(1));
        for m in 0..3 {
            let at = hour + SignedDuration::from_mins(m);
            store::insert(&pool, &[report("router", at.as_millisecond())], at + SignedDuration::from_secs(70)).await.unwrap();
        }
        // And a recent minute, which stays.
        let recent = (now - SignedDuration::from_mins(5)).floor(SignedDuration::from_mins(1));
        store::insert(&pool, &[report("router", recent.as_millisecond())], now).await.unwrap();
        let done = store::maintain(&pool, now).await.unwrap();
        assert_eq!(done.minutes_summed, 3 * 8 + 3, "tops and conversations of the 3 old minutes");
        let (seconds, bytes): (i32, i64) = sqlx::query_as(
            "SELECT seconds, bytes FROM flow_tops WHERE dimension = 'total' AND at = $1")
            .bind(hour).fetch_one(&pool).await.unwrap();
        assert_eq!((seconds, bytes), (3600, 30_000));
        let conversation: i64 = sqlx::query_scalar(
            "SELECT bytes FROM flow_conversations WHERE seconds = 3600").fetch_one(&pool).await.unwrap();
        assert_eq!(conversation, 24_000);
        let minutes: i64 = sqlx::query_scalar("SELECT count(*) FROM flow_tops WHERE seconds = 60")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(minutes, 8, "the recent minute");
        // Again: nothing more to sum.
        assert!(!store::maintain(&pool, now).await.unwrap().any());
        // A month later the hour is gone.
        let later = store::maintain(&pool, now + SignedDuration::from_hours(31 * 24)).await.unwrap();
        assert!(later.dropped >= 8, "{later:?}");
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM flow_tops WHERE seconds = 3600")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(left, 0);
    }
}
