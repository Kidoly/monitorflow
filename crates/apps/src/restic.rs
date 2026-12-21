//! `restic`: the snapshots of a restic repository, one backup job per
//! host and paths (ADR-0242).
//!
//! The server's agent runs `restic snapshots --json --no-lock --no-cache
//! --latest 1 --group-by host,paths` (or another `group_by`) with the
//! repository and its password in restic's own variables, and reads each
//! group's latest snapshot: when it ended and, from restic 0.17 on, how
//! long it took and what it added (`data_added_packed`). restic records
//! successes only, so every job's status is 0 and a failed run shows as a
//! last success too old.
//!
//! Parameters: `repository` (a local path, or `sftp:`, `rest:`, `s3:`,
//! `b2:` or `azure:`; never `rclone:`, whose connection strings can name
//! a program to run), `password` (sealed by the server), `storage_user`
//! and `storage_key` (the storage's account, the key sealed with the
//! password: given to restic as `AWS_ACCESS_KEY_ID`, `B2_ACCOUNT_ID`,
//! `AZURE_ACCOUNT_NAME` or `RESTIC_REST_USERNAME` and their secrets) and
//! `group_by`.

#[cfg(test)]
mod tests;

use monitorflow_sensors::port::{parse_host, Host};
use monitorflow_sensors::{BuildError, Sample, Sensor, SensorError};
use serde::Deserialize;

#[cfg(unix)]
use crate::backup;
use crate::backup::{Job, Outcome, Run};
use crate::{check_place, down, within, Failure, Params, Place, Reason, SECRET_PARAM};

pub const REPOSITORY_PARAM: &str = "repository";
/// The storage's account: an access key ID, an account name. Not secret.
pub const STORAGE_USER_PARAM: &str = "storage_user";
/// The storage's secret key: sealed with the password.
pub const STORAGE_KEY_PARAM: &str = "storage_key";
pub const GROUP_BY_PARAM: &str = "group_by";
/// What makes a job: restic's own default for `forget`.
pub const DEFAULT_GROUP_BY: &str = "host,paths";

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

impl Backend {
    /// The variables restic reads the storage's account and key from.
    fn storage_env(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Rest => Some(("RESTIC_REST_USERNAME", "RESTIC_REST_PASSWORD")),
            Self::S3 => Some(("AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY")),
            Self::B2 => Some(("B2_ACCOUNT_ID", "B2_ACCOUNT_KEY")),
            Self::Azure => Some(("AZURE_ACCOUNT_NAME", "AZURE_ACCOUNT_KEY")),
            Self::Local | Self::Sftp => None,
        }
    }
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

// Read on Unix only, where the agent runs restic.
#[cfg_attr(not(unix), allow(dead_code))]
pub struct Restic {
    repository: String,
    backend: Backend,
    password: String,
    storage: Option<(String, String)>,
    group_by: &'static str,
    /// The program, for tests; `restic` from the fixed folders otherwise.
    #[cfg(test)]
    program: Option<std::path::PathBuf>,
}

impl std::fmt::Debug for Restic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Restic")
            .field("repository", &self.repository)
            .field("password", &"set")
            .field("storage", &self.storage.as_ref().map(|(user, _)| user))
            .field("group_by", &self.group_by)
            .finish()
    }
}

/// `group_by` as restic takes it: host, paths and tags, in that order,
/// each at most once.
fn group_by(p: &mut Params<'_>) -> Result<&'static str, BuildError> {
    const CHOICES: [&str; 7] = [
        "host,paths",
        "host",
        "paths",
        "tags",
        "host,tags",
        "paths,tags",
        "host,paths,tags",
    ];
    match p.get(GROUP_BY_PARAM).filter(|s| !s.is_empty()) {
        None => Ok(DEFAULT_GROUP_BY),
        Some(given) => CHOICES.into_iter().find(|c| *c == given).ok_or_else(|| {
            p.bad(
                GROUP_BY_PARAM,
                "must be `host`, `paths` and `tags`, in that order, joined by commas",
            )
        }),
    }
}

impl Restic {
    pub(crate) fn from_params(p: &mut Params<'_>, place: Place<'_>) -> Result<Self, BuildError> {
        let repository = p
            .get(REPOSITORY_PARAM)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| p.bad(REPOSITORY_PARAM, "is required"))?
            .to_owned();
        let (backend, address) =
            parse_repository(&repository).map_err(|why| p.bad(REPOSITORY_PARAM, why))?;
        let password = p
            .get_raw(SECRET_PARAM)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                p.bad(
                    SECRET_PARAM,
                    "is required: restic opens no repository without it",
                )
            })?;
        if password.len() > MAX_TEXT || password.contains('\0') {
            return Err(p.bad(SECRET_PARAM, "must be at most 1024 bytes"));
        }
        let user = p.get(STORAGE_USER_PARAM).filter(|s| !s.is_empty());
        let key = p.get_raw(STORAGE_KEY_PARAM).filter(|s| !s.is_empty());
        for (name, value) in [(STORAGE_USER_PARAM, user), (STORAGE_KEY_PARAM, key)] {
            if value.is_some_and(|v| v.len() > MAX_TEXT || v.contains('\0')) {
                return Err(p.bad(name, "must be at most 1024 bytes"));
            }
        }
        if backend.storage_env().is_none() && (user.is_some() || key.is_some()) {
            return Err(p.bad(
                STORAGE_USER_PARAM,
                "is not for a local or sftp repository, which the agent's own account reaches",
            ));
        }
        if key.is_some() && user.is_none() {
            return Err(p.bad(STORAGE_USER_PARAM, "is required with `storage_key`"));
        }
        let group_by = group_by(p)?;
        match place {
            Place::Agent(_) | Place::Check => {}
            Place::Relay | Place::Central => {
                return Err(p.refused("restic is read by the server's own agent, not a probe"))
            }
        }
        match (address, place) {
            (Some((host, port)), _) => check_place(p, place, &host, port)?,
            (None, Place::Agent(Some(_))) if backend != Backend::Local => {
                return Err(p.refused(
                    "the storage's addresses are its provider's, which this agent's sensors.port_targets cannot list",
                ))
            }
            (None, _) => {}
        }
        if !cfg!(unix) && !matches!(place, Place::Check) {
            return Err(BuildError::Unsupported {
                kind: crate::RESTIC,
            });
        }
        Ok(Self {
            repository,
            backend,
            password: password.to_owned(),
            // A user whose key is sealed elsewhere: restic then fails to
            // sign in, which the check reports.
            storage: user.map(|u| (u.to_owned(), key.unwrap_or_default().to_owned())),
            group_by,
            #[cfg(test)]
            program: None,
        })
    }

    /// `text` without the secrets, should restic ever quote them.
    fn scrub(&self, text: &str) -> String {
        let mut text = text.to_owned();
        let key = self.storage.as_ref().map(|(_, key)| key.as_str());
        for secret in [Some(self.password.as_str()), key].into_iter().flatten() {
            if secret.len() >= 3 {
                text = text.replace(secret, "***");
            }
        }
        text
    }

    #[cfg(unix)]
    async fn read(&self, cutoff: tokio::time::Instant) -> Result<Vec<Sample>, Failure> {
        #[cfg(test)]
        let program = match &self.program {
            Some(path) => path.clone(),
            None => backup::program::find("restic", &backup::program::owners())?,
        };
        #[cfg(not(test))]
        let program = backup::program::find("restic", &backup::program::owners())?;
        let mut env = vec![
            ("RESTIC_REPOSITORY", self.repository.as_str()),
            ("RESTIC_PASSWORD", self.password.as_str()),
        ];
        if let (Some((user, key)), Some((user_var, key_var))) =
            (&self.storage, self.backend.storage_env())
        {
            env.push((user_var, user));
            env.push((key_var, key));
        }
        let started = std::time::Instant::now();
        let args = [
            "snapshots",
            "--json",
            "--no-lock",
            "--no-cache",
            "--latest",
            "1",
            "--group-by",
            self.group_by,
        ];
        let out = backup::program::run(&program, &args, &env, cutoff).await?;
        if out.code != Some(0) {
            return Err(failure(out.code, &out.stderr));
        }
        let response = started.elapsed().as_secs_f64();
        let jobs = parse(&out.stdout)?;
        let mut samples = vec![
            Sample::metric("up", 1.0),
            Sample::metric("response_seconds", response),
        ];
        samples.extend(backup::samples(&jobs, unix_now()));
        Ok(samples)
    }

    #[cfg(not(unix))]
    async fn read(&self, _cutoff: tokio::time::Instant) -> Result<Vec<Sample>, Failure> {
        Err(Failure::new(
            Reason::NotInstalled,
            "restic is read on Linux servers only",
        ))
    }
}

#[cfg(unix)]
fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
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

#[async_trait::async_trait]
impl Sensor for Restic {
    async fn collect(&self, deadline: tokio::time::Instant) -> Result<Vec<Sample>, SensorError> {
        let cutoff = deadline
            .checked_sub(crate::MARGIN)
            .unwrap_or_else(tokio::time::Instant::now);
        match within(deadline, self.read(cutoff)).await {
            Ok(samples) => Ok(samples),
            Err(failure) => {
                let failure = Failure::new(failure.reason, self.scrub(&failure.error));
                Ok(vec![down(None, &failure)])
            }
        }
    }
}
