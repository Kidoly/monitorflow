//! `veeam_agent`: the jobs of Veeam Agent for Linux, standalone
//! (ADR-0242), read with its `veeamconfig` program by the agent of the
//! server.
//!
//! `veeamconfig` prints tables, never JSON. A collection runs `job list`
//! and `session list`, then `session info` for each job's last run and
//! last success: their times to the second, and what the last success
//! transferred. It runs them with `TZ=UTC`, so their times are UTC. As a
//! table's columns widen with their longest value, a row is read around
//! its ID, `{...}`; a table whose headers, or whose count of sessions,
//! differ from what was read is refused (`protocol`) rather than read
//! wrong. The session log, which says why a run failed, is never read:
//! the error names the command that shows it.
//!
//! `veeamconfig` is a link to `veeamworker`, which only root and the
//! `veeam` group may run, and which acts by the name it was started as.
//! Until a person adds the agent's user to that group, `up` is 0 with
//! reason `permission` and the command that adds it.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use monitorflow_sensors::{BuildError, Sample, Sensor, SensorError};

use crate::backup::{Job, Outcome, Run};
use crate::{down, within, Failure, Params, Place, Reason};

/// The program, as the package installs it.
#[cfg_attr(not(unix), allow(dead_code))]
const PROGRAM: &str = "veeamconfig";
/// Sessions read in detail at most: each job's last run and last
/// success.
#[cfg_attr(not(unix), allow(dead_code))]
const MAX_DETAILS: usize = 40;
/// What a person does when the agent may not run `veeamconfig`.
pub const DENIED: &str = "add the agent's user to the veeam group with `sudo usermod -aG veeam monitorflow`, then restart the agent";

/// The columns of `veeamconfig job list`.
const JOB_COLUMNS: [&str; 4] = ["Name", "ID", "Type", "Repository"];
/// The columns of `veeamconfig session list`.
const SESSION_COLUMNS: [&str; 7] = [
    "Job name",
    "Type",
    "ID",
    "State",
    "Created at",
    "Started at",
    "Finished at",
];
/// The type of a backup session, as `session list` writes it.
const BACKUP: &str = "Backup";

/// A job, as `veeamconfig job list` shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRow {
    pub name: String,
    /// `FileLevel`, `VolumeLevel` or `All System`.
    pub kind: String,
    pub repository: String,
}

/// A session, as `veeamconfig session list` shows it: times to the
/// minute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRow {
    pub job: String,
    /// `Backup` for a job's run.
    pub kind: String,
    /// `{...}`, as `session info --id` takes it.
    pub id: String,
    /// `Success`, `Warning`, `Failed`, `Running`, `Stopping`...
    pub state: String,
    /// `2026-12-21 19:35`, UTC.
    pub created: String,
    pub finished: Option<String>,
}

/// What `veeamconfig session info` adds: times to the second, and size.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Detail {
    /// Unix seconds.
    pub start: Option<f64>,
    pub end: Option<f64>,
    /// Bytes.
    pub transferred: Option<f64>,
}

/// The byte range of the first `{` + 36 hexadecimal digits and dashes
/// + `}` in `line`.
fn id_in(line: &str) -> Option<(usize, usize)> {
    line.match_indices('{').find_map(|(at, _)| {
        let inner = line.get(at + 1..at + 37)?;
        let ok = inner.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
            && line.get(at + 37..at + 38) == Some("}");
        ok.then_some((at, at + 38))
    })
}

/// The cells of `text`, split where two spaces or more part them: a
/// value like `All System` keeps its single space.
fn cells(text: &str) -> Vec<&str> {
    text.split("  ")
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .collect()
}

fn unknown(command: &str, line: &str) -> Failure {
    let line: String = line.trim().chars().take(200).collect();
    Failure::new(
        Reason::Protocol,
        format!("veeamconfig {command} printed a table this check does not know: `{line}`"),
    )
}

/// The jobs of `veeamconfig job list`.
pub fn parse_jobs(output: &str) -> Result<Vec<JobRow>, Failure> {
    let mut lines = output.lines().filter(|l| !l.trim().is_empty());
    // No job at all prints nothing.
    let Some(header) = lines.next() else {
        return Ok(Vec::new());
    };
    if cells(header) != JOB_COLUMNS {
        return Err(unknown("job list", header));
    }
    let mut jobs = Vec::new();
    for line in lines {
        let Some((from, to)) = id_in(line) else {
            return Err(unknown("job list", line));
        };
        let name = line[..from].trim();
        let after = cells(&line[to..]);
        if name.is_empty() || after.len() > 2 {
            return Err(unknown("job list", line));
        }
        jobs.push(JobRow {
            name: name.to_owned(),
            kind: after.first().copied().unwrap_or_default().to_owned(),
            repository: after.get(1).copied().unwrap_or_default().to_owned(),
        });
    }
    Ok(jobs)
}

/// The sessions of `veeamconfig session list`, oldest first, as it
/// lists them; its closing `Total amount: N` must count as many.
pub fn parse_sessions(output: &str) -> Result<Vec<SessionRow>, Failure> {
    let lines: Vec<&str> = output.lines().filter(|l| !l.trim().is_empty()).collect();
    let Some((header, rest)) = lines.split_first() else {
        return Err(Failure::new(
            Reason::Protocol,
            "veeamconfig session list printed nothing",
        ));
    };
    if cells(header) != SESSION_COLUMNS {
        return Err(unknown("session list", header));
    }
    let Some((total, rows)) = rest.split_last() else {
        return Err(unknown("session list", header));
    };
    let Some(count) = total
        .trim()
        .strip_prefix("Total amount:")
        .and_then(|n| n.trim().parse::<usize>().ok())
    else {
        return Err(unknown("session list", total));
    };
    let mut sessions = Vec::with_capacity(rows.len());
    for line in rows {
        let Some((from, to)) = id_in(line) else {
            return Err(unknown("session list", line));
        };
        // `<job name>  <type>`, the name possibly of several words.
        let Some((job, kind)) = line[..from].trim_end().rsplit_once("  ") else {
            return Err(unknown("session list", line));
        };
        // `<state>  <date> <time>  <date> <time>  [<date> <time>]`: the
        // start, then the end once the session is over.
        let words: Vec<&str> = line[to..].split_whitespace().collect();
        let at = |i: usize| format!("{} {}", words[i], words[i + 1]);
        let (created, finished) = match words.len() {
            3 | 5 => (at(1), None),
            7 => (at(1), Some(at(5))),
            _ => return Err(unknown("session list", line)),
        };
        sessions.push(SessionRow {
            job: job.trim().to_owned(),
            kind: kind.trim().to_owned(),
            id: line[from..to].to_owned(),
            state: words[0].to_owned(),
            created,
            finished,
        });
    }
    if sessions.len() != count {
        return Err(Failure::new(
            Reason::Protocol,
            format!(
                "veeamconfig session list counted {count} sessions, {} were read",
                sessions.len()
            ),
        ));
    }
    Ok(sessions)
}

/// What `veeamconfig session info` says of one session; what it does not
/// say, or says as `N/A`, is left out.
pub fn parse_detail(output: &str) -> Detail {
    let mut detail = Detail::default();
    for line in output.lines() {
        let Some((key, value)) = line.trim().split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key {
            "Start time" => detail.start = seconds(value),
            "End time" => detail.end = seconds(value),
            "Transferred" => detail.transferred = size(value),
            _ => {}
        }
    }
    detail
}

/// `2026-12-21 19:35:17` or `2026-12-21 19:35`, UTC, as Unix seconds.
pub fn seconds(text: &str) -> Option<f64> {
    let (date, time) = text.trim().split_once(' ')?;
    let time = match time.len() {
        5 => format!("{time}:00"),
        _ => time.to_owned(),
    };
    let at: monitorflow_common::time::Timestamp = format!("{date}T{time}Z").parse().ok()?;
    Some(at.as_millisecond() as f64 / 1000.0)
}

/// `232.1 MB` as bytes, in units of 1024 as Veeam counts them.
pub fn size(text: &str) -> Option<f64> {
    let (number, unit) = text.trim().split_once(' ')?;
    let number: f64 = number
        .parse()
        .ok()
        .filter(|n: &f64| n.is_finite() && *n >= 0.0)?;
    let power = match unit {
        "B" => 0,
        "KB" => 1,
        "MB" => 2,
        "GB" => 3,
        "TB" => 4,
        "PB" => 5,
        _ => return None,
    };
    Some(number * 1024f64.powi(power))
}

/// A finished session's outcome: `None` while it runs. A state this check
/// does not know, of a session that ended, counts as a failure, so a
/// new one shows rather than hides a run.
fn outcome(session: &SessionRow) -> Option<Outcome> {
    session.finished.as_ref()?;
    Some(match session.state.as_str() {
        "Success" => Outcome::Succeeded,
        "Warning" => Outcome::Warning,
        _ => Outcome::Failed,
    })
}

/// Each job's last finished run and last success among `sessions`, by
/// job name: the sessions' IDs.
pub fn last_runs(
    sessions: &[SessionRow],
) -> BTreeMap<&str, (Option<&SessionRow>, Option<&SessionRow>)> {
    let mut out: BTreeMap<&str, (Option<&SessionRow>, Option<&SessionRow>)> = BTreeMap::new();
    // Listed oldest first: the last one seen is the newest.
    for session in sessions.iter().filter(|s| s.kind == BACKUP) {
        let Some(outcome) = outcome(session) else {
            continue;
        };
        let entry = out.entry(session.job.as_str()).or_default();
        entry.0 = Some(session);
        if outcome.succeeded() {
            entry.1 = Some(session);
        }
    }
    out
}

/// A session as a run, its times to the second when its details were
/// read.
fn run(session: &SessionRow, details: &BTreeMap<String, Detail>, size: bool) -> Option<Run> {
    let outcome = outcome(session)?;
    let detail = details.get(&session.id);
    let ended = detail
        .and_then(|d| d.end)
        .or_else(|| session.finished.as_deref().and_then(seconds))?;
    let duration_seconds = detail
        .and_then(|d| Some(d.end? - d.start?))
        .filter(|d| *d >= 0.0);
    let message = match outcome {
        Outcome::Succeeded => None,
        Outcome::Warning => Some(format!(
            "the session ended with warnings: `veeamconfig session log --id {}` shows them",
            session.id
        )),
        Outcome::Failed => Some(format!(
            "{}: `veeamconfig session log --id {}` shows why",
            match session.state.as_str() {
                "Failed" => "the session failed".to_owned(),
                state => format!("the session ended as `{state}`"),
            },
            session.id
        )),
    };
    Some(Run {
        outcome,
        ended,
        duration_seconds,
        written_bytes: if size {
            detail.and_then(|d| d.transferred)
        } else {
            None
        },
        message,
    })
}

/// The jobs, with their runs among `sessions` and the `details` read.
pub fn jobs(
    rows: &[JobRow],
    sessions: &[SessionRow],
    details: &BTreeMap<String, Detail>,
) -> Vec<Job> {
    let runs = last_runs(sessions);
    rows.iter()
        .map(|row| {
            let mut labels = Vec::new();
            if !row.kind.is_empty() {
                labels.push(("type", row.kind.clone()));
            }
            if !row.repository.is_empty() {
                labels.push(("repository", row.repository.clone()));
            }
            let (last, success) = runs.get(row.name.as_str()).copied().unwrap_or_default();
            Job {
                name: row.name.clone(),
                labels,
                last: last.and_then(|s| run(s, details, false)),
                last_success: success.and_then(|s| run(s, details, true)),
            }
        })
        .collect()
}

/// The sessions whose details are worth reading: each job's last run and
/// last success, at most `max`.
pub fn wanted(rows: &[JobRow], sessions: &[SessionRow], max: usize) -> Vec<String> {
    let runs = last_runs(sessions);
    let mut ids: Vec<String> = Vec::new();
    for row in rows {
        let Some((last, success)) = runs.get(row.name.as_str()) else {
            continue;
        };
        for session in [success, last].into_iter().flatten() {
            if !ids.contains(&session.id) {
                ids.push(session.id.clone());
            }
        }
    }
    ids.truncate(max);
    ids
}

/// The `veeam_agent` check. It takes no parameter.
// Read on Unix only, where the agent runs veeamconfig.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Debug)]
pub struct VeeamAgent {
    /// The program, for tests; `veeamconfig` from the fixed folders
    /// otherwise.
    #[cfg(test)]
    program: Option<std::path::PathBuf>,
}

impl VeeamAgent {
    pub(crate) fn from_params(p: &mut Params<'_>, place: Place<'_>) -> Result<Self, BuildError> {
        match place {
            Place::Agent(_) | Place::Check => {}
            Place::Relay | Place::Central => {
                return Err(p.refused(
                    "Veeam Agent for Linux is read by the server's own agent, not a probe",
                ))
            }
        }
        if !cfg!(unix) && !matches!(place, Place::Check) {
            return Err(BuildError::Unsupported {
                kind: crate::VEEAM_AGENT,
            });
        }
        Ok(Self {
            #[cfg(test)]
            program: None,
        })
    }

    #[cfg(unix)]
    async fn read(&self, cutoff: tokio::time::Instant) -> Result<Vec<Sample>, Failure> {
        #[cfg(test)]
        let found = match &self.program {
            Some(path) => Ok(path.clone()),
            None => crate::backup::program::find(PROGRAM, &crate::backup::program::owners()),
        };
        #[cfg(not(test))]
        let found = crate::backup::program::find(PROGRAM, &crate::backup::program::owners());
        let program = found.map_err(denied)?;
        let started = std::time::Instant::now();
        let rows = parse_jobs(&veeamconfig(&program, &["job", "list"], cutoff).await?)?;
        let sessions = if rows.is_empty() {
            Vec::new()
        } else {
            parse_sessions(&veeamconfig(&program, &["session", "list"], cutoff).await?)?
        };
        let mut details = BTreeMap::new();
        for id in wanted(&rows, &sessions, MAX_DETAILS) {
            let args = ["session", "info", "--id", id.as_str()];
            match veeamconfig(&program, &args, cutoff).await {
                Ok(out) => {
                    details.insert(id, parse_detail(&out));
                }
                // The list's minutes stand in for a session it could not
                // read, removed in between for one.
                Err(failure) if failure.reason != Reason::Timeout => {}
                Err(failure) => return Err(failure),
            }
        }
        let response = started.elapsed().as_secs_f64();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        let mut samples = vec![
            Sample::metric("up", 1.0),
            Sample::metric("response_seconds", response),
        ];
        samples.extend(crate::backup::samples(
            &jobs(&rows, &sessions, &details),
            now,
        ));
        Ok(samples)
    }

    #[cfg(not(unix))]
    async fn read(&self, _cutoff: tokio::time::Instant) -> Result<Vec<Sample>, Failure> {
        Err(Failure::new(
            Reason::NotInstalled,
            "Veeam Agent for Linux is read on Linux servers only",
        ))
    }
}

/// A `permission` failure, with what a person does about it.
#[cfg_attr(not(unix), allow(dead_code))]
fn denied(failure: Failure) -> Failure {
    match failure.reason {
        Reason::Permission => {
            Failure::new(Reason::Permission, format!("{}: {DENIED}", failure.error))
        }
        _ => failure,
    }
}

/// What `veeamconfig args` printed, in UTC, as the name it acts by.
#[cfg(unix)]
async fn veeamconfig(
    program: &std::path::Path,
    args: &[&str],
    cutoff: tokio::time::Instant,
) -> Result<String, Failure> {
    let out =
        crate::backup::program::run_named(program, Some(PROGRAM), args, &[("TZ", "UTC")], cutoff)
            .await
            .map_err(denied)?;
    if out.code != Some(0) {
        return Err(refused(&args.join(" "), out.code, &out.stderr));
    }
    String::from_utf8(out.stdout).map_err(|_| {
        Failure::new(
            Reason::Protocol,
            format!(
                "veeamconfig {} printed text that is not UTF-8",
                args.join(" ")
            ),
        )
    })
}

/// Why `veeamconfig command` failed: the first line it wrote on its
/// error output, which it ends with exit code 255.
pub fn refused(command: &str, code: Option<i32>, stderr: &str) -> Failure {
    let said = stderr.lines().map(str::trim).find(|l| !l.is_empty());
    let how = code.map_or("a signal".to_owned(), |c| format!("code {c}"));
    let error = match said {
        Some(line) => format!("veeamconfig {command} failed ({how}): {line}"),
        None => format!("veeamconfig {command} failed ({how})"),
    };
    let reason = match said {
        Some(line) if line.contains("Permission denied") => Reason::Permission,
        _ => Reason::Protocol,
    };
    denied(Failure::new(reason, error))
}

#[async_trait::async_trait]
impl Sensor for VeeamAgent {
    async fn collect(&self, deadline: tokio::time::Instant) -> Result<Vec<Sample>, SensorError> {
        let cutoff = deadline
            .checked_sub(crate::MARGIN)
            .unwrap_or_else(tokio::time::Instant::now);
        match within(deadline, self.read(cutoff)).await {
            Ok(samples) => Ok(samples),
            Err(failure) => Ok(vec![down(None, &failure)]),
        }
    }
}
