//! Proxmox VE snapshots of VMs and containers over the HTTPS REST API
//! (ADR-0044, ADR-0093).
//!
//! [`ProxmoxClient`] speaks to one cluster with an API token
//! (`Authorization: PVEAPIToken=user@realm!tokenid=secret`): it starts
//! snapshot, rollback and deletion tasks under
//! `/api2/json/nodes/{node}/{qemu|lxc}/{vmid}/snapshot` and polls
//! `/nodes/{node}/tasks/{upid}/status` until they stop. Certificates are
//! always verified, against the cluster's `ca_file` alone when set.
//!
//! [`ProxmoxSnapshotter`] maps servers to guests with the database and
//! keeps the newest `keep_snapshots` snapshots it took per guest.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use monitorflow_common::config::{valid_proxmox_token_id, ProxmoxClusterConfig, ProxmoxConfig};
use monitorflow_common::redact::Secret;
use reqwest::header::{HeaderValue, AUTHORIZATION};
use reqwest::{Method, Url};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::check::{self, Check};
use super::discovery::Owner;
use super::store::{self, VmRef};
use super::{
    bounded, Snapshot, SnapshotError, SnapshotName, SnapshotRequest, Snapshotter, Support,
};
use crate::api::audit::{self, Event};

/// Longest UPID accepted from the API.
const MAX_UPID: usize = 256;
/// Largest answer read from Proxmox: the guests of a large cluster stay
/// far below, and a bigger one is not waited for in memory.
const MAX_RESPONSE: usize = 32 << 20;

/// Timeouts of one cluster's client.
#[derive(Debug, Clone)]
pub struct ProxmoxOptions {
    /// One HTTP request, connection included.
    pub request_timeout: Duration,
    /// One task, from its start to its end.
    pub task_timeout: Duration,
    /// Between two task status polls.
    pub poll_interval: Duration,
}

impl ProxmoxOptions {
    pub fn from_config(config: &ProxmoxConfig) -> Self {
        Self {
            request_timeout: Duration::from_secs(config.request_timeout),
            task_timeout: Duration::from_secs(config.task_timeout),
            poll_interval: Duration::from_secs(1),
        }
    }
}

/// A snapshot as the API lists it.
#[derive(Debug, Clone, Deserialize)]
pub struct ListedSnapshot {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Unix time; absent on the `current` pseudo-snapshot.
    pub snaptime: Option<i64>,
}

/// A guest as `/cluster/resources?type=vm` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    pub vmid: u32,
    pub node: String,
    /// `qemu` or `lxc`.
    pub kind: String,
    pub name: String,
    pub template: bool,
}

/// Client of one Proxmox VE cluster's API.
#[derive(Debug, Clone)]
pub struct ProxmoxClient {
    http: reqwest::Client,
    base: Url,
    auth: HeaderValue,
    options: ProxmoxOptions,
}

impl ProxmoxClient {
    /// `base_url` is `https://host:8006`; `ca_pem` holds the only CA
    /// certificates trusted, else the built-in web roots are.
    pub fn new(
        base_url: &str,
        token_id: &str,
        secret: &Secret,
        ca_pem: Option<&[u8]>,
        options: ProxmoxOptions,
    ) -> Result<Self, SnapshotError> {
        let config = |m: &str| SnapshotError::Config(m.to_owned());
        let base = Url::parse(base_url).map_err(|_| config("url is not a URL"))?;
        if base.scheme() != "https" || base.host_str().is_none() {
            return Err(config("url must be an https URL"));
        }
        if !valid_proxmox_token_id(token_id) {
            return Err(config("token_id must look like user@realm!tokenid"));
        }
        let secret = secret.expose();
        if secret.is_empty() || !secret.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(config(
                "the token secret must be printable ASCII without spaces",
            ));
        }
        let mut auth = HeaderValue::from_str(&format!("PVEAPIToken={token_id}={secret}"))
            .map_err(|_| config("the token is not a valid header value"))?;
        auth.set_sensitive(true);
        let mut builder = reqwest::Client::builder()
            .https_only(true)
            // The token must not follow a redirect anywhere.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(options.request_timeout)
            .connect_timeout(options.request_timeout.min(Duration::from_secs(10)));
        if let Some(pem) = ca_pem {
            let certs = reqwest::Certificate::from_pem_bundle(pem)
                .map_err(|_| config("ca_file is not PEM"))?;
            if certs.is_empty() {
                return Err(config("ca_file holds no certificate"));
            }
            builder = builder.tls_built_in_root_certs(false);
            for cert in certs {
                builder = builder.add_root_certificate(cert);
            }
        }
        let http = builder
            .build()
            .map_err(|e| SnapshotError::Config(e.without_url().to_string()))?;
        Ok(Self {
            http,
            base,
            auth,
            options,
        })
    }

    /// Reads the token secret and the CA file of `cluster`.
    pub async fn from_config(
        cluster: &ProxmoxClusterConfig,
        options: ProxmoxOptions,
    ) -> Result<Self, SnapshotError> {
        let secret = read_secret(&cluster.token_secret_file).await?;
        let ca = match &cluster.ca_file {
            Some(path) => Some(tokio::fs::read(path).await.map_err(|e| {
                SnapshotError::Config(format!("cannot read {}: {e}", path.display()))
            })?),
            None => None,
        };
        Self::new(
            &cluster.url,
            &cluster.token_id,
            &secret,
            ca.as_deref(),
            options,
        )
    }

    /// Starts snapshot `name` of `vm` (disk only, without RAM) and returns
    /// the task's UPID.
    pub async fn create_snapshot(
        &self,
        vm: &VmRef,
        name: &str,
        description: &str,
    ) -> Result<String, SnapshotError> {
        let vmid = vm.vmid.to_string();
        let form = [("snapname", name), ("description", description)];
        let path = ["nodes", &vm.node, vm.kind.as_str(), &vmid, "snapshot"];
        upid(self.call(Method::POST, &path, &[], Some(&form)).await?)
    }

    pub async fn delete_snapshot(&self, vm: &VmRef, name: &str) -> Result<String, SnapshotError> {
        let vmid = vm.vmid.to_string();
        let path = ["nodes", &vm.node, vm.kind.as_str(), &vmid, "snapshot", name];
        upid(self.call(Method::DELETE, &path, &[], None).await?)
    }

    pub async fn rollback_snapshot(&self, vm: &VmRef, name: &str) -> Result<String, SnapshotError> {
        let vmid = vm.vmid.to_string();
        let path = [
            "nodes",
            &vm.node,
            vm.kind.as_str(),
            &vmid,
            "snapshot",
            name,
            "rollback",
        ];
        upid(self.call(Method::POST, &path, &[], None).await?)
    }

    /// Snapshots of `vm`, without the `current` pseudo-snapshot.
    pub async fn list_snapshots(&self, vm: &VmRef) -> Result<Vec<ListedSnapshot>, SnapshotError> {
        let vmid = vm.vmid.to_string();
        let path = ["nodes", &vm.node, vm.kind.as_str(), &vmid, "snapshot"];
        let data = self.call(Method::GET, &path, &[], None).await?;
        let mut list: Vec<ListedSnapshot> = serde_json::from_value(data)
            .map_err(|e| SnapshotError::InvalidResponse(bounded(&e.to_string())))?;
        list.retain(|s| s.name != "current");
        Ok(list)
    }

    /// Whether Proxmox can snapshot `vm` as it is configured now: every
    /// volume on storage that takes snapshots, no mount point it cannot
    /// snapshot.
    pub async fn can_snapshot(&self, vm: &VmRef) -> Result<bool, SnapshotError> {
        let vmid = vm.vmid.to_string();
        let path = ["nodes", &vm.node, vm.kind.as_str(), &vmid, "feature"];
        let data = self
            .call(Method::GET, &path, &[("feature", "snapshot")], None)
            .await?;
        match data.get("hasFeature") {
            Some(Value::Bool(b)) => Ok(*b),
            Some(Value::Number(n)) => Ok(n.as_i64() != Some(0)),
            _ => Err(SnapshotError::InvalidResponse(
                "no `hasFeature` in the answer".into(),
            )),
        }
    }

    /// The configuration of `vm`: its volumes and mount points.
    pub async fn guest_config(
        &self,
        vm: &VmRef,
    ) -> Result<serde_json::Map<String, Value>, SnapshotError> {
        let vmid = vm.vmid.to_string();
        let path = ["nodes", &vm.node, vm.kind.as_str(), &vmid, "config"];
        match self.call(Method::GET, &path, &[], None).await? {
            Value::Object(config) => Ok(config),
            _ => Err(SnapshotError::InvalidResponse(
                "the configuration is not an object".into(),
            )),
        }
    }

    /// The type of each storage `node` shows the token, like `dir` or
    /// `zfspool`.
    pub async fn storage_types(
        &self,
        node: &str,
    ) -> Result<HashMap<String, String>, SnapshotError> {
        #[derive(Deserialize)]
        struct Storage {
            storage: String,
            #[serde(rename = "type")]
            kind: String,
        }
        let data = self
            .call(Method::GET, &["nodes", node, "storage"], &[], None)
            .await?;
        let list: Vec<Storage> = serde_json::from_value(data)
            .map_err(|e| SnapshotError::InvalidResponse(bounded(&e.to_string())))?;
        Ok(list.into_iter().map(|s| (s.storage, s.kind)).collect())
    }

    /// Every VM and container of the cluster, with the node it is on.
    pub async fn resources(&self) -> Result<Vec<Resource>, SnapshotError> {
        let data = self
            .call(
                Method::GET,
                &["cluster", "resources"],
                &[("type", "vm")],
                None,
            )
            .await?;
        let Value::Array(items) = data else {
            return Err(SnapshotError::InvalidResponse(
                "the resources are not a list".into(),
            ));
        };
        Ok(items
            .iter()
            .filter_map(|item| {
                let text = |key: &str| item.get(key).and_then(Value::as_str).map(str::to_owned);
                Some(Resource {
                    vmid: u32::try_from(item.get("vmid")?.as_u64()?).ok()?,
                    node: text("node")?,
                    kind: text("type")?,
                    name: text("name").unwrap_or_default(),
                    template: item
                        .get("template")
                        .is_some_and(|t| t.as_u64() == Some(1) || t.as_bool() == Some(true)),
                })
            })
            .collect())
    }

    /// Polls task `upid` on `node` until it stops: `OK` or warnings
    /// succeed, any other exit status fails.
    pub async fn wait_task(&self, node: &str, upid: &str) -> Result<(), SnapshotError> {
        #[derive(Deserialize)]
        struct Status {
            status: String,
            exitstatus: Option<String>,
        }
        let deadline = tokio::time::Instant::now() + self.options.task_timeout;
        loop {
            let data = self
                .call(
                    Method::GET,
                    &["nodes", node, "tasks", upid, "status"],
                    &[],
                    None,
                )
                .await?;
            let status: Status = serde_json::from_value(data)
                .map_err(|e| SnapshotError::InvalidResponse(bounded(&e.to_string())))?;
            if status.status == "stopped" {
                let exit = status.exitstatus.unwrap_or_default();
                return if exit == "OK" || exit.starts_with("WARNINGS") {
                    Ok(())
                } else {
                    Err(SnapshotError::TaskFailed(bounded(&exit)))
                };
            }
            if tokio::time::Instant::now() + self.options.poll_interval > deadline {
                return Err(SnapshotError::Timeout {
                    upid: upid.to_owned(),
                });
            }
            tokio::time::sleep(self.options.poll_interval).await;
        }
    }

    /// Sends one request under `/api2/json/` and returns the answer's
    /// `data`. Every segment and query value is percent-encoded.
    async fn call(
        &self,
        method: Method,
        segments: &[&str],
        query: &[(&str, &str)],
        form: Option<&[(&str, &str)]>,
    ) -> Result<Value, SnapshotError> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .expect("an https URL has a path")
            .pop_if_empty()
            .extend(["api2", "json"])
            .extend(segments);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let mut request = self
            .http
            .request(method, url)
            .header(AUTHORIZATION, self.auth.clone());
        if let Some(form) = form {
            request = request.form(form);
        }
        let transport = |e: reqwest::Error| SnapshotError::Transport(e.without_url().to_string());
        let response = request.send().await.map_err(transport)?;
        let status = response.status();
        let bytes = bounded_body(response, MAX_RESPONSE).await?;
        let body: Option<Value> = serde_json::from_slice(&bytes).ok();
        if status == 401 || status == 403 {
            return Err(SnapshotError::Auth {
                status: status.as_u16(),
            });
        }
        if !status.is_success() {
            let message = body
                .as_ref()
                .and_then(|b| b.get("message"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| status.canonical_reason().map(str::to_owned))
                .unwrap_or_default();
            return Err(SnapshotError::Api {
                status: status.as_u16(),
                message: bounded(&message),
            });
        }
        body.and_then(|mut b| b.get_mut("data").map(Value::take))
            .ok_or_else(|| SnapshotError::InvalidResponse("no `data` in the answer".into()))
    }
}

/// The UPID a task-starting call answers.
fn upid(data: Value) -> Result<String, SnapshotError> {
    match data.as_str() {
        Some(upid) if upid.starts_with("UPID:") && upid.len() <= MAX_UPID => Ok(upid.to_owned()),
        _ => Err(SnapshotError::InvalidResponse(
            "expected a task UPID".into(),
        )),
    }
}

/// Reads a token secret file: the secret alone, surrounding whitespace
/// ignored. Errors never quote the content.
pub async fn read_secret(path: &Path) -> Result<Secret, SnapshotError> {
    let fail = |reason: String| {
        SnapshotError::Config(format!("token secret file {}: {reason}", path.display()))
    };
    let text = tokio::fs::read_to_string(path)
        .await
        .map_err(|e| fail(e.to_string()))?;
    let secret = text.trim();
    if secret.is_empty() {
        return Err(fail("the file is empty".into()));
    }
    Ok(Secret::new(secret))
}

/// [`Snapshotter`] over Proxmox VE: servers mapped to VMs and containers
/// in `server_proxmox_vms`, snapshots recorded in `proxmox_snapshots`.
#[derive(Clone)]
pub struct ProxmoxSnapshotter {
    pool: PgPool,
    clusters: HashMap<String, ProxmoxClient>,
    /// Whom each cluster serves; a cluster missing here serves everyone.
    owners: HashMap<String, Owner>,
    /// Snapshots kept per guest, at least 1.
    keep: usize,
}

/// Mappings one [`ProxmoxSnapshotter::check_due`] pass checks at most.
const CHECKS_PER_PASS: i64 = 50;

impl ProxmoxSnapshotter {
    /// With no cluster, every server is [`super::Unsupported::Disabled`].
    pub fn new(pool: PgPool, clusters: HashMap<String, ProxmoxClient>, keep: usize) -> Self {
        let owners = clusters
            .keys()
            .map(|name| (name.clone(), Owner::Everyone))
            .collect();
        Self {
            pool,
            clusters,
            owners,
            keep: keep.max(1),
        }
    }

    /// The same, `owners` saying whom each cluster serves.
    pub fn with_owners(mut self, owners: HashMap<String, Owner>) -> Self {
        for (name, owner) in owners {
            if self.clusters.contains_key(&name) {
                self.owners.insert(name, owner);
            }
        }
        self
    }

    pub(super) fn clients(&self) -> impl Iterator<Item = (&String, &ProxmoxClient)> {
        self.clusters.iter()
    }

    pub(super) fn owners(&self) -> &HashMap<String, Owner> {
        &self.owners
    }

    pub(super) fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Builds a client per configured cluster, none when disabled.
    pub async fn from_config(pool: PgPool, config: &ProxmoxConfig) -> Result<Self, SnapshotError> {
        let mut clusters = HashMap::new();
        let mut owners = HashMap::new();
        if config.enabled {
            let options = ProxmoxOptions::from_config(config);
            for cluster in &config.clusters {
                let client = ProxmoxClient::from_config(cluster, options.clone()).await?;
                clusters.insert(cluster.name.clone(), client);
                owners.insert(cluster.name.clone(), Owner::from_config(cluster));
            }
        }
        Ok(Self::new(pool, clusters, config.keep_snapshots as usize).with_owners(owners))
    }

    /// The guest to snapshot, when [`Snapshotter::support`] allows it.
    async fn vm(&self, server: Uuid) -> Result<(VmRef, &ProxmoxClient), SnapshotError> {
        match self.support(server).await? {
            Support::Available(vm) => {
                let client = &self.clusters[&vm.cluster];
                Ok((vm, client))
            }
            Support::Unavailable(reason) => Err(SnapshotError::Unsupported(reason)),
        }
    }

    /// The guest to list or roll back, even when Proxmox no longer takes
    /// new snapshots of it: those already taken may still be there.
    async fn mapped(&self, server: Uuid) -> Result<(VmRef, &ProxmoxClient), SnapshotError> {
        match self.support(server).await? {
            Support::Available(vm) => Ok((vm.clone(), &self.clusters[&vm.cluster])),
            Support::Unavailable(super::Unsupported::CannotSnapshot(_)) => {
                let vm = store::mapping(&self.pool, server)
                    .await?
                    .ok_or(SnapshotError::Unsupported(super::Unsupported::NotMapped))?
                    .vm;
                let client = self
                    .clusters
                    .get(&vm.cluster)
                    .ok_or(SnapshotError::Unsupported(
                        super::Unsupported::UnknownCluster,
                    ))?;
                Ok((vm, client))
            }
            Support::Unavailable(reason) => Err(SnapshotError::Unsupported(reason)),
        }
    }

    /// Names of the configured clusters.
    pub fn clusters(&self) -> Vec<String> {
        self.clusters.keys().cloned().collect()
    }

    /// Asks Proxmox whether `vm`, `server`'s guest, can be snapshotted and
    /// what a snapshot leaves out, and records the answer.
    pub async fn check(&self, server: Uuid, vm: &VmRef) -> Result<Check, SnapshotError> {
        let client = self
            .clusters
            .get(&vm.cluster)
            .ok_or(SnapshotError::Unsupported(
                super::Unsupported::UnknownCluster,
            ))?;
        let can = client.can_snapshot(vm).await?;
        let config = client.guest_config(vm).await?;
        // Only to name the storage at fault; the token may not see it.
        let types = if can {
            HashMap::new()
        } else {
            client.storage_types(&vm.node).await.unwrap_or_default()
        };
        let found = check::explain(vm.kind, can, &config, &types);
        store::record_check(
            &self.pool,
            server,
            vm,
            found.cannot_snapshot.as_deref(),
            found.left_out.as_deref(),
        )
        .await?;
        Ok(found)
    }

    /// Checks the mappings not checked for `every`, a bounded number at a
    /// time. A guest Proxmox cannot be asked about keeps its last answer
    /// and is asked again at the next pass.
    pub async fn check_due(&self, every: Duration) -> Result<usize, sqlx::Error> {
        let due = store::due_checks(&self.pool, &self.clusters(), every, CHECKS_PER_PASS).await?;
        let mut checked = 0;
        for (server, vm) in due {
            match self.check(server, &vm).await {
                Ok(found) => {
                    checked += 1;
                    if let Some(why) = &found.cannot_snapshot {
                        tracing::info!(cluster = %vm.cluster, vmid = vm.vmid, %why, "Proxmox cannot snapshot a mapped guest");
                    }
                }
                Err(SnapshotError::Database(e)) => return Err(e),
                Err(error) => {
                    tracing::warn!(cluster = %vm.cluster, vmid = vm.vmid, %error, "cannot check a Proxmox guest")
                }
            }
        }
        Ok(checked)
    }

    async fn audit(&self, action: &str, server: Uuid, details: Value) -> Result<(), sqlx::Error> {
        audit::record(
            &self.pool,
            Event {
                actor_kind: "system",
                actor_id: "remediation",
                action,
                target: Some(("server", &server.to_string())),
                details,
            },
        )
        .await
    }

    /// Takes snapshot `name` of `vm`, or adopts it when a task that
    /// outlived its timeout took it with this `description`.
    async fn create(
        &self,
        vm: &VmRef,
        client: &ProxmoxClient,
        name: &SnapshotName,
        description: &str,
    ) -> Result<(), SnapshotError> {
        let existing = client.list_snapshots(vm).await?;
        match existing.iter().find(|s| s.name == name.as_str()) {
            Some(s) if s.description.trim() == description => Ok(()),
            Some(_) => Err(SnapshotError::NameTaken(name.to_string())),
            None => {
                let upid = client
                    .create_snapshot(vm, name.as_str(), description)
                    .await?;
                client.wait_task(&vm.node, &upid).await
            }
        }
    }

    /// When `vm` is on another node than its mapping says, moves the
    /// mapping there and returns the guest at its node.
    async fn relocate(
        &self,
        server: Uuid,
        vm: &VmRef,
        client: &ProxmoxClient,
    ) -> Result<Option<VmRef>, SnapshotError> {
        let Ok(resources) = client.resources().await else {
            return Ok(None);
        };
        let Some(found) = resources
            .into_iter()
            .find(|r| r.vmid == vm.vmid && r.kind == vm.kind.as_str() && r.node != vm.node)
        else {
            return Ok(None);
        };
        let moved = VmRef {
            node: found.node,
            ..vm.clone()
        };
        if moved.check().is_err() {
            return Ok(None);
        }
        store::move_node(&self.pool, server, vm, &moved.node).await?;
        self.audit(
            "server.proxmox.move",
            server,
            json!({ "cluster": vm.cluster, "vmid": vm.vmid, "from": vm.node, "to": moved.node }),
        )
        .await?;
        tracing::info!(cluster = %vm.cluster, vmid = vm.vmid, from = %vm.node, to = %moved.node, "followed a Proxmox guest to its new node");
        Ok(Some(moved))
    }

    /// Deletes MonitorFlow's snapshots of `vm` beyond the newest `keep`.
    /// One already gone from Proxmox is only marked deleted.
    async fn retain(
        &self,
        server: Uuid,
        vm: &VmRef,
        client: &ProxmoxClient,
    ) -> Result<(), SnapshotError> {
        let live = store::live(&self.pool, vm).await?;
        let old = store::beyond_retention(&live, self.keep);
        if old.is_empty() {
            return Ok(());
        }
        let present: HashSet<String> = client
            .list_snapshots(vm)
            .await?
            .into_iter()
            .map(|s| s.name)
            .collect();
        for name in old {
            // Recorded names always parse; checked again before deleting.
            if SnapshotName::parse(name).is_none() {
                continue;
            }
            if present.contains(name) {
                let upid = client.delete_snapshot(vm, name).await?;
                client.wait_task(&vm.node, &upid).await?;
            }
            store::mark_deleted(&self.pool, vm, name).await?;
            self.audit(
                "proxmox.snapshot.delete",
                server,
                json!({ "cluster": vm.cluster, "node": vm.node, "vmid": vm.vmid, "kind": vm.kind,
                        "name": name, "present": present.contains(name) }),
            )
            .await?;
            tracing::info!(cluster = %vm.cluster, vmid = vm.vmid, %name, "deleted old snapshot");
        }
        Ok(())
    }
}

#[async_trait]
impl Snapshotter for ProxmoxSnapshotter {
    async fn support(&self, server: Uuid) -> Result<Support, SnapshotError> {
        let enabled = !self.clusters.is_empty();
        // Only the clusters that serve the server's customer and site.
        let names = match store::owner_of(&self.pool, server).await? {
            Some((customer, site)) => super::discovery::serving(&self.owners, customer, site),
            None => Vec::new(),
        };
        let mapping = store::mapping(&self.pool, server).await?;
        Ok(Support::of(enabled, &names, mapping))
    }

    async fn take(
        &self,
        server: Uuid,
        request: SnapshotRequest,
    ) -> Result<Snapshot, SnapshotError> {
        let (mut vm, client) = self.vm(server).await?;
        let name = request.name();
        let description = request.description();
        let ours = |created_at| Snapshot {
            name: name.to_string(),
            description: description.clone(),
            created_at: Some(created_at),
            managed: true,
        };
        if let Some(at) = store::recorded(&self.pool, &vm, name.as_str()).await? {
            return Ok(ours(at));
        }
        let mut created = self.create(&vm, client, &name, &description).await;
        // Migrated since the last discovery pass: follow it and try again.
        if let Err(SnapshotError::Api { .. }) = created {
            if let Some(moved) = self.relocate(server, &vm, client).await? {
                vm = moved;
                created = self.create(&vm, client, &name, &description).await;
            }
        }
        if let Err(error) = created {
            // Storage changed, a bind mount added: the next pass asks
            // Proxmox again, so the interface says so before the next change.
            if matches!(
                error,
                SnapshotError::TaskFailed(_) | SnapshotError::Api { .. }
            ) {
                store::check_soon(&self.pool, server).await?;
            }
            return Err(error);
        }
        let at = store::record(&self.pool, &vm, server, name.as_str()).await?;
        self.audit(
            "proxmox.snapshot.create",
            server,
            json!({ "cluster": vm.cluster, "node": vm.node, "vmid": vm.vmid, "kind": vm.kind,
                    "name": name, "incident": request.incident, "step": request.step }),
        )
        .await?;
        tracing::info!(cluster = %vm.cluster, vmid = vm.vmid, %name, "took snapshot before a change");
        // Retention never fails the snapshot just taken.
        if let Err(error) = self.retain(server, &vm, client).await {
            tracing::warn!(cluster = %vm.cluster, vmid = vm.vmid, %error, "snapshot retention failed");
        }
        Ok(ours(at))
    }

    async fn list(&self, server: Uuid) -> Result<Vec<Snapshot>, SnapshotError> {
        let (vm, client) = self.mapped(server).await?;
        let managed: HashSet<String> = store::live(&self.pool, &vm).await?.into_iter().collect();
        let mut list: Vec<Snapshot> = client
            .list_snapshots(&vm)
            .await?
            .into_iter()
            .map(|s| Snapshot {
                managed: managed.contains(&s.name),
                created_at: s
                    .snaptime
                    .and_then(|t| DateTime::<Utc>::from_timestamp(t, 0)),
                description: s.description.trim().to_owned(),
                name: s.name,
            })
            .collect();
        list.sort_by_key(|s| s.created_at);
        Ok(list)
    }

    async fn rollback(&self, server: Uuid, name: &SnapshotName) -> Result<(), SnapshotError> {
        let (mut vm, client) = self.mapped(server).await?;
        if store::recorded(&self.pool, &vm, name.as_str())
            .await?
            .is_none()
        {
            return Err(SnapshotError::UnknownSnapshot(name.to_string()));
        }
        let upid = match client.rollback_snapshot(&vm, name.as_str()).await {
            Err(SnapshotError::Api { .. }) => match self.relocate(server, &vm, client).await? {
                Some(moved) => {
                    vm = moved;
                    client.rollback_snapshot(&vm, name.as_str()).await?
                }
                None => client.rollback_snapshot(&vm, name.as_str()).await?,
            },
            other => other?,
        };
        client.wait_task(&vm.node, &upid).await?;
        self.audit(
            "proxmox.snapshot.rollback",
            server,
            json!({ "cluster": vm.cluster, "node": vm.node, "vmid": vm.vmid, "kind": vm.kind,
                    "name": name }),
        )
        .await?;
        tracing::warn!(cluster = %vm.cluster, vmid = vm.vmid, %name, "rolled a server back to a snapshot");
        Ok(())
    }
}

/// The body of `response`, refused once longer than `max` bytes.
async fn bounded_body(
    mut response: reqwest::Response,
    max: usize,
) -> Result<Vec<u8>, SnapshotError> {
    let transport = |e: reqwest::Error| SnapshotError::Transport(e.without_url().to_string());
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(transport)? {
        if bytes.len() + chunk.len() > max {
            return Err(SnapshotError::Transport(format!(
                "the answer is longer than {} MiB",
                max >> 20
            )));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod body_tests {
    use super::*;

    #[tokio::test]
    async fn answers_longer_than_the_bound_are_refused() {
        let answer = |n: usize| reqwest::Response::from(axum::http::Response::new(vec![b'x'; n]));
        assert_eq!(bounded_body(answer(10), 10).await.unwrap().len(), 10);
        assert!(matches!(
            bounded_body(answer(11), 10).await,
            Err(SnapshotError::Transport(_))
        ));
    }
}
