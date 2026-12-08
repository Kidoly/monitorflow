//! What the alerting tests share: `db_tests!`, which ignores PostgreSQL
//! tests without `DATABASE_URL`, the password people sign in with, a call
//! through the API's router, signed in or not, and the fixtures two or
//! more of them build alike (sites, servers, incidents, the alert store).

#![allow(dead_code)]

use std::sync::Mutex;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use monitorflow_common::redact::Secret;
use monitorflow_common::time::Timestamp;
use monitorflow_server::api::auth::CSRF_HEADER;
use monitorflow_server::api::users::{self, GrantScope};
use monitorflow_server::api::{self, ApiSettings, ApiState, Role};
use monitorflow_server::grpc::Registry;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

/// Marks each test as needing PostgreSQL: ignored, with how to run it,
/// when `DATABASE_URL` was not set at build time.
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

pub const PASSWORD: &str = "correct horse battery";

/// `method` on `uri` with `body` as JSON, signed in with `cookie` when
/// given: the status, the answer as JSON (`null` when it is none), and the
/// session cookie the answer sets, if any.
pub async fn call(
    pool: &PgPool,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Option<String>) {
    let state = ApiState::new(pool.clone(), Registry::default(), ApiSettings::default());
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header(CSRF_HEADER, "1")
        .header("content-type", "application/json");
    if let Some(cookie) = cookie {
        request = request.header("cookie", cookie);
    }
    let request = request
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    let response = api::router(state).oneshot(request).await.unwrap();
    let status = response.status();
    let cookie = response
        .headers()
        .get("set-cookie")
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_owned());
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body, cookie)
}

/// Creates `name` with `role` over `scope` and signs in: the session
/// cookie.
pub async fn login(pool: &PgPool, name: &str, role: Role, scope: GrantScope) -> String {
    users::create_user_with(pool, name, &Secret::new(PASSWORD), role, scope, "test")
        .await
        .unwrap();
    sign_in(pool, name).await
}

/// Signs `name` in with [`PASSWORD`]: the session cookie.
pub async fn sign_in(pool: &PgPool, name: &str) -> String {
    let body = json!({ "username": name, "password": PASSWORD });
    let (status, _, cookie) = call(pool, "POST", "/api/auth/login", None, Some(body)).await;
    assert_eq!(status, StatusCode::OK);
    cookie.unwrap()
}

// Incidents and thresholds through the router, signed in as a person of one site or all.

pub fn app(pool: &PgPool) -> Router {
    api::router(ApiState::new(
        pool.clone(),
        Registry::default(),
        ApiSettings::default(),
    ))
}

pub async fn send(pool: &PgPool, request: Request<Body>) -> (StatusCode, Value, Option<String>) {
    let response = app(pool).oneshot(request).await.unwrap();
    let status = response.status();
    let cookie = response
        .headers()
        .get("set-cookie")
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_owned());
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, body, cookie)
}

/// A user with one role, on `site` or globally, logged in.
pub async fn session(pool: &PgPool, username: &str, role: Role, site: Option<Uuid>) -> String {
    let id = users::create_user(pool, username, &Secret::new(PASSWORD), role, "test")
        .await
        .unwrap();
    sqlx::query("UPDATE user_roles SET site_id = $2 WHERE user_id = $1")
        .bind(id)
        .bind(site)
        .execute(pool)
        .await
        .unwrap();
    let body = json!({ "username": username, "password": PASSWORD }).to_string();
    let request = Request::post("/api/auth/login")
        .header("content-type", "application/json")
        .header(CSRF_HEADER, "1")
        .body(Body::from(body))
        .unwrap();
    let (status, _, cookie) = send(pool, request).await;
    assert_eq!(status, StatusCode::OK);
    cookie.unwrap()
}

pub async fn call_as(
    pool: &PgPool,
    cookie: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("cookie", cookie)
        .header(CSRF_HEADER, "1")
        .header("content-type", "application/json");
    let request = request
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    let (status, body, _) = send(pool, request).await;
    (status, body)
}

pub struct Fleet {
    pub paris: Uuid,
    pub lyon: Uuid,
    pub paris_server: Uuid,
    pub lyon_server: Uuid,
}

pub async fn fleet(pool: &PgPool) -> Fleet {
    let mut ids = Vec::new();
    for name in ["paris", "lyon"] {
        let site: Uuid = sqlx::query_scalar("INSERT INTO sites (name) VALUES ($1) RETURNING id")
            .bind(name)
            .fetch_one(pool)
            .await
            .unwrap();
        let server: Uuid = sqlx::query_scalar(
            "INSERT INTO servers (peer_id, site_id, hostname, os_family)
             VALUES ($1, $2, $1, 'debian') RETURNING id",
        )
        .bind(format!("agent-{name}"))
        .bind(site)
        .fetch_one(pool)
        .await
        .unwrap();
        ids.push((site, server));
    }
    Fleet {
        paris: ids[0].0,
        paris_server: ids[0].1,
        lyon: ids[1].0,
        lyon_server: ids[1].1,
    }
}

// Incidents and endpoints for integration events.

pub const SECRET: &str = "mfwh_test";

/// Opens an incident of `metric` on `server` with `kinds` as its events,
/// each `(kind, severity, reason)`.
pub async fn incident(
    pool: &PgPool,
    server: Uuid,
    metric: &str,
    kinds: &[(&str, Option<&str>, Option<&str>)],
) -> Uuid {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO incidents (server_id, metric, instance, severity, opened_at, last_value,
                                last_value_at, peak_value, threshold)
         VALUES ($1, $2, '', 'warning', now(), 91, now(), 91, '{}')
         RETURNING id",
    )
    .bind(server)
    .bind(metric)
    .fetch_one(pool)
    .await
    .unwrap();
    for (kind, severity, reason) in kinds {
        let details = match reason {
            Some(reason) => serde_json::json!({ "reason": reason }),
            None if *kind == "acknowledged" => {
                serde_json::json!({ "user_id": Uuid::nil(), "username": "alice" })
            }
            None => serde_json::json!({}),
        };
        sqlx::query(
            "INSERT INTO incident_events (incident_id, occurred_at, kind, severity, value, details)
             VALUES ($1, now(), $2, $3, 91, $4)",
        )
        .bind(id)
        .bind(kind)
        .bind(severity)
        .bind(details)
        .execute(pool)
        .await
        .unwrap();
    }
    id
}

// The alert store, written as the engine does.

pub const S: i64 = 1000;

pub const DISK: &str = "monitorflow_disk_used_ratio";

pub async fn site(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO sites (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

pub async fn server(pool: &PgPool, peer_id: &str, site_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO servers (peer_id, site_id, hostname, os_family)
         VALUES ($1, $2, $1, 'debian') RETURNING id",
    )
    .bind(peer_id)
    .bind(site_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// A `>` threshold on the disk metric for a site or a server.
pub async fn threshold(
    pool: &PgPool,
    owner: (Option<Uuid>, Option<Uuid>),
    instance: Option<&str>,
    warning: Option<f64>,
    duration_s: i32,
    enabled: bool,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO thresholds (site_id, server_id, metric, instance, comparison, warning,
                                 critical, duration_s, enabled)
         VALUES ($1, $2, $3, $4, '>', $5, 0.95, $6, $7) RETURNING id",
    )
    .bind(owner.0)
    .bind(owner.1)
    .bind(DISK)
    .bind(instance)
    .bind(warning)
    .bind(duration_s)
    .bind(enabled)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// A recent base time, so samples pass ingest validation.
pub fn base() -> i64 {
    Timestamp::now().as_millisecond() - 3_600 * S
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
pub struct Incident {
    pub id: Uuid,
    pub instance: String,
    pub severity: String,
    pub state: String,
    pub last_value: f64,
    pub peak_value: f64,
}

pub async fn incidents(pool: &PgPool) -> Vec<Incident> {
    sqlx::query_as(
        "SELECT id, instance, severity, state, last_value, peak_value FROM incidents
         ORDER BY opened_at, instance",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

pub async fn events(pool: &PgPool, incident: Uuid) -> Vec<(String, Option<String>)> {
    sqlx::query_as("SELECT kind, severity FROM incident_events WHERE incident_id = $1 ORDER BY id")
        .bind(incident)
        .fetch_all(pool)
        .await
        .unwrap()
}

pub fn event(kind: &str, severity: Option<&str>) -> (String, Option<String>) {
    (kind.into(), severity.map(Into::into))
}

// Devices for dependency tests.

pub async fn device(pool: &PgPool, site: Uuid, name: &str) -> Uuid {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO servers (peer_id, site_id, hostname, os_family, kind, address, package_updates)
         VALUES ($1, $2, $1, 'device', 'device', '192.0.2.1', false) RETURNING id",
    )
    .bind(name)
    .bind(site)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO sensor_configs (server_id, kind, name, interval_ms, probe)
         VALUES ($1, 'ping', 'ping', 60000, 'central')",
    )
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    id
}

// Waits for what the dispatcher does in the background.

/// Moves the outbox's clock back by `seconds`, as if they had passed.
pub async fn wait(pool: &PgPool, seconds: i64) {
    sqlx::query(
        "UPDATE notification_outbox
         SET created_at = created_at - make_interval(secs => $1),
             sent_at = sent_at - make_interval(secs => $1)",
    )
    .bind(seconds as f64)
    .execute(pool)
    .await
    .unwrap();
}

// Silences.

pub fn taken(seen: &Mutex<Vec<String>>) -> Vec<String> {
    std::mem::take(&mut seen.lock().unwrap())
}

// Audit rows.

pub async fn audited(pool: &PgPool, action: &str) -> Vec<Value> {
    sqlx::query_scalar("SELECT details FROM audit_log WHERE action = $1 ORDER BY id")
        .bind(action)
        .fetch_all(pool)
        .await
        .unwrap()
}

// People.

pub async fn user(pool: &PgPool, name: &str, role: Role, scope: GrantScope) -> Uuid {
    users::create_user_with(pool, name, &Secret::new(PASSWORD), role, scope, "test")
        .await
        .unwrap()
}
