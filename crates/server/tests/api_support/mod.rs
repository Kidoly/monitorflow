//! What API tests share: a person signed in, and one request through the
//! router with its JSON answer. Each test binary uses part of it.
#![allow(dead_code)]

use axum::body::Body;
use axum::http::{Request, StatusCode};
use monitorflow_common::redact::Secret;
use monitorflow_server::api::auth::CSRF_HEADER;
use monitorflow_server::api::users::{self, GrantScope};
use monitorflow_server::api::{self, ApiSettings, ApiState, Role};
use monitorflow_server::grpc::Registry;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;

/// The password of every user these helpers make.
pub const PASSWORD: &str = "correct horse battery";

/// Makes the user `name` with `role` on `scope` and signs them in; the
/// session cookie, as `name=value`.
pub async fn login(pool: &PgPool, name: &str, role: Role, scope: GrantScope) -> String {
    users::create_user_with(pool, name, &Secret::new(PASSWORD), role, scope, "test")
        .await
        .unwrap();
    sign_in(pool, name).await
}

/// Signs in the user `name`, made with [`PASSWORD`]; the session cookie.
pub async fn sign_in(pool: &PgPool, name: &str) -> String {
    let state = ApiState::new(pool.clone(), Registry::default(), ApiSettings::default());
    let body = json!({ "username": name, "password": PASSWORD }).to_string();
    let request = Request::post("/api/auth/login")
        .header(CSRF_HEADER, "1")
        .header("content-type", "application/json")
        .body(Body::from(body))
        .unwrap();
    let response = api::router(state).oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

/// Sends `method uri` with `cookie` and the JSON `body`, if any, to the
/// router of `state`: the status and the answer as JSON (`null` when it
/// is none).
pub async fn send_to(
    state: ApiState,
    method: &str,
    uri: &str,
    cookie: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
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
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 22)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// [`send_to`] a router with `settings` and no agent connected.
pub async fn send_with(
    pool: &PgPool,
    settings: ApiSettings,
    method: &str,
    uri: &str,
    cookie: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let state = ApiState::new(pool.clone(), Registry::default(), settings);
    send_to(state, method, uri, cookie, body).await
}

/// [`send_with`] the default settings.
pub async fn send(
    pool: &PgPool,
    method: &str,
    uri: &str,
    cookie: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    send_with(pool, ApiSettings::default(), method, uri, cookie, body).await
}
