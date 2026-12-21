//! `veeam`: the jobs of a Veeam Backup & Replication server (ADR-0242),
//! read from its REST API with a read-only account.
//!
//! A collection signs in (`POST /api/oauth2/token`), lists the jobs'
//! states (`GET /api/v1/jobs/states`) and the sessions of the last eight
//! days (`GET /api/v1/sessions`), then reads the size each job's last
//! successful session transferred (`GET /api/v1/sessions/{id}`), and
//! signs out. Each job is a backup job named as Veeam shows it: its last
//! run is its newest finished session, its last success the newest that
//! succeeded, with or without warnings. A job whose sessions are older
//! than the sessions read falls back on its state: the result and start
//! of its last run, without duration nor size.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::backup::{Job, Outcome, Run};
use crate::{Failure, Reason};

/// One page of a list, as every list of the API answers.
#[derive(Debug, Deserialize)]
pub struct Page<T> {
    #[serde(default = "Vec::new")]
    pub data: Vec<T>,
    #[serde(default)]
    pub pagination: Option<Pagination>,
}

#[derive(Debug, Deserialize)]
pub struct Pagination {
    #[serde(default)]
    pub total: Option<u64>,
}

/// A job, with the result of its last session.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobState {
    pub id: String,
    pub name: String,
    /// `Backup`, `BackupCopy`, `LinuxAgentBackup`...
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    /// When its last session started.
    #[serde(default)]
    pub last_run: Option<String>,
    /// `None` (never ran), `Success`, `Warning` or `Failed`.
    #[serde(default)]
    pub last_result: Option<String>,
    #[serde(default)]
    pub repository_name: Option<String>,
}

/// A session: one run of a job, or of something else.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    #[serde(default)]
    pub job_id: Option<String>,
    /// `Stopped` once finished.
    #[serde(default)]
    pub state: Option<String>,
    pub creation_time: String,
    #[serde(default)]
    pub end_time: Option<String>,
    #[serde(default)]
    pub result: Option<SessionResult>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SessionResult {
    /// `None` while it runs, then `Success`, `Warning` or `Failed`.
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

/// One session read alone: what it read and transferred.
#[derive(Debug, Deserialize)]
pub struct SessionDetail {
    #[serde(default)]
    pub progress: Option<Progress>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    #[serde(default)]
    pub transferred_size: Option<f64>,
}

/// Reads one of the API's answers.
pub fn read<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, Failure> {
    serde_json::from_slice(body).map_err(|e| {
        Failure::new(
            Reason::Protocol,
            format!("Veeam's answer is not what it should be: {e}"),
        )
    })
}

/// How a run ended, from Veeam's result; `None` for a session not
/// finished, or a job that never ran.
pub fn outcome(result: Option<&str>) -> Option<Outcome> {
    match result? {
        "Success" => Some(Outcome::Succeeded),
        "Warning" => Some(Outcome::Warning),
        "Failed" => Some(Outcome::Failed),
        _ => None,
    }
}

/// An ISO 8601 time of the API, in Unix milliseconds.
fn millis(text: &str) -> Result<i64, Failure> {
    text.parse::<monitorflow_common::time::Timestamp>()
        .map(|t| t.as_millisecond())
        .map_err(|e| Failure::new(Reason::Protocol, format!("Veeam's time `{text}`: {e}")))
}

/// An ISO 8601 time of the API, in Unix seconds.
pub fn seconds(text: &str) -> Result<f64, Failure> {
    millis(text).map(|ms| ms as f64 / 1000.0)
}

/// A finished session as a run; `None` while it runs.
fn session_run(session: &Session) -> Result<Option<Run>, Failure> {
    let result = session.result.as_ref();
    let Some(outcome) = outcome(result.and_then(|r| r.result.as_deref())) else {
        return Ok(None);
    };
    if session.state.as_deref().is_some_and(|s| s != "Stopped") {
        return Ok(None);
    }
    let Some(end) = session.end_time.as_deref() else {
        return Ok(None);
    };
    let (ended, started) = (millis(end)?, millis(&session.creation_time)?);
    let message = result
        .and_then(|r| r.message.as_deref())
        .map(str::trim)
        .filter(|m| !m.is_empty() && outcome != Outcome::Succeeded)
        .map(str::to_owned);
    Ok(Some(Run {
        outcome,
        ended: ended as f64 / 1000.0,
        duration_seconds: (ended >= started).then(|| (ended - started) as f64 / 1000.0),
        written_bytes: None,
        message,
    }))
}

/// The newest finished session of each job, and the newest successful
/// one: `(last, last_success)` with the session's ID, by job ID.
pub type Runs = BTreeMap<String, (Option<(String, Run)>, Option<(String, Run)>)>;

/// The runs of each job among `sessions`, in any order.
pub fn runs(sessions: &[Session]) -> Result<Runs, Failure> {
    let mut out = Runs::new();
    for session in sessions {
        let Some(job) = session.job_id.as_deref().filter(|j| !j.is_empty()) else {
            continue;
        };
        let Some(run) = session_run(session)? else {
            continue;
        };
        let entry = out.entry(job.to_owned()).or_default();
        let newer =
            |kept: &Option<(String, Run)>| kept.as_ref().is_none_or(|(_, k)| run.ended > k.ended);
        if run.outcome.succeeded() && newer(&entry.1) {
            entry.1 = Some((session.id.clone(), run.clone()));
        }
        if newer(&entry.0) {
            entry.0 = Some((session.id.clone(), run));
        }
    }
    Ok(out)
}

/// The jobs, from their states and the runs found in their sessions;
/// `written` holds what a session transferred, by its ID.
pub fn jobs(
    states: &[JobState],
    runs: &Runs,
    written: &BTreeMap<String, f64>,
) -> Result<Vec<Job>, Failure> {
    let mut out = Vec::with_capacity(states.len());
    for state in states {
        let mut labels = Vec::new();
        if let Some(kind) = state.kind.as_deref().filter(|k| !k.is_empty()) {
            labels.push(("type", kind.to_owned()));
        }
        if let Some(repository) = state.repository_name.as_deref().filter(|r| !r.is_empty()) {
            labels.push(("repository", repository.to_owned()));
        }
        let (last, last_success) = match runs.get(&state.id) {
            Some((last, success)) => {
                let success = success.as_ref().map(|(id, run)| Run {
                    written_bytes: written.get(id).copied(),
                    ..run.clone()
                });
                (last.as_ref().map(|(_, run)| run.clone()), success)
            }
            None => (None, None),
        };
        // No session read: the state's last run, from its start.
        let (last, last_success) =
            match (last, outcome(state.last_result.as_deref()), &state.last_run) {
                (None, Some(outcome), Some(started)) => {
                    let run = Run {
                        outcome,
                        ended: seconds(started)?,
                        duration_seconds: None,
                        written_bytes: None,
                        message: None,
                    };
                    let success = last_success.or_else(|| outcome.succeeded().then(|| run.clone()));
                    (Some(run), success)
                }
                (last, _, _) => (last, last_success),
            };
        out.push(Job {
            name: state.name.clone(),
            labels,
            last,
            last_success,
        });
    }
    Ok(out)
}
