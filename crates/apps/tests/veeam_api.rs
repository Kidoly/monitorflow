//! The Veeam Backup & Replication check against a stand-in of its REST
//! API over HTTPS with a self-signed certificate (ADR-0242), answering as
//! Veeam's REST reference shows: signed in with the account, trusted by
//! its pinned fingerprint only, and signed out at the end.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use monitorflow_apps::{build, Place, VEEAM};
use monitorflow_common::tls::trust::{fingerprint, show_fingerprint};
use monitorflow_sensors::Sample;
use rcgen::KeyPair;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::net::TcpListener;

const PASSWORD: &str = "v33am-View3r";
const TOKEN: &str = "eyJhbGciOiJSUzI1NiJ9.stand-in";
const NIGHTLY_SESSION: &str = "b1c2d3e4-0000-4000-8000-000000000101";

/// What reached the stand-in: each request's method, path and query.
type Seen = Arc<Mutex<Vec<String>>>;

async fn answer(
    request: Request<Incoming>,
    seen: Seen,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let query = request.uri().query().unwrap_or_default().to_owned();
    seen.lock()
        .unwrap()
        .push(format!("{method} {path}?{query}"));
    let header = |name: &str| {
        request
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let (version, auth) = (header("x-api-version"), header("authorization"));
    let body = request.into_body().collect().await.unwrap().to_bytes();
    let reply = |status: StatusCode, body: &str| {
        let mut response = Response::new(Full::new(Bytes::from(body.to_owned())));
        *response.status_mut() = status;
        Ok(response)
    };
    if version.as_deref() != Some("1.1-rev0") {
        return reply(
            StatusCode::BAD_REQUEST,
            r#"{"errorCode":"BadRequest","message":"Unsupported API version."}"#,
        );
    }
    if (method.clone(), path.as_str()) == (Method::POST, "/api/oauth2/token") {
        let form: BTreeMap<String, String> = url_form(&body);
        let good = form.get("grant_type").map(String::as_str) == Some("password")
            && form.get("username").map(String::as_str) == Some(r"VBR01\monitor")
            && form.get("password").map(String::as_str) == Some(PASSWORD);
        return if good {
            reply(
                StatusCode::OK,
                &format!(
                    r#"{{"access_token":"{TOKEN}","token_type":"bearer","refresh_token":"r","expires_in":900}}"#
                ),
            )
        } else {
            reply(
                StatusCode::UNAUTHORIZED,
                r#"{"errorCode":"Unauthorized","message":"Access denied."}"#,
            )
        };
    }
    if auth != Some(format!("Bearer {TOKEN}")) {
        return reply(
            StatusCode::UNAUTHORIZED,
            r#"{"errorCode":"Unauthorized","message":"Invalid token."}"#,
        );
    }
    match (method, path.as_str()) {
        (Method::POST, "/api/oauth2/logout") => reply(StatusCode::OK, ""),
        (Method::GET, "/api/v1/jobs/states") => {
            reply(StatusCode::OK, include_str!("../src/veeam/states.json"))
        }
        (Method::GET, "/api/v1/sessions") if query.contains("createdAfterFilter=") => {
            reply(StatusCode::OK, include_str!("../src/veeam/sessions.json"))
        }
        (Method::GET, p) if p == format!("/api/v1/sessions/{NIGHTLY_SESSION}") => {
            reply(StatusCode::OK, include_str!("../src/veeam/session.json"))
        }
        _ => reply(
            StatusCode::NOT_FOUND,
            r#"{"errorCode":"NotFound","message":"Not found."}"#,
        ),
    }
}

/// `a=1&b=2`, decoded.
fn url_form(body: &[u8]) -> BTreeMap<String, String> {
    let decode = |text: &str| {
        let text = text.replace('+', " ");
        let mut out = Vec::new();
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
                out.push(u8::from_str_radix(hex, 16).unwrap());
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).unwrap()
    };
    String::from_utf8_lossy(body)
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (decode(k), decode(v)))
        .collect()
}

/// The stand-in: its port, its certificate's fingerprint, and what
/// reached it.
async fn serve() -> (u16, String, Seen) {
    let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let cert = rcgen::CertificateParams::new(vec!["vbr01.example.test".to_owned()])
        .unwrap()
        .self_signed(&key)
        .unwrap();
    let print = show_fingerprint(&fingerprint(cert.der()));
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
    let config = rustls::ServerConfig::builder_with_provider(monitorflow_common::tls::provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], key)
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Seen::default();
    let requests = seen.clone();
    tokio::spawn(async move {
        loop {
            let (tcp, _) = listener.accept().await.unwrap();
            let acceptor = acceptor.clone();
            let seen = requests.clone();
            tokio::spawn(async move {
                if let Ok(stream) = acceptor.accept(tcp).await {
                    let service = hyper::service::service_fn(move |r| answer(r, seen.clone()));
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                }
            });
        }
    });
    (port, print, seen)
}

async fn collect(port: u16, extra: &[(&str, &str)]) -> Vec<Sample> {
    let mut params = BTreeMap::from([
        ("host".to_owned(), "127.0.0.1".to_owned()),
        ("port".to_owned(), port.to_string()),
        ("user".to_owned(), r"VBR01\monitor".to_owned()),
        ("password".to_owned(), PASSWORD.to_owned()),
    ]);
    params.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let sensor = build(VEEAM, &params, Place::Relay).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    sensor.collect(deadline).await.unwrap()
}

fn find<'a>(samples: &'a [Sample], name: &str, instance: &str) -> &'a Sample {
    samples
        .iter()
        .find(|s| s.sensor == name && s.instance == instance)
        .unwrap_or_else(|| panic!("no `{name}` `{instance}` in {samples:?}"))
}

#[tokio::test]
async fn every_job_is_read_through_the_pinned_certificate() {
    let (port, print, seen) = serve().await;
    let samples = collect(port, &[("fingerprint", &print)]).await;
    assert_eq!(find(&samples, "up", "").value, 1.0, "{samples:?}");
    assert_eq!(find(&samples, "jobs", "").value, 4.0);
    let sql = find(&samples, "job_status", "SQL servers");
    assert_eq!(sql.value, 2.0);
    assert!(sql.labels["error"].starts_with("Processing SQL01 Error"));
    assert_eq!(sql.labels["repository"], "NAS Repository");
    assert_eq!(find(&samples, "job_status", "Nightly VMs").value, 0.0);
    assert_eq!(
        find(&samples, "job_written_bytes", "Nightly VMs").value,
        21_474_836_480.0
    );
    assert_eq!(
        find(&samples, "job_duration_seconds", "Nightly VMs").value,
        2500.0
    );
    assert_eq!(find(&samples, "job_status", "Offsite copy").value, 1.0);
    assert!(!format!("{samples:?}").contains(PASSWORD));

    // Signed in, the states, a week of sessions, each job's last success
    // alone (the older one is gone: its size is left out), signed out.
    let seen = seen.lock().unwrap();
    let paths: Vec<_> = seen.iter().map(|s| s.split('?').next().unwrap()).collect();
    assert_eq!(
        paths,
        [
            "POST /api/oauth2/token",
            "GET /api/v1/jobs/states",
            "GET /api/v1/sessions",
            "GET /api/v1/sessions/b1c2d3e4-0000-4000-8000-000000000101",
            "GET /api/v1/sessions/b1c2d3e4-0000-4000-8000-000000000201",
            "POST /api/oauth2/logout",
        ]
    );
    assert!(seen[1].ends_with("skip=0&limit=500"), "{seen:?}");
}

#[tokio::test]
async fn a_certificate_nobody_trusts_never_gets_the_password() {
    let (port, print, seen) = serve().await;
    let samples = collect(port, &[]).await;
    assert_eq!(samples.len(), 1);
    let up = &samples[0];
    assert_eq!((up.value, up.labels["reason"].as_str()), (0.0, "tls"));
    assert!(up.labels["error"].contains(&print), "{:?}", up.labels);
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_wrong_password_is_a_login_failure() {
    let (port, print, seen) = serve().await;
    let samples = collect(port, &[("fingerprint", &print), ("password", "wrong-one")]).await;
    let up = &samples[0];
    assert_eq!((up.value, up.labels["reason"].as_str()), (0.0, "login"));
    assert!(
        up.labels["error"].contains("Access denied."),
        "{:?}",
        up.labels
    );
    assert!(!up.labels["error"].contains("wrong-one"));
    // Nothing to sign out of.
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_closed_port_is_a_connection_failure() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let samples = collect(port, &[]).await;
    assert_eq!(samples[0].labels["reason"], "connect");
}
