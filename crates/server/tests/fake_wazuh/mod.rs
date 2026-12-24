//! A stand-in for Wazuh over HTTPS with a self-signed certificate
//! (ADR-0247): the server API and the indexer on one port, answering in
//! the forms 4.14.12 and 5.0.0 answered.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use monitorflow_common::redact::Secret;
use monitorflow_common::tls::trust::{fingerprint, show_fingerprint};
use monitorflow_server::wazuh::Endpoint;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::{json, Value};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::server::TlsStream;
use tokio_rustls::TlsAcceptor;

pub const USER: &str = "monitorflow";
pub const PASSWORD: &str = "Read-0nly-Test-Wazuh";

/// How it behaves, changed by the tests while it runs.
pub struct World {
    /// `4.14.12` or `5.0.0`.
    pub version: String,
    pub agents: Vec<Value>,
    /// Agent, severity as written, count.
    pub vulnerabilities: Vec<(String, String, i64)>,
    /// Agent, high, critical.
    pub alerts: Vec<(String, i64, i64)>,
    /// What a search that asks for documents finds.
    pub documents: Vec<Value>,
    /// Refuses the tokens given before now, as after a role changed.
    pub revoked: usize,
    /// Tokens given.
    pub tokens: usize,
    /// Answers everything after this long.
    pub delay: Duration,
    /// Answers everything with this instead.
    pub instead: Option<(u16, Vec<u8>)>,
    /// The indexer answers this status instead.
    pub indexer_status: Option<u16>,
    /// Every request: method, path with query, body.
    pub seen: Vec<(String, String, Value)>,
}

pub type Shared = Arc<Mutex<World>>;

pub struct FakeWazuh {
    pub url: String,
    pub fingerprint: String,
    pub world: Shared,
}

struct Tls {
    listener: TcpListener,
    acceptor: TlsAcceptor,
}

impl axum::serve::Listener for Tls {
    type Io = TlsStream<TcpStream>;
    type Addr = std::net::SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let (tcp, addr) = self.listener.accept().await.unwrap();
            // A client that refuses the certificate leaves here.
            if let Ok(stream) = self.acceptor.accept(tcp).await {
                return (stream, addr);
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

/// An agent as `GET /agents` lists it.
pub fn agent(id: &str, name: &str, ip: &str, status: &str) -> Value {
    json!({
        "id": id, "name": name, "ip": ip, "registerIP": "any", "status": status,
        "version": "Wazuh v4.14.12", "lastKeepAlive": "2026-12-24T05:06:40+00:00",
        "dateAdd": "2026-12-24T05:03:30+00:00", "os": {"platform": "debian"},
        "group": ["default"],
    })
}

impl FakeWazuh {
    pub async fn start(version: &str, agents: Vec<Value>) -> Self {
        let world = Arc::new(Mutex::new(World {
            version: version.into(),
            agents,
            vulnerabilities: Vec::new(),
            alerts: Vec::new(),
            documents: Vec::new(),
            revoked: 0,
            tokens: 0,
            delay: Duration::ZERO,
            instead: None,
            indexer_status: None,
            seen: Vec::new(),
        }));
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let cert = rcgen::CertificateParams::new(vec!["localhost".to_owned()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let fingerprint = show_fingerprint(&fingerprint(cert.der()));
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let config =
            rustls::ServerConfig::builder_with_provider(monitorflow_common::tls::provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert.der().clone()], key)
                .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("https://{}", listener.local_addr().unwrap());
        let app = Router::new()
            .route("/security/user/authenticate", post(authenticate))
            .route("/", get(root))
            .route("/agents", get(agents_page))
            .route("/{index}/_search", post(search))
            .layer(axum::middleware::from_fn_with_state(world.clone(), before))
            .with_state(world.clone());
        let tls = Tls {
            listener,
            acceptor: TlsAcceptor::from(Arc::new(config)),
        };
        tokio::spawn(async move { axum::serve(tls, app).await.unwrap() });
        Self {
            url,
            fingerprint,
            world,
        }
    }

    pub fn endpoint(&self) -> Endpoint {
        Endpoint {
            url: self.url.clone(),
            user: USER.into(),
            password: Secret::new(PASSWORD),
            fingerprint: Some(self.fingerprint.clone()),
        }
    }

    pub fn set(&self, change: impl FnOnce(&mut World)) {
        change(&mut self.world.lock().unwrap());
    }

    /// Bodies of the searches received.
    pub fn searches(&self) -> Vec<(String, Value)> {
        let world = self.world.lock().unwrap();
        world
            .seen
            .iter()
            .filter(|(_, path, _)| path.contains("/_search"))
            .map(|(_, path, body)| (path.clone(), body.clone()))
            .collect()
    }
}

async fn before(
    State(world): State<Shared>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, 1 << 20).await.unwrap();
    let (delay, instead) = {
        let mut world = world.lock().unwrap();
        world.seen.push((
            parts.method.to_string(),
            parts.uri.to_string(),
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        ));
        (world.delay, world.instead.clone())
    };
    tokio::time::sleep(delay).await;
    if let Some((status, body)) = instead {
        return (StatusCode::from_u16(status).unwrap(), body).into_response();
    }
    let request = axum::extract::Request::from_parts(parts, bytes.into());
    next.run(request).await
}

fn refused(title: &str, detail: &str) -> Response {
    let body = Json(json!({"title": title, "detail": detail}));
    (StatusCode::UNAUTHORIZED, body).into_response()
}

fn signed_in(headers: &HeaderMap) -> bool {
    let pair = base64::engine::general_purpose::STANDARD.encode(format!("{USER}:{PASSWORD}"));
    headers
        .get("authorization")
        .is_some_and(|v| *v == format!("Basic {pair}"))
}

async fn authenticate(State(world): State<Shared>, headers: HeaderMap) -> Response {
    if !signed_in(&headers) {
        return refused("Unauthorized", "Invalid credentials");
    }
    let mut world = world.lock().unwrap();
    world.tokens += 1;
    format!("head.{}.sign", world.tokens).into_response()
}

fn token_holds(world: &World, headers: &HeaderMap) -> bool {
    headers
        .get("authorization")
        .and_then(|v| {
            v.to_str()
                .ok()?
                .strip_prefix("Bearer head.")?
                .strip_suffix(".sign")
        })
        .and_then(|n| n.parse::<usize>().ok())
        .is_some_and(|n| n > world.revoked && n <= world.tokens)
}

async fn root(State(world): State<Shared>, headers: HeaderMap) -> Response {
    let world = world.lock().unwrap();
    if !token_holds(&world, &headers) {
        return refused("Unauthorized", "Invalid token");
    }
    Json(json!({"data": {"title": "Wazuh API REST", "api_version": world.version}, "error": 0}))
        .into_response()
}

#[derive(serde::Deserialize)]
struct Window {
    limit: usize,
    offset: usize,
}

async fn agents_page(
    State(world): State<Shared>,
    Query(window): Query<Window>,
    headers: HeaderMap,
) -> Response {
    let world = world.lock().unwrap();
    if !token_holds(&world, &headers) {
        return refused("Unauthorized", "Invalid token");
    }
    let items: Vec<&Value> = world
        .agents
        .iter()
        .skip(window.offset)
        .take(window.limit)
        .collect();
    Json(json!({"error": 0, "data": {
        "affected_items": items, "total_affected_items": world.agents.len(),
        "total_failed_items": 0, "failed_items": [],
    }}))
    .into_response()
}

async fn search(
    State(world): State<Shared>,
    Path(index): Path<String>,
    headers: HeaderMap,
    Json(query): Json<Value>,
) -> Response {
    if !signed_in(&headers) {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    }
    let world = world.lock().unwrap();
    if let Some(status) = world.indexer_status {
        let body = Json(
            json!({"error": {"reason": "no permissions for [indices:data/read/search]"},
            "status": status}),
        );
        return (StatusCode::from_u16(status).unwrap(), body).into_response();
    }
    let mut answer = json!({
        "took": 1, "timed_out": false,
        "_shards": {"total": 1, "successful": 1, "skipped": 0, "failed": 0},
        "hits": {"total": {"value": world.documents.len(), "relation": "eq"}, "hits": []},
    });
    let Some(composite) = query.pointer("/aggs/pairs/composite") else {
        answer["hits"]["hits"] = world
            .documents
            .iter()
            .map(|d| json!({"_source": d}))
            .collect();
        return Json(answer).into_response();
    };
    let all: Vec<Value> = if index.contains("vulnerabilities") {
        world
            .vulnerabilities
            .iter()
            .map(|(agent, severity, count)| {
                json!({"key": {"agent": agent, "severity": severity}, "doc_count": count})
            })
            .collect()
    } else {
        world
            .alerts
            .iter()
            .map(|(agent, high, critical)| {
                json!({"key": {"agent": agent}, "doc_count": high + critical,
                    "critical": {"doc_count": critical}})
            })
            .collect()
    };
    let start = composite.get("after").map_or(0, |after| {
        all.iter().position(|b| b["key"] == *after).unwrap() + 1
    });
    let size = composite["size"].as_u64().unwrap() as usize;
    let found: Vec<Value> = all.into_iter().skip(start).take(size).collect();
    answer["aggregations"] = json!({"pairs": {"buckets": found}});
    if let Some(last) = found.last() {
        answer["aggregations"]["pairs"]["after_key"] = last["key"].clone();
    }
    Json(answer).into_response()
}
