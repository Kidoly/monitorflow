//! `borg`: the archives of a Borg repository, or one series of them, as
//! one backup job (ADR-0242).
//!
//! The server's agent runs the `borg` installed on the server, 1.2 to
//! 1.4, with the repository and its passphrase in borg's own variables:
//! `borg list --json --consider-checkpoints` for the newest archives,
//! then `borg info --json` of the newest complete one, for how long it
//! ran and what it added. Both read with the repository's lock bypassed,
//! so the check reads while a backup runs and with read-only access.
//!
//! A run that stops before it ends leaves a checkpoint archive
//! (`name.checkpoint`). One newer than the last complete archive means
//! the last run failed, once it is over an hour old: a run still going
//! writes a new one every 30 minutes by default.
//!
//! Parameters: `repository` (a local path, `ssh://` or `user@host:path`),
//! `password` (the passphrase, sealed by the server; empty for an
//! unencrypted repository) and `glob` (`--glob-archives`, one series of a
//! shared repository).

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
/// `--glob-archives`: the series of archives that make the job.
pub const GLOB_PARAM: &str = "glob";

/// Longest repository or passphrase.
const MAX_TEXT: usize = 1024;
/// Longest glob.
const MAX_GLOB: usize = 256;
/// Archives listed, newest last: the last complete one is among them, as
/// a run keeps one checkpoint at a time.
#[cfg(unix)]
const LISTED: &str = "50";
/// How old a checkpoint newer than the last complete archive must be to
/// mean a run that stopped: a run still going replaces its checkpoint
/// every 30 minutes by default (`--checkpoint-interval`).
const CHECKPOINT_GRACE_S: f64 = 3600.0;

const WHERE: &str =
    "must be a local path starting with `/`, `ssh://user@host/path` or `user@host:path`";

/// The host and port of a remote repository, `None` for a local one.
pub fn parse_repository(text: &str) -> Result<Option<(Host, u16)>, String> {
    if text.is_empty() || text.len() > MAX_TEXT || text.chars().any(char::is_control) {
        return Err("must be at most 1024 bytes without control characters".into());
    }
    if text.starts_with('/') {
        return Ok(None);
    }
    let (authority, port_allowed) = match text.strip_prefix("ssh://") {
        Some(rest) => (rest.split('/').next().unwrap_or_default(), true),
        None if text.contains("://") => return Err(WHERE.into()),
        None => (scp_authority(text).ok_or(WHERE)?, false),
    };
    let (user, host_port) = authority.rsplit_once('@').unwrap_or(("", authority));
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    if user.starts_with('-') || !user.chars().all(plain) {
        return Err("has a user name that is not a plain word".into());
    }
    let (host, port) = match host_port.strip_prefix('[') {
        Some(v6) => {
            let (host, after) = v6.split_once(']').ok_or("has an unclosed `[`")?;
            (host, after.strip_prefix(':'))
        }
        None if port_allowed => match host_port.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (host_port, None),
        },
        None => (host_port, None),
    };
    let port = match port {
        None => 22,
        Some(port) => port
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or("has a port that is not between 1 and 65535")?,
    };
    // A host starting with `-` would be read as an option by `ssh`.
    if host.is_empty() || host.starts_with('-') {
        return Err("must name a host".into());
    }
    Ok(Some((parse_host(host)?, port)))
}

/// `[user@]host` of `[user@]host:path`, borg's form after scp's.
fn scp_authority(text: &str) -> Option<&str> {
    let user_end = text
        .find('@')
        .filter(|at| !text[..*at].contains(':'))
        .map_or(0, |at| at + 1);
    let rest = &text[user_end..];
    let colon = match rest.strip_prefix('[') {
        Some(v6) => v6.find("]:")? + 2,
        None => rest.find(':')?,
    };
    Some(&text[..user_end + colon])
}

// Read on Unix only, where the agent runs borg.
#[cfg_attr(not(unix), allow(dead_code))]
pub struct Borg {
    repository: String,
    password: String,
    glob: Option<String>,
    /// The program, for tests; `borg` from the fixed folders otherwise.
    #[cfg(test)]
    program: Option<std::path::PathBuf>,
}

impl std::fmt::Debug for Borg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Borg")
            .field("repository", &self.repository)
            .field("password", &(!self.password.is_empty()).then_some("set"))
            .field("glob", &self.glob)
            .finish()
    }
}

impl Borg {
    pub(crate) fn from_params(p: &mut Params<'_>, place: Place<'_>) -> Result<Self, BuildError> {
        let repository = p
            .get(REPOSITORY_PARAM)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| p.bad(REPOSITORY_PARAM, "is required"))?
            .to_owned();
        let address = parse_repository(&repository).map_err(|why| p.bad(REPOSITORY_PARAM, why))?;
        // Empty for an unencrypted repository.
        let password = p.get_raw(SECRET_PARAM).unwrap_or_default().to_owned();
        if password.len() > MAX_TEXT || password.contains('\0') {
            return Err(p.bad(SECRET_PARAM, "must be at most 1024 bytes"));
        }
        let glob =
            match p.get(GLOB_PARAM).filter(|s| !s.is_empty()) {
                None => None,
                Some(glob)
                    if glob.len() <= MAX_GLOB
                        && !glob.starts_with('-')
                        && !glob.chars().any(char::is_control) =>
                {
                    Some(glob.to_owned())
                }
                Some(_) => return Err(p.bad(
                    GLOB_PARAM,
                    "must be at most 256 bytes, without control characters, not starting with `-`",
                )),
            };
        match place {
            Place::Agent(_) | Place::Check => {}
            Place::Relay | Place::Central => {
                return Err(p.refused("borg is read by the server's own agent, not a probe"))
            }
        }
        if let Some((host, port)) = address {
            check_place(p, place, &host, port)?;
        }
        if !cfg!(unix) && !matches!(place, Place::Check) {
            return Err(BuildError::Unsupported { kind: crate::BORG });
        }
        Ok(Self {
            repository,
            password,
            glob,
            #[cfg(test)]
            program: None,
        })
    }

    /// The job's name: the series, or the whole repository.
    #[cfg_attr(not(unix), allow(dead_code))]
    fn job_name(&self) -> String {
        self.glob.clone().unwrap_or_else(|| self.repository.clone())
    }

    /// `text` without the passphrase, should borg ever quote it.
    fn scrub(&self, text: &str) -> String {
        if self.password.len() >= 3 {
            text.replace(&self.password, "***")
        } else {
            text.to_owned()
        }
    }

    #[cfg(unix)]
    async fn read(&self, cutoff: tokio::time::Instant) -> Result<Vec<Sample>, Failure> {
        #[cfg(test)]
        let program = match &self.program {
            Some(path) => path.clone(),
            None => backup::program::find("borg", &backup::program::owners())?,
        };
        #[cfg(not(test))]
        let program = backup::program::find("borg", &backup::program::owners())?;
        let env = [
            ("BORG_REPO", self.repository.as_str()),
            // Given even when empty, or borg would ask for it.
            ("BORG_PASSPHRASE", self.password.as_str()),
            // borg writes its times without their offset.
            ("TZ", "UTC"),
            // No question on a terminal there is none of.
            ("BORG_RSH", "ssh -o BatchMode=yes"),
            ("BORG_UNKNOWN_UNENCRYPTED_REPO_ACCESS_IS_OK", "yes"),
            ("BORG_RELOCATED_REPO_ACCESS_IS_OK", "no"),
        ];
        let started = std::time::Instant::now();
        let mut args = vec![
            "--log-json",
            "list",
            "--json",
            "--bypass-lock",
            "--consider-checkpoints",
            "--last",
            LISTED,
            "--format",
            "{name}{start}{end}{hostname}",
        ];
        if let Some(glob) = &self.glob {
            args.extend(["--glob-archives", glob]);
        }
        let out = backup::program::run(&program, &args, &env, cutoff).await?;
        check_exit(&out)?;
        let listed = parse_list(&out.stdout)?;
        let info = match last_complete(&listed) {
            None => None,
            Some(archive) => {
                // `::` makes it an archive of BORG_REPO, never an option.
                let name = format!("::{}", archive.name);
                let args = ["--log-json", "info", "--json", "--bypass-lock", &name];
                let out = backup::program::run(&program, &args, &env, cutoff).await?;
                check_exit(&out)?;
                Some(parse_info(&out.stdout)?)
            }
        };
        let response = started.elapsed().as_secs_f64();
        let now = unix_now();
        let mut job = job(self.job_name(), &listed, info, now)?;
        if self.glob.is_some() {
            job.labels.push(("repository", self.repository.clone()));
        }
        let mut samples = vec![
            Sample::metric("up", 1.0),
            Sample::metric("response_seconds", response),
        ];
        samples.extend(backup::samples(&[job], now));
        Ok(samples)
    }

    #[cfg(not(unix))]
    async fn read(&self, _cutoff: tokio::time::Instant) -> Result<Vec<Sample>, Failure> {
        Err(Failure::new(
            Reason::NotInstalled,
            "borg is read on Linux servers only",
        ))
    }
}

#[cfg(unix)]
fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// borg's exit codes: 0 done, 1 done with warnings, 2 and more an error.
#[cfg(unix)]
fn check_exit(out: &backup::program::Output) -> Result<(), Failure> {
    match out.code {
        Some(0 | 1) => Ok(()),
        code => Err(failure(code, &out.stderr)),
    }
}

/// Whether `name` is a checkpoint: what borg leaves of a run that did not
/// finish, `name.checkpoint` or `name.checkpoint.N`.
pub fn is_checkpoint(name: &str) -> bool {
    match name.rsplit_once(".checkpoint") {
        Some((_, "")) => true,
        Some((_, rest)) => rest
            .strip_prefix('.')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())),
        None => false,
    }
}

/// Why borg failed, from what it logged with `--log-json`: its error's
/// `msgid`, or the exception a traceback ends with.
pub fn failure(code: Option<i32>, stderr: &str) -> Failure {
    #[derive(Deserialize)]
    struct Log {
        #[serde(default)]
        levelname: String,
        #[serde(default)]
        message: String,
        #[serde(default)]
        msgid: Option<String>,
    }
    let logs: Vec<Log> = stderr
        .lines()
        .filter_map(|l| serde_json::from_str(l.trim()).ok())
        .filter(|l: &Log| l.levelname == "ERROR" || l.levelname == "CRITICAL")
        .collect();
    // A traceback names its exception on a line of its own:
    // `PermissionError: [Errno 13] Permission denied: ...`.
    let raised = logs
        .iter()
        .filter_map(|l| l.message.lines().rev().find(|t| t.contains("Error: ")))
        .next_back();
    let with_id = logs.iter().rev().find(|l| l.msgid.is_some());
    let message = match (with_id, raised) {
        (Some(log), Some(raised)) if log.msgid.as_deref() == Some("Exception") => {
            raised.trim().to_owned()
        }
        (Some(log), _) => log.message.lines().next().unwrap_or_default().to_owned(),
        (None, Some(raised)) => raised.trim().to_owned(),
        (None, None) => stderr
            .lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| match code {
                Some(code) => format!("borg exited with {code}"),
                None => "borg was stopped by a signal".into(),
            }),
    };
    let id = with_id.and_then(|l| l.msgid.as_deref()).unwrap_or_default();
    // A wrong or missing passphrase, or no key file for a `keyfile`
    // repository.
    let reason = if matches!(
        id,
        "PassphraseWrong" | "NoPassphraseFailure" | "PasscommandFailure" | "KeyfileNotFoundError"
    ) {
        Reason::Login
    } else if message.to_lowercase().contains("permission denied") {
        Reason::Permission
    } else {
        Reason::Connect
    };
    Failure::new(reason, message)
}

#[derive(Deserialize)]
struct Listing {
    archives: Vec<Archive>,
}

/// An archive as `borg list --json --format '{name}{start}{end}{hostname}'`
/// gives it.
#[derive(Debug, Deserialize)]
pub struct Archive {
    pub name: String,
    #[serde(default)]
    pub start: Option<String>,
    #[serde(default)]
    pub end: Option<String>,
    #[serde(default)]
    pub time: Option<String>,
    #[serde(default)]
    pub hostname: Option<String>,
}

/// The archives of `borg list --json`, oldest first, as borg sorts them.
pub fn parse_list(json: &[u8]) -> Result<Vec<Archive>, Failure> {
    serde_json::from_slice::<Listing>(json)
        .map(|l| l.archives)
        .map_err(|e| unexpected(&e))
}

/// What `borg info --json` says of one archive.
#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    pub ended: f64,
    pub duration: Option<f64>,
    /// Its deduplicated size: what it added to the repository.
    pub added: Option<f64>,
}

pub fn parse_info(json: &[u8]) -> Result<Info, Failure> {
    #[derive(Deserialize)]
    struct Infos {
        archives: Vec<Described>,
    }
    #[derive(Deserialize)]
    struct Described {
        end: String,
        #[serde(default)]
        duration: Option<f64>,
        #[serde(default)]
        stats: Option<Stats>,
    }
    #[derive(Deserialize)]
    struct Stats {
        #[serde(default)]
        deduplicated_size: Option<f64>,
    }
    let infos: Infos = serde_json::from_slice(json).map_err(|e| unexpected(&e))?;
    let archive = infos
        .archives
        .into_iter()
        .next()
        .ok_or_else(|| Failure::new(Reason::Protocol, "borg described no archive"))?;
    Ok(Info {
        ended: seconds(&archive.end)?,
        duration: archive.duration,
        added: archive.stats.and_then(|s| s.deduplicated_size),
    })
}

fn unexpected(e: &serde_json::Error) -> Failure {
    Failure::new(
        Reason::Protocol,
        format!("borg's answer is not what it should be: {e}"),
    )
}

/// A time as borg writes it with `TZ=UTC`: without an offset.
fn seconds(text: &str) -> Result<f64, Failure> {
    let utc = if text.ends_with('Z') || text.contains('+') {
        text.to_owned()
    } else {
        format!("{text}Z")
    };
    utc.parse::<monitorflow_common::time::Timestamp>()
        .map(|t| t.as_millisecond() as f64 / 1000.0)
        .map_err(|e| Failure::new(Reason::Protocol, format!("borg's time `{text}`: {e}")))
}

/// The newest complete archive of those listed, oldest first.
pub fn last_complete(listed: &[Archive]) -> Option<&Archive> {
    listed.iter().rev().find(|a| !is_checkpoint(&a.name))
}

/// The job named `name` from the archives listed, the newest complete
/// one's `info`, and the time `now`.
pub fn job(name: String, listed: &[Archive], info: Option<Info>, now: f64) -> Result<Job, Failure> {
    let complete = last_complete(listed);
    let newest = listed.last();
    let mut labels = Vec::new();
    if let Some(host) = complete.or(newest).and_then(|a| a.hostname.clone()) {
        labels.push(("host", host));
    }
    let success = match (complete, info) {
        (Some(archive), Some(info)) => {
            let started = archive.start.as_deref().map(seconds).transpose()?;
            Some(Run {
                outcome: Outcome::Succeeded,
                ended: info.ended,
                duration_seconds: info.duration.or(started.map(|s| info.ended - s)),
                written_bytes: info.added,
                message: None,
            })
        }
        _ => None,
    };
    // A checkpoint after the last complete archive, too old to be a run
    // still going: that run stopped.
    let mut stopped = None;
    if let Some(archive) = newest.filter(|a| is_checkpoint(&a.name)) {
        let at = archive
            .end
            .as_deref()
            .or(archive.time.as_deref())
            .map(seconds)
            .transpose()?
            .unwrap_or_default();
        if now - at > CHECKPOINT_GRACE_S {
            stopped = Some(Run {
                outcome: Outcome::Failed,
                ended: at,
                duration_seconds: None,
                written_bytes: None,
                message: Some(format!(
                    "the last run stopped before its end and left {}",
                    archive.name
                )),
            });
        }
    }
    Ok(Job {
        name,
        labels,
        last: stopped.or_else(|| success.clone()),
        last_success: success,
    })
}

#[async_trait::async_trait]
impl Sensor for Borg {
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
