//! `proxmox`: a Proxmox VE node or cluster read through its REST API with
//! a read-only API token (ADR-0233): quorum, nodes online, processor and
//! memory per node, use of each storage, high availability resources in
//! error, and guests set to start at boot that are stopped.
//!
//! Parameters: `host` (`127.0.0.1`), `port` (8006), `token_id` (the
//! token's full ID, `monitorflow@pve!monitorflow` by default, as the guide
//! creates it), `token` (its secret, sealed by the server, never stored
//! with the other parameters nor returned) and `fingerprint` (the SHA-256
//! of the API's certificate, which the cluster's own CA signs unless the
//! node was given another one).
//!
//! The server's agent runs it against its own node, a probe (the central
//! server or a relay, ADR-0148) against a node's address. The API is HTTPS
//! only, and its certificate is always verified, by the machine's roots
//! and the name or by the pinned fingerprint, during the handshake, so the
//! token never reaches a certificate that is not trusted. Every request is
//! a `GET`, which the `PVEAuditor` role allows: the check changes nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use monitorflow_common::config::valid_proxmox_token_id;
use monitorflow_common::tls::trust::{self, Trust, Verifier};
use monitorflow_sensors::port::{parse_host, Host};
use monitorflow_sensors::{BuildError, Sample, Sensor, SensorError};
use reqwest::header::{HeaderValue, ACCEPT, AUTHORIZATION};
use serde_json::Value;

use crate::{check_place, down, label, ratio, within, Failure, Params, Place, Reason};

/// The token's full ID, `user@realm!tokenid`: not secret.
pub const TOKEN_ID_PARAM: &str = "token_id";
/// The token's secret: a sealed parameter.
pub const TOKEN_PARAM: &str = "token";
/// The token the guide creates.
pub const DEFAULT_TOKEN_ID: &str = "monitorflow@pve!monitorflow";
/// Port of the API (`pveproxy`) by default.
pub const DEFAULT_PORT: u16 = 8006;

/// Longest secret: Proxmox makes UUIDs.
const MAX_TOKEN: usize = 256;
/// Bytes read in one collection, at most.
const MAX_BYTES: usize = 32 << 20;
/// Stopped guests whose settings are read in one collection, at most.
const MAX_CONFIGS: usize = 100;
/// Longest label naming resources or guests.
const MAX_NAMES: usize = 200;
/// Longest instance: a node, or a node and a storage.
const MAX_INSTANCE: usize = 128;

pub struct Proxmox {
    /// `https://host:port/api2/json`.
    base: String,
    /// `PVEAPIToken=id=secret`, marked sensitive; `None` without a secret.
    auth: Option<HeaderValue>,
    secret: Option<String>,
    http: reqwest::Client,
    verifier: Arc<Verifier>,
}

impl std::fmt::Debug for Proxmox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Proxmox")
            .field("base", &self.base)
            .field("token", &self.secret.as_ref().map(|_| "set"))
            .finish()
    }
}

impl Proxmox {
    pub(crate) fn from_params(p: &mut Params<'_>, place: Place<'_>) -> Result<Self, BuildError> {
        let raw = p.get("host").unwrap_or("127.0.0.1");
        let host = parse_host(raw).map_err(|reason| p.bad("host", reason))?;
        let port = match p.get("port") {
            None => DEFAULT_PORT,
            Some(port) => port
                .parse::<u16>()
                .ok()
                .filter(|p| *p > 0)
                .ok_or_else(|| p.bad("port", "must be between 1 and 65535"))?,
        };
        let token_id = p
            .get(TOKEN_ID_PARAM)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_TOKEN_ID);
        if !valid_proxmox_token_id(token_id) {
            return Err(p.bad(
                TOKEN_ID_PARAM,
                "must be the token's full ID, user@realm!tokenid, as `pveum user token add` shows it",
            ));
        }
        let secret = p.get(TOKEN_PARAM).filter(|t| !t.is_empty());
        if secret.is_some_and(|t| t.len() > MAX_TOKEN || !t.bytes().all(|b| b.is_ascii_graphic())) {
            return Err(p.bad(
                TOKEN_PARAM,
                "must be at most 256 visible characters, without spaces",
            ));
        }
        let fingerprint = match p.get("fingerprint").filter(|s| !s.is_empty()) {
            None => None,
            Some(text) => Some(trust::parse_fingerprint(text).ok_or_else(|| {
                p.bad(
                    "fingerprint",
                    "must be a SHA-256 fingerprint: 64 hexadecimal digits",
                )
            })?),
        };
        check_place(p, place, &host, port)?;
        let base = match &host {
            Host::Ip(std::net::IpAddr::V6(ip)) => format!("https://[{ip}]:{port}/api2/json"),
            Host::Ip(ip) => format!("https://{ip}:{port}/api2/json"),
            Host::Name(name) => format!("https://{name}:{port}/api2/json"),
        };
        let auth = match secret {
            None => None,
            Some(secret) => {
                let mut value = HeaderValue::from_str(&format!("PVEAPIToken={token_id}={secret}"))
                    .map_err(|_| p.bad(TOKEN_PARAM, "is not a valid header value"))?;
                value.set_sensitive(true);
                Some(value)
            }
        };
        let refused = |e: String| p.refused(format!("cannot prepare its TLS client: {e}"));
        // The machine's roots and the name, or the pinned certificate.
        let verifier =
            Verifier::new(crate::roots(), Trust::Verify(fingerprint)).map_err(refused)?;
        let config = verifier.config().map_err(refused)?;
        let mut http = reqwest::Client::builder();
        if matches!(place, Place::Central) {
            // A name is checked as it resolves: never link-local (ADR-0150).
            http = http.dns_resolver(crate::central::resolver());
        }
        let http = http
            .use_preconfigured_tls(config)
            // A proxy of the environment would see the token, and a
            // redirect would take it elsewhere.
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .https_only(true)
            .connect_timeout(Duration::from_secs(10))
            // One connection serves a collection's requests; none is kept
            // until the next one (ADR-0183).
            .pool_idle_timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| p.refused(format!("cannot prepare its HTTP client: {e}")))?;
        Ok(Self {
            base,
            auth,
            secret: secret.map(str::to_owned),
            http,
            verifier,
        })
    }

    /// `text` without the token's secret, should an error ever quote it.
    fn scrub(&self, text: &str) -> String {
        match &self.secret {
            Some(secret) if secret.len() >= 8 => text.replace(secret.as_str(), "***"),
            _ => text.to_owned(),
        }
    }

    /// Why a request failed; for a refused certificate, what it is now,
    /// as the handshake saw it.
    fn failure(&self, error: reqwest::Error) -> Failure {
        let failure = crate::jmx::failure(error);
        match self.verifier.failure() {
            Some(text) if failure.reason == Reason::Tls => Failure::new(Reason::Tls, text),
            _ => failure,
        }
    }

    /// The `data` of one `GET`, its body bounded by what `budget` has
    /// left; a refusal with its HTTP status (0 without one).
    async fn get(&self, path: &str, budget: &mut usize) -> Result<Value, (u16, Failure)> {
        let mut request = self
            .http
            .get(format!("{}{path}", self.base))
            .header(ACCEPT, "application/json");
        // Without a secret, the request still says whether the API answers
        // and which certificate it has.
        if let Some(auth) = &self.auth {
            request = request.header(AUTHORIZATION, auth.clone());
        }
        let mut response = request.send().await.map_err(|e| (0, self.failure(e)))?;
        let status = response.status().as_u16();
        let refused = |failure| Err((status, failure));
        match status {
            200 => {}
            401 if self.auth.is_none() => {
                return refused(Failure::new(
                    Reason::Login,
                    "no token: enter the API token's secret on the check",
                ))
            }
            401 => {
                return refused(Failure::new(
                    Reason::Login,
                    "Proxmox refused the token (401): check its ID and secret, and that it was not removed or did not expire",
                ))
            }
            403 => {
                return refused(Failure::new(
                    Reason::Permission,
                    format!(
                        "the token may not read {path} (403): give the user and its token the PVEAuditor role on /, as the guide says"
                    ),
                ))
            }
            status => {
                return refused(Failure::new(
                    Reason::Protocol,
                    format!("the API answered {status} to {path}"),
                ))
            }
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| (0, self.failure(e)))? {
            if chunk.len() > *budget {
                return Err((
                    0,
                    Failure::new(
                        Reason::Protocol,
                        "the API's answers exceed 32 MiB in one collection",
                    ),
                ));
            }
            *budget -= chunk.len();
            body.extend_from_slice(&chunk);
        }
        let mut value: Value = serde_json::from_slice(&body)
            .map_err(|e| (0, Failure::new(Reason::Protocol, format!("{path}: {e}"))))?;
        Ok(value["data"].take())
    }

    async fn read(&self) -> Result<Vec<Sample>, Failure> {
        let started = Instant::now();
        let mut budget = MAX_BYTES;
        let version = self
            .get("/version", &mut budget)
            .await
            .map_err(|(_, f)| f)?;
        let response = started.elapsed().as_secs_f64();
        let status = self
            .get("/cluster/status", &mut budget)
            .await
            .map_err(|(_, f)| f)?;
        let resources = self
            .get("/cluster/resources", &mut budget)
            .await
            .map_err(|(_, f)| f)?;
        // What the check does without, said in `up`'s `unread`.
        let mut unread = Vec::new();
        let ha = match self.get("/cluster/ha/status/current", &mut budget).await {
            Ok(ha) => Some(ha),
            Err((status, failure)) => {
                unread.push(format!("HA ({})", why(status, &failure)));
                None
            }
        };
        let view = View::read(&status, &resources);
        let stopped = view.stopped_guests();
        let mut onboot = Vec::new();
        let mut missed = 0usize;
        // Only stopped guests are asked about: whether a running one
        // starts at boot does not matter now.
        for guest in stopped.iter().take(MAX_CONFIGS) {
            let path = format!("/nodes/{}/{}/{}/config", guest.node, guest.kind, guest.vmid);
            match self.get(&path, &mut budget).await {
                Ok(config) if flag(&config["onboot"]) => onboot.push(guest.shown()),
                Ok(_) => {}
                Err(_) => missed += 1,
            }
        }
        if missed > 0 {
            unread.push(format!("settings of {}", stopped_guests(missed)));
        }
        if stopped.len() > MAX_CONFIGS {
            let over = stopped_guests(stopped.len() - MAX_CONFIGS);
            unread.push(format!("settings of {over} (more than {MAX_CONFIGS})"));
        }
        let mut up = Sample::metric("up", 1.0).with_label(
            "version",
            label(version["version"].as_str().unwrap_or(""), 64),
        );
        if let Some(name) = &view.cluster {
            up = up.with_label("cluster", label(name, 64));
        }
        if !unread.is_empty() {
            up = up.with_label("unread", label(&unread.join(", "), MAX_NAMES));
        }
        let mut out = vec![up, Sample::metric("response_seconds", response)];
        out.extend(view.samples());
        if let Some(ha) = &ha {
            out.extend(ha_samples(ha));
        }
        out.push(
            Sample::metric("guests_onboot_stopped", onboot.len() as f64)
                .with_label("guests", label(&onboot.join(", "), MAX_NAMES)),
        );
        Ok(out)
    }
}

/// Why an optional read failed, in a word or two.
fn why(status: u16, failure: &Failure) -> &'static str {
    match status {
        403 => "not allowed",
        _ if failure.reason == Reason::Timeout => "timed out",
        _ => "failed",
    }
}

/// `1 stopped VM or container`, `2 stopped VMs and containers`, as
/// the glossary names guests on screen.
fn stopped_guests(count: usize) -> String {
    match count {
        1 => "1 stopped VM or container".to_owned(),
        n => format!("{n} stopped VMs and containers"),
    }
}

/// A Proxmox boolean: `1`, `"1"` or `true`.
fn flag(value: &Value) -> bool {
    value.as_i64() == Some(1) || value.as_str() == Some("1") || value.as_bool() == Some(true)
}

/// The entries of a list answer; none when it is not a list.
fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// A name Proxmox gives nodes and storages, safe in a path and a label:
/// never `.` or `..`.
fn plain(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// A virtual machine or container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Guest {
    pub vmid: u32,
    /// `qemu` or `lxc`.
    pub kind: &'static str,
    pub name: String,
    pub node: String,
    pub running: bool,
    pub stopped: bool,
}

impl Guest {
    /// As Proxmox's tree shows it: `100 (web-01)`.
    fn shown(&self) -> String {
        if self.name.is_empty() {
            self.vmid.to_string()
        } else {
            format!("{} ({})", self.vmid, label(&self.name, 64))
        }
    }
}

/// A node: whether the cluster sees it, and what it uses.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Node {
    pub online: bool,
    pub cpu: Option<f64>,
    pub mem: Option<f64>,
    pub maxmem: Option<f64>,
}

/// A storage as one node sees it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Storage {
    pub node: String,
    pub name: String,
    pub kind: String,
    pub shared: bool,
    pub active: bool,
    pub used: f64,
    pub total: f64,
}

/// What `/cluster/status` and `/cluster/resources` say.
#[derive(Debug, Default)]
pub(crate) struct View {
    /// The cluster's name and whether it is quorate; `None` for a node
    /// alone, which has no quorum to lose.
    pub cluster: Option<String>,
    pub quorate: Option<bool>,
    pub nodes: BTreeMap<String, Node>,
    pub storages: Vec<Storage>,
    pub guests: Vec<Guest>,
}

impl View {
    pub(crate) fn read(status: &Value, resources: &Value) -> Self {
        let mut view = Self::default();
        // Membership as corosync sees it, else what the node itself says.
        let mut members = BTreeMap::new();
        for entry in items(status) {
            let name = entry["name"].as_str().unwrap_or("");
            match entry["type"].as_str() {
                Some("cluster") => {
                    view.cluster = Some(label(name, 64));
                    view.quorate = Some(flag(&entry["quorate"]));
                }
                Some("node") if plain(name) => {
                    let online = match &entry["online"] {
                        Value::Null => None,
                        value => Some(flag(value)),
                    };
                    members.insert(name.to_owned(), online);
                }
                _ => {}
            }
        }
        for item in items(resources) {
            let node = item["node"].as_str().unwrap_or("");
            if !plain(node) {
                continue;
            }
            let number = |key: &str| item[key].as_f64().filter(|v| v.is_finite() && *v >= 0.0);
            match item["type"].as_str() {
                Some("node") => {
                    let online = members
                        .get(node)
                        .copied()
                        .flatten()
                        .unwrap_or(item["status"] == "online");
                    view.nodes.insert(
                        node.to_owned(),
                        Node {
                            online,
                            cpu: number("cpu").filter(|_| online),
                            mem: number("mem").filter(|_| online),
                            maxmem: number("maxmem").filter(|_| online),
                        },
                    );
                }
                Some("storage") => {
                    let name = item["storage"].as_str().unwrap_or("");
                    if plain(name) {
                        view.storages.push(Storage {
                            node: node.to_owned(),
                            name: name.to_owned(),
                            kind: label(item["plugintype"].as_str().unwrap_or(""), 32),
                            shared: flag(&item["shared"]),
                            active: item["status"] == "available",
                            used: number("disk").unwrap_or(0.0),
                            total: number("maxdisk").unwrap_or(0.0),
                        });
                    }
                }
                Some(kind @ ("qemu" | "lxc")) => {
                    let Some(vmid) = item["vmid"].as_u64().and_then(|v| u32::try_from(v).ok())
                    else {
                        continue;
                    };
                    if flag(&item["template"]) {
                        continue;
                    }
                    view.guests.push(Guest {
                        vmid,
                        kind: if kind == "qemu" { "qemu" } else { "lxc" },
                        name: item["name"].as_str().unwrap_or("").to_owned(),
                        node: node.to_owned(),
                        running: item["status"] == "running",
                        stopped: item["status"] == "stopped",
                    });
                }
                _ => {}
            }
        }
        // A member the resources leave out still counts, offline.
        for (name, online) in members {
            view.nodes.entry(name).or_insert(Node {
                online: online.unwrap_or(false),
                ..Node::default()
            });
        }
        view.guests.sort_by_key(|g| g.vmid);
        view
    }

    fn online(&self, node: &str) -> bool {
        self.nodes.get(node).is_some_and(|n| n.online)
    }

    /// Stopped guests of online nodes, whose settings can be read: a
    /// guest of an offline node is that node's incident.
    pub(crate) fn stopped_guests(&self) -> Vec<Guest> {
        self.guests
            .iter()
            .filter(|g| g.stopped && self.online(&g.node))
            .cloned()
            .collect()
    }

    pub(crate) fn samples(&self) -> Vec<Sample> {
        let mut out = Vec::new();
        if let Some(quorate) = self.quorate {
            out.push(Sample::metric("quorate", f64::from(u8::from(quorate))));
        }
        let online = self.nodes.values().filter(|n| n.online).count();
        out.push(Sample::metric("nodes", self.nodes.len() as f64));
        out.push(Sample::metric("nodes_online", online as f64));
        for (name, node) in &self.nodes {
            let name = label(name, MAX_INSTANCE);
            out.push(
                Sample::metric("node_online", f64::from(u8::from(node.online)))
                    .with_instance(&name),
            );
            if let Some(cpu) = node.cpu {
                out.push(Sample::metric("node_cpu_usage_ratio", cpu.min(1.0)).with_instance(&name));
            }
            if let (Some(mem), Some(max)) = (node.mem, node.maxmem) {
                out.push(Sample::metric("node_memory_used_bytes", mem).with_instance(&name));
                out.push(Sample::metric("node_memory_total_bytes", max).with_instance(&name));
                if let Some(r) = ratio(mem, max) {
                    out.push(Sample::metric("node_memory_usage_ratio", r).with_instance(&name));
                }
            }
        }
        out.extend(self.storage_samples());
        out.push(Sample::metric("guests", self.guests.len() as f64));
        let running = self.guests.iter().filter(|g| g.running).count();
        out.push(Sample::metric("guests_running", running as f64));
        out
    }

    /// Each storage of an online node, as `node/storage`; a shared one
    /// (NFS, Ceph, iSCSI) once, by its name alone, as every node sees the
    /// same space: one full share is one incident, not one per node.
    fn storage_samples(&self) -> Vec<Sample> {
        let mut out = Vec::new();
        let mut shared: BTreeMap<&str, Vec<&Storage>> = BTreeMap::new();
        for storage in self.storages.iter().filter(|s| self.online(&s.node)) {
            if storage.shared {
                shared.entry(&storage.name).or_default().push(storage);
                continue;
            }
            let instance = label(&format!("{}/{}", storage.node, storage.name), MAX_INSTANCE);
            out.extend(storage_metrics(&instance, storage, storage.active, None));
        }
        for (name, seen) in shared {
            // Space from a node that reaches it; active only where every
            // online node does, the others named.
            let away: BTreeSet<&str> = seen
                .iter()
                .filter(|s| !s.active)
                .map(|s| s.node.as_str())
                .collect();
            let from = seen.iter().find(|s| s.active).unwrap_or(&seen[0]);
            let nodes = away.into_iter().collect::<Vec<_>>().join(", ");
            let instance = label(name, MAX_INSTANCE);
            out.extend(storage_metrics(
                &instance,
                from,
                nodes.is_empty(),
                Some(&nodes),
            ));
        }
        out
    }
}

fn storage_metrics(
    instance: &str,
    storage: &Storage,
    active: bool,
    away: Option<&str>,
) -> Vec<Sample> {
    let mut state = Sample::metric("storage_active", f64::from(u8::from(active)))
        .with_instance(instance)
        .with_label("type", &storage.kind)
        .with_label("shared", if storage.shared { "true" } else { "false" });
    if let Some(away) = away.filter(|a| !a.is_empty()) {
        state = state.with_label("unreachable_from", label(away, MAX_NAMES));
    }
    let mut out = vec![state];
    if storage.active && storage.total > 0.0 {
        out.push(Sample::metric("storage_used_bytes", storage.used).with_instance(instance));
        out.push(Sample::metric("storage_total_bytes", storage.total).with_instance(instance));
        if let Some(r) = ratio(storage.used, storage.total) {
            out.push(Sample::metric("storage_usage_ratio", r).with_instance(instance));
        }
    }
    out
}

/// High availability resources, and those in the `error` state, which
/// Proxmox leaves for a person to clear.
pub(crate) fn ha_samples(ha: &Value) -> Vec<Sample> {
    let services: Vec<&Value> = ha
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["type"] == "service")
        .collect();
    let failed: Vec<String> = services
        .iter()
        .filter(|s| s["state"] == "error")
        .map(|s| label(s["sid"].as_str().unwrap_or("?"), 32))
        .collect();
    vec![
        Sample::metric("ha_resources", services.len() as f64),
        Sample::metric("ha_resources_error", failed.len() as f64)
            .with_label("resources", label(&failed.join(", "), MAX_NAMES)),
    ]
}

#[async_trait::async_trait]
impl Sensor for Proxmox {
    async fn collect(&self, deadline: tokio::time::Instant) -> Result<Vec<Sample>, SensorError> {
        Ok(match within(deadline, self.read()).await {
            Ok(samples) => samples,
            Err(failure) => {
                let failure = Failure::new(failure.reason, self.scrub(&failure.error));
                vec![down(None, &failure)]
            }
        })
    }
}

#[cfg(test)]
mod tests;
