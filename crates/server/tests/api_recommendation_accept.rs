//! Accepting check recommendations against a real PostgreSQL (ADR-0230):
//! only what the server recommends, the person's changes, all or nothing,
//! and the audit rows. Ignored without `DATABASE_URL`.

use api_support::{login, send};
use axum::http::StatusCode;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::Role;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

#[macro_use]
mod shared;
mod api_support;

/// Paris with a server and a built-in interval of 2 minutes, and Lyon.
async fn fleet(pool: &PgPool) -> (Uuid, Uuid, Uuid) {
    let paris: Uuid = sqlx::query_scalar(
        "INSERT INTO sites (name, check_interval_ms) VALUES ('paris', 120000) RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let lyon: Uuid = sqlx::query_scalar("INSERT INTO sites (name) VALUES ('lyon') RETURNING id")
        .fetch_one(pool)
        .await
        .unwrap();
    let server: Uuid = sqlx::query_scalar(
        "INSERT INTO servers (peer_id, site_id, hostname, os_family)
         VALUES ('web-01', $1, 'web-01', 'debian') RETURNING id",
    )
    .bind(paris)
    .fetch_one(pool)
    .await
    .unwrap();
    (paris, lyon, server)
}

/// What the agent of `server` saw.
async fn report(pool: &PgPool, server: Uuid, services: &[&str], ports: &[u16], share: bool) {
    let mounts = if share {
        json!([{ "path": "/mnt/backup", "fs_type": "nfs4", "source_host": "nas.example.com" }])
    } else {
        json!([])
    };
    let ports: Vec<Value> = ports
        .iter()
        .map(|p| json!({ "port": p, "loopback_only": false, "local": true }))
        .collect();
    sqlx::query(
        "INSERT INTO server_discovery (server_id, report, reported_at) VALUES ($1, $2, now())
         ON CONFLICT (server_id) DO UPDATE SET report = EXCLUDED.report",
    )
    .bind(server)
    .bind(json!({ "services": services, "ports": ports, "mounts": mounts }))
    .execute(pool)
    .await
    .unwrap();
}

/// The server's own checks: name, interval, params.
async fn checks(pool: &PgPool, server: Uuid) -> Vec<(String, i64, Value)> {
    sqlx::query_as(
        "SELECT name, interval_ms, params FROM sensor_configs WHERE server_id = $1 ORDER BY name",
    )
    .bind(server)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The server's own alerts: metric, warning, critical, duration.
async fn alerts(pool: &PgPool, server: Uuid) -> Vec<(String, Option<f64>, Option<f64>, i32)> {
    sqlx::query_as(
        "SELECT metric, warning, critical, duration_s FROM thresholds
         WHERE server_id = $1 ORDER BY metric",
    )
    .bind(server)
    .fetch_all(pool)
    .await
    .unwrap()
}

db_tests! {
    #[sqlx::test]
    async fn accepts_what_the_server_recommends_with_the_changes(pool: PgPool) {
        let (paris, lyon, server) = fleet(&pool).await;
        report(&pool, server, &["postgresql@16-main.service"], &[5432], true).await;
        let uri = format!("/api/servers/{server}/recommendations");
        let accept = format!("{uri}/accept");
        let viewer = login(&pool, "viewer", Role::Viewer, GrantScope::Site(paris)).await;
        let operator = login(&pool, "alice", Role::Operator, GrantScope::Site(paris)).await;
        let stranger = login(&pool, "lyon-op", Role::Operator, GrantScope::Site(lyon)).await;
        let postgres = json!({ "accept": [{ "key": "postgresql" }] });

        let (status, _) = send(&pool, "POST", &accept, &viewer, Some(postgres.clone())).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = send(&pool, "POST", &accept, &stranger, Some(postgres)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, body) =
            send(&pool, "POST", &accept, &operator, Some(json!({ "accept": [{ "key": "redis" }] }))).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");

        let body = json!({ "accept": [
            { "key": "postgresql", "changes": [{
                // The parameters in another order than listed name the same check.
                "check": { "kind": "port", "params": { "host": "127.0.0.1", "port": "5432" } },
                "interval_ms": 300_000,
                "alerts": [{ "metric": "up", "warning": 1, "critical": null }],
            }] },
            { "key": "share:/mnt/backup", "changes": [{
                // The check sent whole, as listed: its other fields are ignored.
                "check": { "kind": "port", "params": { "port": "2049", "host": "nas.example.com" },
                           "interval_ms": null, "alerts": [] },
                "alerts": [{ "metric": "up", "warning": null, "critical": null }],
            }] },
        ] });
        let (status, body) = send(&pool, "POST", &accept, &operator, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let added: Vec<(&str, &str, usize)> = body["added"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| {
                let alerts = a["alerts"].as_array().unwrap().len();
                (a["key"].as_str().unwrap(), a["check"]["name"].as_str().unwrap(), alerts)
            })
            .collect();
        assert_eq!(
            added,
            [
                ("postgresql", "service_postgresql_16_main", 1),
                ("postgresql", "port_5432", 1),
                ("share:/mnt/backup", "port_2049_nas_example_com", 0),
            ]
        );
        assert_eq!(
            checks(&pool, server).await,
            [
                ("port_2049_nas_example_com".into(), 120_000, json!({ "port": "2049", "host": "nas.example.com" })),
                ("port_5432".into(), 300_000, json!({ "port": "5432", "host": "127.0.0.1" })),
                ("service_postgresql_16_main".into(), 120_000, json!({ "units": "postgresql@16-main.service" })),
            ]
        );
        assert_eq!(
            alerts(&pool, server).await,
            [
                ("monitorflow_port_5432_up".into(), Some(1.0), None, 60),
                ("monitorflow_service_postgresql_16_main_active".into(), None, Some(1.0), 60),
            ]
        );

        // Covered now: nothing left to recommend, and accepting again is refused.
        let (_, list) = send(&pool, "GET", &uri, &viewer, None).await;
        assert_eq!(list["recommendations"], json!([]));
        let again = json!({ "accept": [{ "key": "postgresql" }] });
        let (status, _) = send(&pool, "POST", &accept, &operator, Some(again)).await;
        assert_eq!(status, StatusCode::CONFLICT);

        // One audit row per recommendation, none per check.
        let rows: Vec<(String, Option<String>, Value)> = sqlx::query_as(
            "SELECT action, target_id, details FROM audit_log
             WHERE action LIKE 'check_recommendation.%' OR action LIKE 'sensor_config.%'
                OR action LIKE 'threshold.%'
             ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let summary: Vec<(&str, Option<&str>, &str, usize)> = rows
            .iter()
            .map(|(action, target, details)| {
                let checks = details["checks"].as_array().map_or(0, Vec::len);
                (action.as_str(), target.as_deref(), details["key"].as_str().unwrap_or(""), checks)
            })
            .collect();
        let target = server.to_string();
        assert_eq!(
            summary,
            [
                ("check_recommendation.accept", Some(target.as_str()), "postgresql", 2),
                ("check_recommendation.accept", Some(target.as_str()), "share:/mnt/backup", 1),
            ]
        );
        let first = &rows[0].2["checks"][0];
        assert_eq!(first["check"]["name"], "service_postgresql_16_main");
        assert_eq!(first["alerts"][0]["metric"], "monitorflow_service_postgresql_16_main_active");
    }

    #[sqlx::test]
    async fn adds_all_or_nothing(pool: PgPool) {
        let (paris, _, server) = fleet(&pool).await;
        report(&pool, server, &["redis-server.service"], &[6379], false).await;
        let accept = format!("/api/servers/{server}/recommendations/accept");
        let operator = login(&pool, "alice", Role::Operator, GrantScope::Site(paris)).await;
        let redis = json!({ "accept": [{ "key": "redis" }] });

        // The site checks another host's port 6379 under the name the new check takes.
        let (status, body) = send(
            &pool,
            "POST",
            &format!("/api/sites/{paris}/sensor_configs"),
            &operator,
            Some(json!({ "kind": "port", "name": "port_6379", "interval_ms": 60_000,
                         "params": { "port": "6379", "host": "192.0.2.7" } })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let (status, body) = send(&pool, "POST", &accept, &operator, Some(redis.clone())).await;
        assert_eq!((status, body["code"].as_str()), (StatusCode::CONFLICT, Some("conflict")), "{body}");
        assert!(body["error"].as_str().unwrap().contains("`port_6379` exists already"), "{body}");
        assert_eq!(checks(&pool, server).await, []);

        // A change refused by the checks' validation leaves nothing either.
        let bad_port = json!({ "accept": [{ "key": "redis", "changes": [{
            "check": { "kind": "port", "params": { "port": "6379", "host": "127.0.0.1" } },
            "params": { "port": "99999", "host": "127.0.0.1" },
        }] }] });
        let (status, _) = send(&pool, "POST", &accept, &operator, Some(bad_port)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(checks(&pool, server).await, []);

        // A change to a check the recommendation does not propose.
        let other = json!({ "accept": [{ "key": "redis", "changes": [{
            "check": { "kind": "port", "params": { "port": "6380", "host": "127.0.0.1" } },
        }] }] });
        let (status, _) = send(&pool, "POST", &accept, &operator, Some(other)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        // Or to an alert it does not propose.
        let latency = json!({ "accept": [{ "key": "redis", "changes": [{
            "check": { "kind": "port", "params": { "port": "6379", "host": "127.0.0.1" } },
            "alerts": [{ "metric": "latency", "warning": 1, "critical": null }],
        }] }] });
        let (status, body) = send(&pool, "POST", &accept, &operator, Some(latency)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");

        // Renamed by a change, the port check fits; the service's old alert is replaced.
        sqlx::query(
            "INSERT INTO thresholds (server_id, metric, comparison, critical, duration_s)
             VALUES ($1, 'monitorflow_service_redis_server_active', '<', 1, 600)",
        )
        .bind(server)
        .execute(&pool)
        .await
        .unwrap();
        let moved = json!({ "accept": [{ "key": "redis", "changes": [{
            "check": { "kind": "port", "params": { "port": "6379", "host": "127.0.0.1" } },
            "params": { "port": "6380", "host": "127.0.0.1" },
        }] }] });
        let (status, body) = send(&pool, "POST", &accept, &operator, Some(moved)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let names: Vec<String> = checks(&pool, server).await.into_iter().map(|(n, ..)| n).collect();
        assert_eq!(names, ["port_6380", "service_redis_server"]);
        assert_eq!(
            alerts(&pool, server).await,
            [
                ("monitorflow_port_6380_up".into(), None, Some(1.0), 60),
                ("monitorflow_service_redis_server_active".into(), None, Some(1.0), 60),
            ]
        );
    }
}
