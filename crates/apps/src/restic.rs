//! `restic` (ADR-0242): where a repository is, from its name as restic
//! writes it, and the snapshots of `restic snapshots --json --latest 1
//! --group-by host,paths` read as backup jobs, one per group. restic
//! records successes only, so every job's last run succeeded, and a failed
//! run shows as a last success too old.

#[cfg(test)]
mod tests;

use monitorflow_sensors::port::{parse_host, Host};
use serde::Deserialize;

use crate::backup::{Job, Outcome, Run};
use crate::{Failure, Reason};

/// Longest repository, password or storage credential.
const MAX_TEXT: usize = 1024;

/// Where the repository is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Local,
    Sftp,
    Rest,
    S3,
    B2,
    Azure,
}

/// `repository`'s backend and, when it is reached at an address the agent
/// can name, that address.
pub fn parse_repository(text: &str) -> Result<(Backend, Option<(Host, u16)>), String> {
    if text.is_empty() || text.len() > MAX_TEXT || text.chars().any(char::is_control) {
        return Err("must be at most 1024 bytes without control characters".into());
    }
    if text.starts_with('/') {
        return Ok((Backend::Local, None));
    }
    let (scheme, rest) = text.split_once(':').unwrap_or((text, ""));
    match scheme {
        "sftp" => sftp_address(rest).map(|a| (Backend::Sftp, Some(a))),
        "rest" => url_address(rest).map(|a| (Backend::Rest, Some(a))),
        "s3" if rest.starts_with("http://") || rest.starts_with("https://") => {
            url_address(rest).map(|a| (Backend::S3, Some(a)))
        }
        // `s3:host/bucket`, over HTTPS.
        "s3" => {
            let host = rest.split('/').next().unwrap_or_default();
            address(host, 443).map(|a| (Backend::S3, Some(a)))
        }
        "b2" if !rest.is_empty() => Ok((Backend::B2, None)),
        "azure" if !rest.is_empty() => Ok((Backend::Azure, None)),
        _ => Err(
            "must be a local path starting with `/`, or an `sftp:`, `rest:`, `s3:`, `b2:` or `azure:` repository"
                .into(),
        ),
    }
}

/// The host and port of `sftp:[user@]host:/path` or
/// `sftp://[user@]host[:port]/path`.
fn sftp_address(rest: &str) -> Result<(Host, u16), String> {
    if let Some(url) = rest.strip_prefix("//") {
        let authority = url.split('/').next().unwrap_or_default();
        let (user, hostport) = authority.rsplit_once('@').unwrap_or(("", authority));
        check_user(user)?;
        return host_port(hostport, 22);
    }
    let (user, rest) = rest.split_once('@').unwrap_or(("", rest));
    check_user(user)?;
    let host = match rest.strip_prefix('[') {
        Some(v6) => v6.split_once(']').map(|(h, _)| h).unwrap_or_default(),
        None => rest.split(':').next().unwrap_or_default(),
    };
    address(host, 22)
}

/// The host and port of `http(s)://host[:port]/...`, which must not hold
/// a user or password: those go in `storage_user` and `storage_key`.
fn url_address(url: &str) -> Result<(Host, u16), String> {
    let (default, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (443, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (80, rest)
    } else {
        return Err("must name an `http://` or `https://` address after its scheme".into());
    };
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.contains('@') {
        return Err(
            "must not hold a user or password: give them as `storage_user` and `storage_key`"
                .into(),
        );
    }
    host_port(authority, default)
}

/// `host[:port]` or `[v6][:port]`.
fn host_port(text: &str, default: u16) -> Result<(Host, u16), String> {
    let (host, port) = match text.strip_prefix('[') {
        Some(v6) => {
            let (host, after) = v6.split_once(']').ok_or("has an unclosed `[`")?;
            (host, after.strip_prefix(':'))
        }
        None => match text.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (text, None),
        },
    };
    let port = match port {
        None => default,
        Some(port) => port
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or("has a port that is not between 1 and 65535")?,
    };
    address(host, port)
}

fn address(host: &str, port: u16) -> Result<(Host, u16), String> {
    // A host starting with `-` would be read as an option by `ssh`.
    if host.is_empty() || host.starts_with('-') {
        return Err("must name a host".into());
    }
    Ok((parse_host(host)?, port))
}

fn check_user(user: &str) -> Result<(), String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    if user.starts_with('-') || !user.chars().all(plain) {
        return Err("has a user name that is not a plain word".into());
    }
    Ok(())
}

/// Why restic failed, from its exit code and what it wrote: with
/// `--json`, restic 0.17 and later end with an `exit_error` object,
/// older ones with a `Fatal:` line.
pub fn failure(code: Option<i32>, stderr: &str) -> Failure {
    #[derive(Deserialize)]
    struct ExitError {
        message_type: String,
        message: String,
    }
    let lines = stderr.lines().map(str::trim).filter(|l| !l.is_empty());
    let message = lines
        .clone()
        .filter_map(|l| serde_json::from_str::<ExitError>(l).ok())
        .find(|e| e.message_type == "exit_error")
        .map(|e| e.message)
        .or_else(|| {
            lines
                .clone()
                .find(|l| l.starts_with("Fatal:"))
                .map(str::to_owned)
        })
        .or_else(|| lines.clone().next_back().map(str::to_owned))
        .unwrap_or_else(|| match code {
            Some(code) => format!("restic exited with {code}"),
            None => "restic was stopped by a signal".into(),
        });
    let message = message.lines().next().unwrap_or_default().to_owned();
    let lower = message.to_lowercase();
    // restic's exit codes, 0.17 and later: 10 no repository, 12 wrong
    // password.
    let reason = if code == Some(12) || lower.contains("wrong password") {
        Reason::Login
    } else if lower.contains("permission denied") || lower.contains("access denied") {
        Reason::Permission
    } else {
        Reason::Connect
    };
    Failure::new(reason, message)
}

#[derive(Deserialize)]
struct Group {
    group_key: GroupKey,
    #[serde(default)]
    snapshots: Vec<Snapshot>,
}

#[derive(Deserialize)]
struct GroupKey {
    #[serde(default)]
    hostname: String,
    #[serde(default)]
    paths: Option<Vec<String>>,
    #[serde(default)]
    tags: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Snapshot {
    time: String,
    #[serde(default)]
    summary: Option<Summary>,
}

/// What restic 0.17 and later keep in a snapshot about its backup.
#[derive(Deserialize)]
struct Summary {
    backup_start: String,
    backup_end: String,
    #[serde(default)]
    data_added: Option<f64>,
    #[serde(default)]
    data_added_packed: Option<f64>,
}

/// The jobs of `restic snapshots --json --latest 1 --group-by ...`: one
/// per group, named after what makes it.
pub fn parse(json: &[u8]) -> Result<Vec<Job>, Failure> {
    let groups: Vec<Group> = serde_json::from_slice(json).map_err(|e| {
        Failure::new(
            Reason::Protocol,
            format!("restic's answer is not what it should be: {e}"),
        )
    })?;
    let mut jobs = Vec::new();
    for group in groups {
        let key = group.group_key;
        let mut labels = Vec::new();
        let mut name = String::new();
        if !key.hostname.is_empty() {
            name.push_str(&key.hostname);
            labels.push(("host", key.hostname.clone()));
        }
        if let Some(paths) = key.paths.filter(|p| !p.is_empty()) {
            let paths = paths.join(",");
            if !name.is_empty() {
                name.push(':');
            }
            name.push_str(&paths);
            labels.push(("paths", paths));
        }
        if let Some(tags) = key.tags.filter(|t| !t.is_empty()) {
            let tags = tags.join(",");
            if !name.is_empty() {
                name.push(' ');
            }
            name.push_str(&format!("[{tags}]"));
            labels.push(("tags", tags));
        }
        let Some(latest) = group
            .snapshots
            .into_iter()
            .max_by(|a, b| a.time.cmp(&b.time))
        else {
            continue;
        };
        let run = run_of(&latest)?;
        jobs.push(Job {
            name,
            labels,
            last: Some(run.clone()),
            last_success: Some(run),
        });
    }
    Ok(jobs)
}

/// A snapshot as a successful run: it ended at `backup_end`, or at its
/// time when restic is older than 0.17 and kept no summary.
fn run_of(snapshot: &Snapshot) -> Result<Run, Failure> {
    let seconds = |text: &str| {
        text.parse::<monitorflow_common::time::Timestamp>()
            .map(|t| t.as_millisecond() as f64 / 1000.0)
            .map_err(|e| Failure::new(Reason::Protocol, format!("restic's time `{text}`: {e}")))
    };
    let (ended, duration, written) = match &snapshot.summary {
        Some(s) => {
            let (start, end) = (seconds(&s.backup_start)?, seconds(&s.backup_end)?);
            (end, Some(end - start), s.data_added_packed.or(s.data_added))
        }
        None => (seconds(&snapshot.time)?, None, None),
    };
    Ok(Run {
        outcome: Outcome::Succeeded,
        ended,
        duration_seconds: duration,
        written_bytes: written,
        message: None,
    })
}
