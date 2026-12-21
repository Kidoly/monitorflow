//! The Proxmox check against a fake API over HTTPS with a self-signed
//! certificate, as a node has out of the box (ADR-0233): trusted by its
//! pinned fingerprint only, and the token never sent to a certificate
//! that is not.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use monitorflow_apps::{build, Place, PROXMOX};
use monitorflow_common::tls::trust::{fingerprint, show_fingerprint};
use monitorflow_sensors::Sample;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::{json, Value};
use tokio::net::TcpListener;

const SECRET: &str = "3f2a7c1e-5b4d-4e8a-9c6f-0123456789ab";
const AUTH: &str = "PVEAPIToken=monitorflow@pve!monitorflow=3f2a7c1e-5b4d-4e8a-9c6f-0123456789ab";

/// What the fake API answers; tests change it between collections.
#[derive(Default)]
struct Api {
    /// Paths answered 403.
    forbidden: Vec<&'static str>,
    /// Requests seen, with whether they carried the token.
    seen: Vec<(String, bool)>,
}

fn answer(api: &mut Api, path: &str, authorized: bool) -> (u16, Value) {
    api.seen.push((path.to_owned(), authorized));
    if !authorized {
        return (401, Value::Null);
    }
    let path = path.strip_prefix("/api2/json").unwrap_or(path);
    if api.forbidden.contains(&path) {
        return (403, Value::Null);
    }
    let guest = |kind: &str, vmid: u32, name: &str, node: &str, status: &str| json!({"type": kind, "vmid": vmid, "name": name, "node": node, "status": status, "template": 0});
    let data = match path {
        "/version" => json!({"version": "8.3.2", "release": "8.3", "repoid": "3e76eec2"}),
        "/cluster/status" => json!([
            {"type": "cluster", "name": "prod", "nodes": 2, "quorate": 1},
            {"type": "node", "name": "pve-01", "online": 1, "local": 1},
            {"type": "node", "name": "pve-02", "online": 0, "local": 0}
        ]),
        "/cluster/resources" => json!([
            {"type": "node", "node": "pve-01", "status": "online", "cpu": 0.25, "mem": 8.0e9, "maxmem": 32.0e9},
            {"type": "node", "node": "pve-02", "status": "offline"},
            {"type": "storage", "node": "pve-01", "storage": "local-zfs", "plugintype": "zfspool",
             "shared": 0, "status": "available", "disk": 900.0e9, "maxdisk": 1.0e12},
            guest("qemu", 100, "web-01", "pve-01", "running"),
            guest("qemu", 101, "db-01", "pve-01", "stopped"),
            guest("lxc", 105, "dns-01", "pve-01", "stopped"),
            guest("qemu", 110, "app-03", "pve-02", "unknown")
        ]),
        "/cluster/ha/status/current" => json!([
            {"type": "quorum", "node": "pve-01", "status": "OK"},
            {"type": "service", "sid": "ct:105", "state": "error", "node": "pve-01"}
        ]),
        "/nodes/pve-01/qemu/101/config" => json!({"name": "db-01", "onboot": 1}),
        "/nodes/pve-01/lxc/105/config" => json!({"hostname": "dns-01"}),
        _ => return (404, Value::Null),
    };
    (200, json!({ "data": data }))
}

struct Fake {
    port: u16,
    print: String,
    api: Arc<Mutex<Api>>,
}

async fn serve() -> Fake {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let cert = rcgen::CertificateParams::new(vec!["pve-01.example.test".to_owned()])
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
    let api = Arc::new(Mutex::new(Api::default()));
    let shared = api.clone();
    tokio::spawn(async move {
        loop {
            let (tcp, _) = listener.accept().await.unwrap();
            let acceptor = acceptor.clone();
            let api = shared.clone();
            tokio::spawn(async move {
                let Ok(stream) = acceptor.accept(tcp).await else {
                    return;
                };
                let service = hyper::service::service_fn(move |request: Request<Incoming>| {
                    let api = api.clone();
                    async move {
                        assert_eq!(request.method(), hyper::Method::GET);
                        let auth = request.headers().get("authorization");
                        let authorized = auth.is_some_and(|v| v == AUTH);
                        let path = request.uri().path().to_owned();
                        let (status, body) = answer(&mut api.lock().unwrap(), &path, authorized);
                        let mut response = Response::new(Full::new(Bytes::from(body.to_string())));
                        *response.status_mut() = hyper::StatusCode::from_u16(status).unwrap();
                        Ok::<_, Infallible>(response)
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });
    Fake { port, print, api }
}

fn params(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

async fn collect(port: u16, pairs: &[(&str, &str)]) -> Vec<Sample> {
    let port = port.to_string();
    let mut all = params(&[("port", port.as_str())]);
    all.extend(params(pairs));
    let sensor = build(PROXMOX, &all, Place::Relay).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    sensor.collect(deadline).await.unwrap()
}

fn find<'a>(samples: &'a [Sample], metric: &str, instance: &str) -> Option<&'a Sample> {
    samples
        .iter()
        .find(|s| s.sensor == metric && s.instance == instance)
}

fn value(samples: &[Sample], metric: &str, instance: &str) -> Option<f64> {
    find(samples, metric, instance).map(|s| s.value)
}

fn up(samples: &[Sample]) -> &Sample {
    find(samples, "up", "").unwrap()
}

#[tokio::test]
async fn a_pinned_node_is_read_with_the_token() {
    let fake = serve().await;
    let pinned = [("token", SECRET), ("fingerprint", fake.print.as_str())];
    let samples = collect(fake.port, &pinned).await;
    let up = up(&samples);
    assert_eq!(up.value, 1.0, "{samples:?}");
    assert_eq!(up.labels["version"], "8.3.2");
    assert_eq!(up.labels["cluster"], "prod");
    assert!(!up.labels.contains_key("unread"));
    assert_eq!(value(&samples, "quorate", ""), Some(1.0));
    assert_eq!(value(&samples, "nodes_online", ""), Some(1.0));
    assert_eq!(value(&samples, "node_online", "pve-02"), Some(0.0));
    assert_eq!(
        value(&samples, "storage_usage_ratio", "pve-01/local-zfs"),
        Some(0.9)
    );
    assert_eq!(value(&samples, "ha_resources_error", ""), Some(1.0));
    // Of the stopped guests, the one set to start at boot.
    let onboot = find(&samples, "guests_onboot_stopped", "").unwrap();
    assert_eq!(
        (onboot.value, onboot.labels["guests"].as_str()),
        (1.0, "101 (db-01)")
    );
    // Every request carried the token; only stopped guests of online
    // nodes were asked about.
    let api = fake.api.lock().unwrap();
    assert!(api.seen.iter().all(|(_, authorized)| *authorized));
    let configs: Vec<&str> = api
        .seen
        .iter()
        .map(|(path, _)| path.as_str())
        .filter(|p| p.ends_with("/config"))
        .collect();
    assert_eq!(
        configs,
        [
            "/api2/json/nodes/pve-01/qemu/101/config",
            "/api2/json/nodes/pve-01/lxc/105/config"
        ]
    );
}

#[tokio::test]
async fn a_certificate_not_trusted_never_sees_the_token() {
    let fake = serve().await;
    let samples = collect(fake.port, &[("token", SECRET)]).await;
    let up = up(&samples);
    assert_eq!((up.value, up.labels["reason"].as_str()), (0.0, "tls"));
    assert!(up.labels["error"].contains("not trusted"), "{up:?}");
    assert!(up.labels["error"].contains(&fake.print));
    let other = "AB:".repeat(31) + "AB";
    let pairs = [("token", SECRET), ("fingerprint", other.as_str())];
    let samples = collect(fake.port, &pairs).await;
    let error = &self::up(&samples).labels["error"];
    assert!(error.contains("the certificate changed") && error.contains(&fake.print));
    // No request got through the handshake.
    assert!(fake.api.lock().unwrap().seen.is_empty());
}

#[tokio::test]
async fn refusals_say_what_to_do() {
    let fake = serve().await;
    let print = fake.print.as_str();
    // Without a secret: the API answers, the token is missing.
    let samples = collect(fake.port, &[("fingerprint", print)]).await;
    let up = self::up(&samples);
    assert_eq!(up.labels["reason"], "login");
    assert!(up.labels["error"].contains("no token"));
    let wrong = [
        ("token", "00000000-0000-0000-0000-000000000000"),
        ("fingerprint", print),
    ];
    let samples = collect(fake.port, &wrong).await;
    assert!(self::up(&samples).labels["error"].contains("refused the token"));
    // Without the auditor's role on /.
    fake.api.lock().unwrap().forbidden = vec!["/cluster/status"];
    let pinned = [("token", SECRET), ("fingerprint", print)];
    let samples = collect(fake.port, &pinned).await;
    let up = self::up(&samples);
    assert_eq!(up.labels["reason"], "permission");
    assert!(up.labels["error"].contains("PVEAuditor"));
    // High availability and guests' settings are read when allowed.
    fake.api.lock().unwrap().forbidden = vec![
        "/cluster/ha/status/current",
        "/nodes/pve-01/qemu/101/config",
    ];
    let samples = collect(fake.port, &pinned).await;
    let up = self::up(&samples);
    assert_eq!(up.value, 1.0);
    assert_eq!(
        up.labels["unread"],
        "HA (not allowed), settings of 1 stopped VM or container"
    );
    assert!(find(&samples, "ha_resources", "").is_none());
    assert_eq!(value(&samples, "guests_onboot_stopped", ""), Some(0.0));
}

#[tokio::test]
async fn a_closed_port_is_down() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let samples = collect(port, &[("token", SECRET)]).await;
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].labels["reason"], "connect");
    assert!(!samples[0].labels["error"].contains(SECRET));
}
