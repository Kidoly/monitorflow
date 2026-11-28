//! Router tests that need no database: the pool points at a closed port.

use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

use super::*;

/// A router whose database is unreachable.
pub(super) fn router_without_db() -> Router {
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_millis(200))
        .connect_lazy("postgres://mf:mf@127.0.0.1:1/mf")
        .unwrap();
    router(ApiState::new(
        pool,
        Registry::default(),
        ApiSettings::default(),
    ))
}

pub(super) async fn call(app: Router, request: Request<Body>) -> (StatusCode, serde_json::Value) {
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, body)
}

fn get(uri: &str) -> Request<Body> {
    Request::get(uri).body(Body::empty()).unwrap()
}

#[tokio::test]
async fn health_is_ok_without_database() {
    let (status, body) = call(router_without_db(), get("/api/health")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, serde_json::json!({ "status": "ok" }));
}

#[tokio::test]
async fn readiness_reports_unreachable_database() {
    let (status, body) = call(router_without_db(), get("/api/health/ready")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body, serde_json::json!({ "status": "unavailable" }));
}

#[tokio::test]
async fn unknown_route_is_json_404() {
    let (status, body) = call(router_without_db(), get("/api/nope")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        serde_json::json!({ "error": "not found", "code": "not_found" })
    );
}

#[test]
fn settings_follow_config() {
    let settings = ApiSettings::default();
    assert!(settings.cookie_secure);
    assert_eq!(
        settings.live.session_lifetime(),
        Duration::from_secs(12 * 60 * 60)
    );
    assert_eq!(
        settings.live.session_idle_timeout(),
        Duration::from_secs(30 * 60)
    );
}

fn post(uri: &str) -> axum::http::request::Builder {
    Request::post(uri).header("content-type", "application/json")
}

const LOGIN: &str = r#"{"username":"admin","password":"correct horse battery"}"#;

#[tokio::test]
async fn me_without_session_is_unauthorized() {
    let (status, body) = call(router_without_db(), get("/api/auth/me")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body,
        serde_json::json!({ "error": "authentication required", "code": "unauthenticated" })
    );

    // A malformed cookie is rejected before any database lookup.
    let request = Request::get("/api/auth/me")
        .header("cookie", "__Host-mf_session=not-a-token")
        .body(Body::empty())
        .unwrap();
    let (status, _) = call(router_without_db(), request).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn state_changing_requests_need_the_csrf_header() {
    for uri in ["/api/auth/login", "/api/auth/logout"] {
        let request = post(uri).body(Body::from(LOGIN)).unwrap();
        let (status, body) = call(router_without_db(), request).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
        assert_eq!(
            body,
            serde_json::json!({ "error": "cross-site request rejected", "code": "cross_site" })
        );
    }
    let request = post("/api/auth/login")
        .header(auth::CSRF_HEADER, "1")
        .header("sec-fetch-site", "cross-site")
        .body(Body::from(LOGIN))
        .unwrap();
    let (status, _) = call(router_without_db(), request).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn login_rejects_malformed_bodies() {
    let request = post("/api/auth/login")
        .header(auth::CSRF_HEADER, "1")
        .body(Body::from(r#"{"username":"admin"}"#))
        .unwrap();
    let (status, body) = call(router_without_db(), request).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        serde_json::json!({ "error": "invalid request body", "code": "invalid_request" })
    );
}

/// Routes that answer without a session or an API key, each with why.
/// Every other route must take [`CurrentUser`], which answers 401 first.
const PUBLIC: [(&str, &str, &str); 18] = [
    ("GET", "/api/health", "liveness for the reverse proxy"),
    ("GET", "/api/health/ready", "readiness, without details"),
    (
        "GET",
        "/agent/{version}/{file}",
        "signed agent releases for installs (ADR-0054)",
    ),
    ("POST", "/api/auth/login", "signing in"),
    ("GET", "/api/auth/providers", "the login page's buttons"),
    (
        "GET",
        "/api/auth/oidc/{id}/start",
        "signing in through a provider",
    ),
    (
        "GET",
        "/api/auth/oidc/callback",
        "the provider's answer, checked against its state",
    ),
    ("GET", "/api/setup", "whether first-run setup is pending"),
    (
        "POST",
        "/api/setup",
        "first-run setup, with the installer's one-time link",
    ),
    ("POST", "/api/password-link", "a password link's own secret"),
    (
        "POST",
        "/api/password-link/use",
        "a password link's own secret",
    ),
    (
        "POST",
        "/api/acknowledge-link",
        "an acknowledge link's own secret",
    ),
    (
        "POST",
        "/api/acknowledge-link/use",
        "an acknowledge link's own secret",
    ),
    ("POST", "/api/display/start", "a display link's own secret"),
    ("GET", "/api/display", "a screen session"),
    ("POST", "/api/display/data", "a screen session"),
    ("POST", "/api/display/map-background", "a screen session"),
    (
        "GET",
        "/api/remote-sessions/{id}/socket",
        "the session's one-time token, in the first message",
    ),
];

/// A route registered without the [`CurrentUser`] extractor would serve
/// anyone: every route but [`PUBLIC`] answers 401 without a session.
#[tokio::test]
async fn every_route_but_the_public_ones_needs_a_session() {
    let routes = super::openapi::tests::routes();
    for (method, path, why) in PUBLIC {
        assert!(!why.is_empty());
        assert!(
            routes.contains(&(method.to_owned(), path.to_owned())),
            "{method} {path} is listed as public but not routed"
        );
    }
    for (method, path) in routes {
        if PUBLIC.iter().any(|(m, p, _)| *m == method && *p == path) {
            continue;
        }
        let uri: String = path
            .split('/')
            .map(|segment| {
                if segment.starts_with('{') {
                    "00000000-0000-0000-0000-000000000001"
                } else {
                    segment
                }
            })
            .collect::<Vec<_>>()
            .join("/");
        let request = Request::builder()
            .method(method.as_str())
            .uri(&uri)
            .header(auth::CSRF_HEADER, "1")
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let response = router_without_db().oneshot(request).await.unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {path} answers without a session"
        );
    }
}
