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

use serde::de::DeserializeOwned;
use serde::Deserialize;

use crate::backup::{Job, Outcome, Run};
use crate::{Failure, Reason};

/// How far apart a backup task's start and its snapshot's time may be:
/// the client sets the snapshot's time, by its own clock.
const SAME_RUN_S: i64 = 300;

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
