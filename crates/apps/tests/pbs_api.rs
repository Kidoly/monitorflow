//! The Proxmox Backup Server check against a stand-in of its API over
//! HTTPS with a self-signed certificate (ADR-0242), answering what
//! Proxmox Backup Server 3.4.9 answered: trusted by its pinned
//! fingerprint only, and the token never sent to a certificate that is
//! not.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use monitorflow_apps::{build, Place, PBS};
use monitorflow_common::tls::trust::{fingerprint, show_fingerprint};
use monitorflow_sensors::Sample;
use rcgen::KeyPair;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::net::TcpListener;

const TOKEN: &str = "0f4e2a7c-5b8d-4c1e-9a36-pbs-token";

/// What reached the stand-in: each request's path and query.
type Seen = Arc<Mutex<Vec<String>>>;

fn answer_for(path: &str, query: &str) -> Option<&'static str> {
    Some(match (path, query) {
        ("/api2/json/version", _) => {
            r#"{"data":{"release":"9","repoid":"284f4aec","version":"3.4"}}"#
        }
        ("/api2/json/admin/datastore", _) => include_str!("../src/pbs/datastores.json"),
        ("/api2/json/admin/datastore/store1/namespace", _) => r#"{"data":[{"ns":""}]}"#,
        ("/api2/json/admin/datastore/store2/namespace", _) => {
            include_str!("../src/pbs/namespaces2.json")
        }
        ("/api2/json/admin/datastore/store1/snapshots", "ns=") => {
            include_str!("../src/pbs/snapshots1.json")
        }
        ("/api2/json/admin/datastore/store2/snapshots", "ns=") => {
            include_str!("../src/pbs/snapshots2.json")
        }
        ("/api2/json/admin/datastore/store2/snapshots", "ns=clients") => {
            include_str!("../src/pbs/snapshots2-clients.json")
        }
        ("/api2/json/nodes/localhost/tasks", q) if q.starts_with("typefilter=backup&since=") => {
            include_str!("../src/pbs/tasks.json")
        }
        ("/api2/json/admin/sync", _) => include_str!("../src/pbs/sync.json"),
        ("/api2/json/admin/verify", _) => include_str!("../src/pbs/verify.json"),
        _ => return None,
    })
}

async fn answer(
    request: Request<Incoming>,
    seen: Seen,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let path = request.uri().path().to_owned();
    let query = request.uri().query().unwrap_or_default().to_owned();
    seen.lock().unwrap().push(format!("{path}?{query}"));
    let auth = request
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok());
    let reply = |status: StatusCode, body: &str| {
        let mut response = Response::new(Full::new(Bytes::from(body.to_owned())));
        *response.status_mut() = status;
        Ok(response)
    };
    if auth != Some(&format!("PBSAPIToken=monitorflow@pbs!monitorflow:{TOKEN}")) {
        return reply(StatusCode::UNAUTHORIZED, "authentication failed");
    }
    match answer_for(&path, &query) {
        Some(body) => reply(StatusCode::OK, body),
        None => reply(StatusCode::BAD_REQUEST, "no such datastore 'x'"),
    }
}

/// The stand-in: its port, its certificate's fingerprint, and what
/// reached it.
async fn serve() -> (u16, String, Seen) {
    let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let cert = rcgen::CertificateParams::new(vec!["pbs.example.test".to_owned()])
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
        ("token".to_owned(), TOKEN.to_owned()),
    ]);
    params.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let sensor = build(PBS, &params, Place::Relay).unwrap();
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
async fn every_backup_group_and_job_is_read_through_the_pinned_certificate() {
    let (port, print, seen) = serve().await;
    let samples = collect(port, &[("fingerprint", &print)]).await;
    let up = find(&samples, "up", "");
    assert_eq!(up.value, 1.0, "{samples:?}");
    assert_eq!(up.labels["version"], "3.4.9");
    // Five backup groups, a sync job that works and one that fails, and
    // two verify jobs.
    assert_eq!(find(&samples, "jobs", "").value, 9.0);
    let killed = find(&samples, "job_status", "store1/host/db-2");
    assert_eq!(killed.value, 2.0);
    assert_eq!(
        killed.labels["error"],
        "backup ended but finished flag is not set."
    );
    assert_eq!(find(&samples, "job_status", "store1/host/web-1").value, 0.0);
    assert_eq!(
        find(&samples, "job_written_bytes", "store1/host/web-1").value,
        1_409_571.0
    );
    assert_eq!(find(&samples, "job_status", "sync/s-broken").value, 2.0);
    assert_eq!(find(&samples, "job_status", "verify/v-store1").value, 0.0);
    let mail = find(&samples, "job_status", "store2/clients/host/mail-1");
    assert_eq!(mail.labels["namespace"], "clients");
    // Every datastore and namespace, then the week's backup tasks.
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 10, "{seen:?}");
    assert!(seen.iter().any(|s| s.contains("typefilter=backup&since=")));
}

#[tokio::test]
async fn a_certificate_nobody_trusts_never_gets_the_token() {
    let (port, print, seen) = serve().await;
    let samples = collect(port, &[]).await;
    assert_eq!(samples.len(), 1);
    let up = &samples[0];
    assert_eq!((up.value, up.labels["reason"].as_str()), (0.0, "tls"));
    // The error shows the fingerprint to confirm.
    assert!(up.labels["error"].contains(&print), "{:?}", up.labels);
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_wrong_token_is_a_login_failure() {
    let (port, print, _) = serve().await;
    let mut params = vec![("fingerprint", print.as_str())];
    params.push(("token_id", "monitorflow@pbs!other"));
    let samples = collect(port, &params).await;
    let up = &samples[0];
    assert_eq!((up.value, up.labels["reason"].as_str()), (0.0, "login"));
    assert!(up.labels["error"].contains("authentication failed"));
    assert!(!up.labels["error"].contains(TOKEN));
}

#[tokio::test]
async fn a_closed_port_is_a_connection_failure() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let samples = collect(port, &[]).await;
    assert_eq!(samples[0].labels["reason"], "connect");
}
