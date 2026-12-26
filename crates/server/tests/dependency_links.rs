//! Links between the checks of a server (ADR-0249) against a real
//! PostgreSQL: set when recommendations are accepted and after a report,
//! for checks that exist already too, removed when contradicted, never set
//! again once someone undid them. Ignored without `DATABASE_URL`.

use api_support::{login, send};
use axum::http::StatusCode;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::Role;
use monitorflow_server::dependencies::links;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

#[macro_use]
mod shared;
mod api_support;

async fn web(pool: &PgPool) -> (Uuid, Uuid) {
    let site: Uuid = sqlx::query_scalar("INSERT INTO sites (name) VALUES ('paris') RETURNING id")
        .fetch_one(pool)
        .await
        .unwrap();
    let server = sqlx::query_scalar(
        "INSERT INTO servers (peer_id, site_id, hostname, os_family)
         VALUES ('web-01', $1, 'web-01', 'debian') RETURNING id",
    )
    .bind(site)
    .fetch_one(pool)
    .await
    .unwrap();
    (site, server)
}

/// What the agent saw, then what its report leads to.
async fn report(pool: &PgPool, server: Uuid, services: &[&str], ports: &[u16]) {
    let ports: Vec<Value> = ports
        .iter()
        .map(|p| json!({ "port": p, "loopback_only": false, "local": true }))
        .collect();
    sqlx::query(
        "INSERT INTO server_discovery (server_id, report, reported_at) VALUES ($1, $2, now())
         ON CONFLICT (server_id) DO UPDATE SET report = EXCLUDED.report",
    )
    .bind(server)
    .bind(json!({ "services": services, "ports": ports, "mounts": [] }))
    .execute(pool)
    .await
    .unwrap();
    links::refresh_peer(pool, "web-01").await.unwrap();
}

/// The checks discovery proposes for nginx, as added by hand long ago.
async fn nginx_checks(pool: &PgPool, server: Uuid) {
    for (kind, name, params) in [
        (
            "systemd",
            "service_nginx",
            json!({ "units": "nginx.service" }),
        ),
        (
            "port",
            "port_80",
            json!({ "host": "127.0.0.1", "port": "80" }),
        ),
        ("http", "http", json!({ "url": "http://127.0.0.1/" })),
    ] {
        sqlx::query(
            "INSERT INTO sensor_configs (server_id, kind, name, interval_ms, params)
             VALUES ($1, $2, $3, 60000, $4)",
        )
        .bind(server)
        .bind(kind)
        .bind(name)
        .bind(params)
        .execute(pool)
        .await
        .unwrap();
    }
}

/// `child < parent (reason)` of each dependency of `server`.
async fn set(pool: &PgPool, server: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT format('%s < %s (%s)', check_name, parent_check_name, coalesce(reason, 'by hand'))
         FROM dependencies WHERE server_id = $1 ORDER BY check_name",
    )
    .bind(server)
    .fetch_all(pool)
    .await
    .unwrap()
}

const CHAIN: [&str; 2] = [
    "http < port_80 (same_address)",
    "port_80 < service_nginx (same_service)",
];

db_tests! {
    #[sqlx::test]
    async fn accepting_nginx_links_its_three_checks(pool: PgPool) {
        let (paris, server) = web(&pool).await;
        report(&pool, server, &["nginx.service"], &[80]).await;
        assert!(set(&pool, server).await.is_empty());
        let operator = login(&pool, "alice", Role::Operator, GrantScope::Site(paris)).await;
        let accept = format!("/api/servers/{server}/recommendations/accept");
        let nginx = json!({ "accept": [{ "key": "nginx" }] });
        let (status, body) = send(&pool, "POST", &accept, &operator, Some(nginx)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(set(&pool, server).await, CHAIN);
        let audited: Vec<(String, String, Value)> = sqlx::query_as(
            "SELECT actor_kind, actor_id, details FROM audit_log
             WHERE action = 'dependency.create' ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(audited.len(), 2);
        assert_eq!((audited[0].0.as_str(), audited[0].1.as_str()), ("system", "discovery"));
        assert_eq!(audited[0].2["child"]["check"]["name"], "http");
        assert_eq!(audited[0].2["reason"], "same_address");
    }

    #[sqlx::test]
    async fn checks_in_place_are_linked_and_a_contradicted_link_goes(pool: PgPool) {
        let (_, server) = web(&pool).await;
        nginx_checks(&pool, server).await;
        report(&pool, server, &["nginx.service"], &[80]).await;
        assert_eq!(set(&pool, server).await, CHAIN);
        // nginx is stopped and its port closed: that is what links are for.
        report(&pool, server, &["ssh.service"], &[22]).await;
        assert_eq!(set(&pool, server).await, CHAIN);
        // Something else listens on the port: not nginx's any more.
        report(&pool, server, &["apache2.service"], &[80]).await;
        assert_eq!(set(&pool, server).await, CHAIN[..1]);
        // nginx again, then its port check is turned off.
        report(&pool, server, &["nginx.service"], &[80]).await;
        assert_eq!(set(&pool, server).await, CHAIN);
        sqlx::query("UPDATE sensor_configs SET enabled = false WHERE name = 'port_80'")
            .execute(&pool)
            .await
            .unwrap();
        report(&pool, server, &["nginx.service"], &[80]).await;
        assert_eq!(set(&pool, server).await, ["http < service_nginx (same_service)"]);
    }

    #[sqlx::test]
    async fn what_someone_decided_stays(pool: PgPool) {
        let (paris, server) = web(&pool).await;
        nginx_checks(&pool, server).await;
        report(&pool, server, &["nginx.service"], &[80]).await;
        let operator = login(&pool, "alice", Role::Operator, GrantScope::Site(paris)).await;
        let id: Uuid = sqlx::query_scalar("SELECT id FROM dependencies WHERE check_name = 'http'")
            .fetch_one(&pool)
            .await
            .unwrap();
        let uri = format!("/api/dependencies/{id}");
        let (status, _) = send(&pool, "DELETE", &uri, &operator, None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        report(&pool, server, &["nginx.service"], &[80]).await;
        assert_eq!(set(&pool, server).await, CHAIN[1..]);
        // Set by hand the other way round: a link would close a loop.
        sqlx::query("DELETE FROM dependencies").execute(&pool).await.unwrap();
        let body = json!({"parent": {"server_id": server, "check": {"name": "port_80"}},
                          "children": [{"server_id": server, "check": {"name": "service_nginx"}}]});
        let (status, body) = send(&pool, "POST", "/api/dependencies", &operator, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        report(&pool, server, &["nginx.service"], &[80]).await;
        assert_eq!(set(&pool, server).await, ["service_nginx < port_80 (by hand)"]);
        // Set by hand, it is no longer refused, and stays when contradicted.
        sqlx::query("DELETE FROM dependencies").execute(&pool).await.unwrap();
        let body = json!({"parent": {"server_id": server, "check": {"name": "port_80"}},
                          "children": [{"server_id": server, "check": {"name": "http"}}]});
        let (status, body) = send(&pool, "POST", "/api/dependencies", &operator, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        report(&pool, server, &["apache2.service"], &[80]).await;
        assert_eq!(set(&pool, server).await, ["http < port_80 (by hand)"]);
    }

    #[sqlx::test]
    async fn a_check_with_its_own_automation_keeps_its_incident(pool: PgPool) {
        let (_, server) = web(&pool).await;
        nginx_checks(&pool, server).await;
        report(&pool, server, &["nginx.service"], &[80]).await;
        let script: Uuid = sqlx::query_scalar(
            "INSERT INTO scripts (name, interpreter, run_role) VALUES ('restart', 'sh', 'operator')
             RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO automation_rules (name, event, metric, script_id, cooldown_minutes)
             VALUES ('port', 'check_failed', 'monitorflow_port_80_up', $1, 60)",
        )
        .bind(script)
        .execute(&pool)
        .await
        .unwrap();
        report(&pool, server, &["nginx.service"], &[80]).await;
        assert_eq!(set(&pool, server).await, CHAIN[..1]);
    }
}
