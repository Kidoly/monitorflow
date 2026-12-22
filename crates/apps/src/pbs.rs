//! `pbs`: the backup jobs of a Proxmox Backup Server (ADR-0242), read from
//! its REST API with a read-only API token, from a probe.
//!
//! A collection lists the datastores and their namespaces, the snapshots
//! of each, the backup tasks of the last week, and the sync and verify
//! jobs. Each backup group (`vm/100`, `host/web-1`) is a job named
//! `store/vm/100` (`store/namespace/vm/100` in a namespace): its last
//! success is its newest snapshot, with the duration of the task that
//! made it and the snapshot's size, and its last run the newest backup
//! task, which may have failed and left no snapshot. A newest snapshot
//! whose verification failed is a failed run too: the backup exists but
//! cannot be trusted. Each sync and verify job is a job of its own,
//! `sync/<id>` and `verify/<id>`, from its last run.

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use monitorflow_common::tls::trust::{self, Trust, Verifier};
use monitorflow_sensors::port::{parse_host, Host};
use monitorflow_sensors::{BuildError, Sample, Sensor, SensorError};
use serde::de::DeserializeOwned;
use serde::Deserialize;

use crate::backup::{Job, Outcome, Run};
use crate::{check_place, down, within, Failure, Params, Place, Reason};

/// How far apart a backup task's start and its snapshot's time may be:
/// the client sets the snapshot's time, by its own clock.
const SAME_RUN_S: i64 = 300;

pub const DEFAULT_PORT: u16 = 8007;
/// The token's full ID, `user@realm!name`.
pub const TOKEN_ID_PARAM: &str = "token_id";
/// The token's secret: sealed by the server.
pub const TOKEN_PARAM: &str = "token";
pub const FINGERPRINT_PARAM: &str = "fingerprint";
/// The token the guide makes.
pub const DEFAULT_TOKEN_ID: &str = "monitorflow@pbs!monitorflow";

/// Longest token ID or secret.
const MAX_TOKEN: usize = 256;
/// Most bytes of answers in one collection.
const BUDGET: usize = 32 << 20;
/// Most namespaces read in one datastore.
const MAX_NAMESPACES: usize = 100;
/// Backup tasks read: the last week's, newest first, at most so many.
const TASKS: &str = "1000";
const WEEK_S: i64 = 7 * 86_400;

/// The `data` of an answer of the API.
pub fn data<T: DeserializeOwned>(json: &[u8]) -> Result<T, Failure> {
    #[derive(Deserialize)]
    struct Answer<T> {
        data: T,
    }
    serde_json::from_slice::<Answer<T>>(json)
        .map(|a| a.data)
        .map_err(|e| {
            Failure::new(
                Reason::Protocol,
                format!("Proxmox Backup Server's answer is not what it should be: {e}"),
            )
        })
}

/// A datastore of `GET /admin/datastore`.
#[derive(Debug, Clone, Deserialize)]
pub struct Datastore {
    pub store: String,
    /// `notmounted` for a removable datastore that is not plugged in.
    #[serde(rename = "mount-status", default)]
    pub mount_status: Option<String>,
}

/// A namespace of `GET /admin/datastore/{store}/namespace`: `""` for the
/// datastore's root.
#[derive(Debug, Clone, Deserialize)]
pub struct Namespace {
    pub ns: String,
}

/// A snapshot of `GET /admin/datastore/{store}/snapshots`.
#[derive(Debug, Clone, Deserialize)]
pub struct Snapshot {
    #[serde(rename = "backup-type")]
    pub kind: String,
    #[serde(rename = "backup-id")]
    pub id: String,
    /// When the backup started, in Unix seconds.
    #[serde(rename = "backup-time")]
    pub time: i64,
    /// What its archives hold, in bytes.
    #[serde(default)]
    pub size: Option<f64>,
    #[serde(default)]
    pub verification: Option<Verification>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Verification {
    /// `ok` or `failed`.
    pub state: String,
}

/// A task of `GET /nodes/localhost/tasks`.
#[derive(Debug, Clone, Deserialize)]
pub struct Task {
    /// For a backup, `store:type/id`, without the namespace.
    #[serde(default)]
    pub worker_id: Option<String>,
    pub starttime: i64,
    /// Absent while it runs.
    #[serde(default)]
    pub endtime: Option<i64>,
    /// `OK`, `WARNINGS: n`, or the error.
    #[serde(default)]
    pub status: Option<String>,
}

/// A sync or verify job of `GET /admin/sync` or `GET /admin/verify`.
#[derive(Debug, Clone, Deserialize)]
pub struct Scheduled {
    pub id: String,
    pub store: String,
    /// `OK`, `WARNINGS: n`, or the error; absent before its first run.
    #[serde(rename = "last-run-state", default)]
    pub state: Option<String>,
    #[serde(rename = "last-run-endtime", default)]
    pub ended: Option<i64>,
    /// The last run's task, whose ID holds when it started.
    #[serde(rename = "last-run-upid", default)]
    pub upid: Option<String>,
}

/// How a task ended, from its status.
fn outcome(status: &str) -> Outcome {
    if status == "OK" {
        Outcome::Succeeded
    } else if status.starts_with("WARNINGS") {
        Outcome::Warning
    } else {
        Outcome::Failed
    }
}

/// When a task started, from its ID: `UPID:node:pid:pstart:task:START:...`,
/// the start in hexadecimal.
pub fn upid_start(upid: &str) -> Option<i64> {
    let start = upid.strip_prefix("UPID:")?.split(':').nth(4)?;
    i64::from_str_radix(start, 16).ok()
}

/// A finished task as a run.
fn task_run(task: &Task, written: Option<f64>) -> Option<Run> {
    let ended = task.endtime?;
    let status = task.status.as_deref()?;
    let outcome = outcome(status);
    Some(Run {
        outcome,
        ended: ended as f64,
        duration_seconds: Some((ended - task.starttime).max(0) as f64),
        written_bytes: written.filter(|_| outcome.succeeded()),
        message: (outcome != Outcome::Succeeded).then(|| status.to_owned()),
    })
}

/// One datastore's namespace, with its snapshots.
#[derive(Debug, Clone)]
pub struct Listed {
    pub store: String,
    pub ns: String,
    pub snapshots: Vec<Snapshot>,
}

/// The backup groups of every datastore and namespace listed, each with
/// the newest of `tasks` that ran it.
pub fn group_jobs(listed: &[Listed], tasks: &[Task]) -> Vec<Job> {
    // Tasks name a group without its namespace: a group found in two
    // namespaces of a datastore cannot be told apart in them.
    let mut seen = BTreeMap::<(&str, &str, &str), usize>::new();
    for part in listed {
        let groups: BTreeSet<_> = part
            .snapshots
            .iter()
            .map(|s| (s.kind.as_str(), s.id.as_str()))
            .collect();
        for (kind, id) in groups {
            *seen.entry((part.store.as_str(), kind, id)).or_default() += 1;
        }
    }
    let mut jobs = Vec::new();
    for part in listed {
        let mut newest = BTreeMap::<(&str, &str), &Snapshot>::new();
        for snapshot in &part.snapshots {
            let key = (snapshot.kind.as_str(), snapshot.id.as_str());
            if newest.get(&key).is_none_or(|s| s.time < snapshot.time) {
                newest.insert(key, snapshot);
            }
        }
        for ((kind, id), snapshot) in newest {
            let worker = format!("{}:{kind}/{id}", part.store);
            let mut runs: Vec<&Task> = if seen[&(part.store.as_str(), kind, id)] > 1 {
                Vec::new()
            } else {
                tasks
                    .iter()
                    .filter(|t| t.worker_id.as_deref() == Some(worker.as_str()))
                    .filter(|t| t.endtime.is_some())
                    .collect()
            };
            runs.sort_by_key(|t| std::cmp::Reverse(t.starttime));
            jobs.push(group_job(part, snapshot, &runs));
        }
    }
    jobs
}

/// The job of a group whose newest snapshot is `snapshot`, from its
/// finished backup tasks `runs`, newest first.
fn group_job(part: &Listed, snapshot: &Snapshot, runs: &[&Task]) -> Job {
    let name = if part.ns.is_empty() {
        format!("{}/{}/{}", part.store, snapshot.kind, snapshot.id)
    } else {
        format!(
            "{}/{}/{}/{}",
            part.store, part.ns, snapshot.kind, snapshot.id
        )
    };
    let mut labels = vec![("datastore", part.store.clone()), ("type", "backup".into())];
    if !part.ns.is_empty() {
        labels.push(("namespace", part.ns.clone()));
    }
    // The newest task that succeeded made the snapshot: it gives when the
    // run ended and how long it took; without it (a snapshot older than
    // the tasks read, or copied by a sync job), the snapshot's own time.
    let made = runs
        .iter()
        .find(|t| t.status.as_deref().is_some_and(|s| outcome(s).succeeded()))
        .filter(|t| (t.starttime - snapshot.time).abs() <= SAME_RUN_S)
        .and_then(|t| task_run(t, snapshot.size));
    let success = made.unwrap_or(Run {
        outcome: Outcome::Succeeded,
        ended: snapshot.time as f64,
        duration_seconds: None,
        written_bytes: snapshot.size,
        message: None,
    });
    // A newer run that failed left no snapshot.
    let failed_after = runs
        .first()
        .filter(|t| t.starttime > snapshot.time - SAME_RUN_S)
        .and_then(|t| task_run(t, None))
        .filter(|run| !run.outcome.succeeded());
    let unverified = snapshot
        .verification
        .as_ref()
        .filter(|v| v.state == "failed")
        .map(|_| Run {
            outcome: Outcome::Failed,
            message: Some("its last backup failed its verification".into()),
            ..success.clone()
        });
    Job {
        name,
        labels,
        last: failed_after
            .or(unverified)
            .or_else(|| Some(success.clone())),
        last_success: Some(success),
    }
}

/// The sync or verify jobs (`kind` `sync` or `verify`), from their last
/// run.
pub fn scheduled_jobs(kind: &'static str, jobs: &[Scheduled]) -> Vec<Job> {
    jobs.iter()
        .map(|job| {
            let last = match (&job.state, job.ended) {
                (Some(state), Some(ended)) => {
                    let started = job.upid.as_deref().and_then(upid_start);
                    let outcome = outcome(state);
                    Some(Run {
                        outcome,
                        ended: ended as f64,
                        duration_seconds: started.map(|s| (ended - s).max(0) as f64),
                        written_bytes: None,
                        message: (outcome != Outcome::Succeeded).then(|| state.clone()),
                    })
                }
                _ => None,
            };
            Job {
                name: format!("{kind}/{}", job.id),
                labels: vec![("datastore", job.store.clone()), ("type", kind.into())],
                last_success: last.clone().filter(|run| run.outcome.succeeded()),
                last,
            }
        })
        .collect()
}

pub struct Pbs {
    base: String,
    /// `PBSAPIToken=id:secret`, marked sensitive.
    authorization: reqwest::header::HeaderValue,
    token: String,
    http: reqwest::Client,
    verifier: Arc<Verifier>,
}

impl std::fmt::Debug for Pbs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pbs")
            .field("base", &self.base)
            .field("token", &"set")
            .finish()
    }
}

/// Whether `id` is a token's full ID: `user@realm!name`, visible
/// characters without `:`, which ends the ID in the header.
fn token_id_ok(id: &str) -> bool {
    let Some((user, name)) = id.split_once('!') else {
        return false;
    };
    id.len() <= MAX_TOKEN
        && user
            .split_once('@')
            .is_some_and(|(u, realm)| !u.is_empty() && !realm.is_empty())
        && !name.is_empty()
        && id.bytes().all(|b| b.is_ascii_graphic() && b != b':')
}

impl Pbs {
    pub(crate) fn from_params(p: &mut Params<'_>, place: Place<'_>) -> Result<Self, BuildError> {
        if matches!(place, Place::Agent(_)) {
            return Err(p.refused(
                "a Proxmox Backup Server is checked through its API from the central server or a relay, not by an agent",
            ));
        }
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
        let id = p
            .get(TOKEN_ID_PARAM)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_TOKEN_ID);
        if !token_id_ok(id) {
            return Err(p.bad(
                TOKEN_ID_PARAM,
                "must be a token's full ID, like monitorflow@pbs!monitorflow",
            ));
        }
        let id = id.to_owned();
        let token = p
            .get_raw(TOKEN_PARAM)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                p.bad(
                    TOKEN_PARAM,
                    "is required: the API answers nothing without it",
                )
            })?
            .to_owned();
        if token.len() > MAX_TOKEN || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(p.bad(
                TOKEN_PARAM,
                "must be at most 256 visible characters, without spaces",
            ));
        }
        let fingerprint = match p.get(FINGERPRINT_PARAM).filter(|s| !s.is_empty()) {
            None => None,
            Some(text) => Some(trust::parse_fingerprint(text).ok_or_else(|| {
                p.bad(
                    FINGERPRINT_PARAM,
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
        // The machine's roots and the name, or the pinned certificate,
        // checked during the handshake: the token never reaches another.
        let verifier = Verifier::new(crate::roots(), Trust::Verify(fingerprint))
            .map_err(|e| p.refused(format!("cannot prepare its TLS client: {e}")))?;
        let config = verifier
            .config()
            .map_err(|e| p.refused(format!("cannot prepare its TLS client: {e}")))?;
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
            // Nothing is kept between collections (ADR-0183).
            .pool_max_idle_per_host(0)
            .connect_timeout(Duration::from_secs(10))
            .https_only(true)
            .build()
            .map_err(|e| p.refused(format!("cannot prepare its HTTP client: {e}")))?;
        let mut authorization =
            reqwest::header::HeaderValue::from_str(&format!("PBSAPIToken={id}:{token}"))
                .map_err(|_| p.bad(TOKEN_PARAM, "must be visible characters"))?;
        authorization.set_sensitive(true);
        Ok(Self {
            base,
            authorization,
            token,
            http,
            verifier,
        })
    }

    /// `text` without the token, should an error ever quote it.
    fn scrub(&self, text: &str) -> String {
        text.replace(&self.token, "***")
    }

    /// The `data` of `GET path`, within what is left of `budget`.
    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        budget: &mut usize,
    ) -> Result<T, Failure> {
        let mut response = self
            .http
            .get(format!("{}{path}", self.base))
            .query(query)
            .header(reqwest::header::AUTHORIZATION, self.authorization.clone())
            .send()
            .await
            .map_err(|e| self.failure(e))?;
        let status = response.status().as_u16();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| self.failure(e))? {
            if chunk.len() > *budget {
                return Err(Failure::new(
                    Reason::Protocol,
                    "the server's answers exceed 32 MiB in one collection",
                ));
            }
            *budget -= chunk.len();
            body.extend_from_slice(&chunk);
        }
        // An error is a line of text: `authentication failed`, `no such
        // datastore 'x'`.
        let said = || {
            let text = String::from_utf8_lossy(&body);
            let line = text.lines().next().unwrap_or_default().trim();
            line.chars().take(200).collect::<String>()
        };
        match status {
            200 => data(&body),
            401 => Err(Failure::new(
                Reason::Login,
                format!("the server refused the token (401: {}): check its ID and secret, or whether it was removed or expired", said()),
            )),
            403 => Err(Failure::new(
                Reason::Permission,
                format!("the token may not read {path} (403: {}): give it the Audit role on /", said()),
            )),
            status => Err(Failure::new(
                Reason::Protocol,
                format!("the server answered {status} to {path}: {}", said()),
            )),
        }
    }

    /// Why a request got no answer; for a refused certificate, what it is
    /// now, as the handshake saw it.
    fn failure(&self, error: reqwest::Error) -> Failure {
        let failure = crate::jmx::failure(error);
        match self.verifier.failure() {
            Some(text) if failure.reason == Reason::Tls => Failure::new(Reason::Tls, text),
            _ => failure,
        }
    }

    async fn read(&self) -> Result<Vec<Sample>, Failure> {
        let started = Instant::now();
        let mut budget = BUDGET;
        #[derive(Deserialize)]
        struct Version {
            version: String,
            #[serde(default)]
            release: Option<String>,
        }
        let version: Version = self.get("/version", &[], &mut budget).await?;
        let stores: Vec<Datastore> = self.get("/admin/datastore", &[], &mut budget).await?;
        let mut listed = Vec::new();
        for store in stores
            .iter()
            .filter(|s| s.mount_status.as_deref() != Some("notmounted"))
        {
            let path = format!("/admin/datastore/{}", store.store);
            let namespaces: Vec<Namespace> = self
                .get(&format!("{path}/namespace"), &[], &mut budget)
                .await?;
            for ns in namespaces.into_iter().take(MAX_NAMESPACES) {
                let snapshots = self
                    .get(
                        &format!("{path}/snapshots"),
                        &[("ns", ns.ns.as_str())],
                        &mut budget,
                    )
                    .await?;
                listed.push(Listed {
                    store: store.store.clone(),
                    ns: ns.ns,
                    snapshots,
                });
            }
        }
        let now = unix_now();
        let since = (now as i64 - WEEK_S).to_string();
        let tasks: Vec<Task> = self
            .get(
                "/nodes/localhost/tasks",
                &[
                    ("typefilter", "backup"),
                    ("since", &since),
                    ("limit", TASKS),
                ],
                &mut budget,
            )
            .await?;
        let sync: Vec<Scheduled> = self.get("/admin/sync", &[], &mut budget).await?;
        let verify: Vec<Scheduled> = self.get("/admin/verify", &[], &mut budget).await?;
        let response = started.elapsed().as_secs_f64();
        let mut jobs = group_jobs(&listed, &tasks);
        jobs.extend(scheduled_jobs("sync", &sync));
        jobs.extend(scheduled_jobs("verify", &verify));
        let shown = match version.release {
            Some(release) => format!("{}.{release}", version.version),
            None => version.version,
        };
        let mut samples = vec![
            Sample::metric("up", 1.0).with_label("version", crate::label(&shown, 64)),
            Sample::metric("response_seconds", response),
        ];
        samples.extend(crate::backup::samples(&jobs, now));
        Ok(samples)
    }
}

fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

#[async_trait::async_trait]
impl Sensor for Pbs {
    async fn collect(&self, deadline: tokio::time::Instant) -> Result<Vec<Sample>, SensorError> {
        match within(deadline, self.read()).await {
            Ok(samples) => Ok(samples),
            Err(failure) => {
                let failure = Failure::new(failure.reason, self.scrub(&failure.error));
                Ok(vec![down(None, &failure)])
            }
        }
    }
}
