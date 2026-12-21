//! Backup jobs (ADR-0242): what every backup kind reads its tool into,
//! and the samples, metrics and default alerts they all share, so a
//! restic check and a Veeam check read and alert the same way.
//!
//! Per job, with the job as instance: `job_status` (0 succeeded, 1 with
//! warnings, 2 failed: the last finished run), `job_success_age_seconds`
//! (since the end of the last run that succeeded), `job_duration_seconds`
//! (of the last finished run) and `job_written_bytes` (what the last
//! successful run added, when the tool says). Per check: `jobs`, every job
//! read, those that never ran included. A run still going changes nothing:
//! the samples describe the last finished one.

#[cfg(unix)]
pub mod program;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use monitorflow_sensors::Sample;

use crate::label;
use crate::templates::{Alert, Metric};

/// Every backup kind runs every 10 minutes by default: a backup runs once
/// a day or once an hour, and reading a remote repository costs requests.
pub const INTERVAL_S: u32 = 600;
/// And may take 2 minutes: some tools take seconds to answer.
pub const TIMEOUT_S: u32 = 120;

/// Longest instance, as the scheduler allows (ADR-0012).
const MAX_INSTANCE: usize = 256;
/// Longest label value.
const MAX_LABEL: usize = 256;
/// Longest `error` label.
const MAX_ERROR: usize = 200;

/// How a finished run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Succeeded,
    /// Succeeded, with warnings: the backup exists.
    Warning,
    Failed,
}

impl Outcome {
    /// The value of `job_status`.
    pub fn status(self) -> f64 {
        match self {
            Self::Succeeded => 0.0,
            Self::Warning => 1.0,
            Self::Failed => 2.0,
        }
    }

    /// Whether the run left a backup.
    pub fn succeeded(self) -> bool {
        self != Self::Failed
    }
}

/// One finished run of a job.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub outcome: Outcome,
    /// When it ended, in Unix seconds.
    pub ended: f64,
    /// How long it took, when the tool says.
    pub duration_seconds: Option<f64>,
    /// What it added to the backup, when the tool says.
    pub written_bytes: Option<f64>,
    /// The tool's message, for a warning or a failure.
    pub message: Option<String>,
}

/// A backup job, as its tool shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    /// Its name, which becomes the instance.
    pub name: String,
    /// What helps in an incident without changing the series: `host`,
    /// `paths`, `type`, `repository`.
    pub labels: Vec<(&'static str, String)>,
    /// Its last finished run.
    pub last: Option<Run>,
    /// Its last run that left a backup: `last` itself when it did.
    pub last_success: Option<Run>,
}

/// The samples of `jobs`, read at `now` (Unix seconds).
pub fn samples(jobs: &[Job], now: f64) -> Vec<Sample> {
    let mut out = vec![Sample::metric("jobs", jobs.len() as f64)];
    let mut taken = BTreeSet::new();
    for job in jobs {
        let instance = unique(&mut taken, &job.name);
        let sample = |metric: &str, value: f64| {
            let mut sample = Sample::metric(metric, value).with_instance(instance.clone());
            for (name, text) in &job.labels {
                sample = sample.with_label(*name, label(text, MAX_LABEL));
            }
            sample
        };
        if let Some(last) = &job.last {
            let mut status = sample("job_status", last.outcome.status());
            if let Some(message) = last
                .message
                .as_deref()
                .filter(|_| last.outcome != Outcome::Succeeded)
            {
                status = status.with_label("error", label(message, MAX_ERROR));
            }
            out.push(status);
            if let Some(duration) = last.duration_seconds.filter(|d| d.is_finite() && *d >= 0.0) {
                out.push(sample("job_duration_seconds", duration));
            }
        }
        if let Some(success) = &job.last_success {
            // A clock a little ahead of the agent's is not a success from
            // the future.
            out.push(sample(
                "job_success_age_seconds",
                (now - success.ended).max(0.0),
            ));
            if let Some(written) = success.written_bytes.filter(|w| w.is_finite() && *w >= 0.0) {
                out.push(sample("job_written_bytes", written));
            }
        }
    }
    out
}

/// `name` as an instance: without control characters, within the length
/// allowed, and unique among `taken`, so two jobs never share a series.
fn unique(taken: &mut BTreeSet<String>, name: &str) -> String {
    let base = match label(name, MAX_INSTANCE) {
        empty if empty.trim().is_empty() => "job".to_owned(),
        text => text,
    };
    let mut candidate = base.clone();
    let mut n = 2;
    while !taken.insert(candidate.clone()) {
        let suffix = format!(" ({n})");
        candidate = format!("{}{suffix}", label(&base, MAX_INSTANCE - suffix.len()));
        n += 1;
    }
    candidate
}

/// What every backup kind writes.
pub const METRICS: [Metric; 7] = [
    Metric {
        suffix: "up",
        unit: "",
        per: None,
        description: "1 when the tool answered with the account given; 0 with labels `reason` (`not_installed` when the program or module is missing) and `error`",
    },
    Metric {
        suffix: "response_seconds",
        unit: "seconds",
        per: None,
        description: "How long reading the tool took",
    },
    Metric {
        suffix: "jobs",
        unit: "count",
        per: None,
        description: "Backup jobs read, those that never ran included",
    },
    Metric {
        suffix: "job_status",
        unit: "",
        per: Some("job"),
        description: "Result of the job's last finished run: 0 succeeded, 1 succeeded with warnings, 2 failed; label `error` with the tool's message",
    },
    Metric {
        suffix: "job_success_age_seconds",
        unit: "seconds",
        per: Some("job"),
        description: "Time since the end of the job's last run that succeeded, with or without warnings",
    },
    Metric {
        suffix: "job_duration_seconds",
        unit: "seconds",
        per: Some("job"),
        description: "How long the job's last finished run took",
    },
    Metric {
        suffix: "job_written_bytes",
        unit: "bytes",
        per: Some("job"),
        description: "What the job's last successful run added to the backup, as the tool counts it",
    },
];

const HOUR: f64 = 3600.0;

/// The default alerts of every backup kind: the tool not read for 30
/// minutes, a last run with warnings or failed, a last success over 26
/// or 50 hours old, and a job silent for a day.
pub const ALERTS: [Alert; 4] = [
    Alert::value("up", "<", None, Some(1.0), 30),
    Alert::value("job_status", ">=", Some(1.0), Some(2.0), 0),
    Alert::value(
        "job_success_age_seconds",
        ">",
        Some(26.0 * HOUR),
        Some(50.0 * HOUR),
        0,
    ),
    Alert::nodata("job_status", 24.0 * HOUR),
];

/// The metric that stands for a backup check on the Sensors tab: one row
/// per job, showing how old its last success is (ADR-0235).
pub const PRIMARY: &str = "job_success_age_seconds";
