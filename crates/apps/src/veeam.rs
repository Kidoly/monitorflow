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
use std::sync::Arc;
use std::time::{Duration, Instant};

use monitorflow_common::tls::trust::{self, Trust, Verifier};
use monitorflow_sensors::port::{parse_host, Host};
use monitorflow_sensors::{BuildError, Sample, Sensor, SensorError};
use serde::de::DeserializeOwned;
use serde::Deserialize;

use crate::backup::{self, Job, Outcome, Run};
use crate::{check_place, down, within, Failure, Params, Place, Reason, SECRET_PARAM};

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

/// Veeam's REST API listens here on the backup server.
pub const DEFAULT_PORT: u16 = 9419;
pub const FINGERPRINT_PARAM: &str = "fingerprint";
/// The revision asked for: that of Veeam Backup & Replication 12.0, which
/// 12.1 to 13 still answer.
const API_VERSION: &str = "1.1-rev0";
/// Most a collection reads from the API.
const BUDGET: usize = 32 << 20;
/// Items per page, and pages per list at most.
const PAGE: usize = 500;
const MAX_PAGES: usize = 20;
/// How far back sessions are read: a week, and a day of slack.
const SESSION_DAYS: i64 = 8;
/// Sessions read alone for their size, at most: one per job.
const MAX_SIZES: usize = 200;
const MAX_TEXT: usize = 1024;

pub struct Veeam {
    base: String,
    /// Empty until a person enters the account, as an imported check has
    /// none (ADR-0146): the check then says so without connecting.
    user: String,
    password: String,
    http: reqwest::Client,
    verifier: Arc<Verifier>,
}

impl std::fmt::Debug for Veeam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Veeam")
            .field("base", &self.base)
            .field("user", &self.user)
            .field("password", &(!self.password.is_empty()).then_some("set"))
            .finish()
    }
}

impl Veeam {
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
        let user = p.get("user").unwrap_or_default().to_owned();
        if user.len() > 256 || user.chars().any(char::is_control) {
            return Err(p.bad("user", "must be at most 256 characters"));
        }
        let password = p.get_raw(SECRET_PARAM).unwrap_or_default().to_owned();
        if password.len() > MAX_TEXT || password.contains('\0') {
            return Err(p.bad(SECRET_PARAM, "must be at most 1024 bytes"));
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
            Host::Ip(std::net::IpAddr::V6(ip)) => format!("https://[{ip}]:{port}"),
            Host::Ip(ip) => format!("https://{ip}:{port}"),
            Host::Name(name) => format!("https://{name}:{port}"),
        };
        // The machine's roots and the name, or the pinned certificate,
        // checked during the handshake: the password never reaches another.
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
            // A proxy of the environment would see the password, and a
            // redirect would take it elsewhere.
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            // Nothing is kept between collections (ADR-0183).
            .pool_max_idle_per_host(0)
            .connect_timeout(Duration::from_secs(10))
            .https_only(true)
            .build()
            .map_err(|e| p.refused(format!("cannot prepare its HTTP client: {e}")))?;
        Ok(Self {
            base,
            user,
            password,
            http,
            verifier,
        })
    }

    /// `text` without the password, should an error ever quote it.
    fn scrub(&self, text: &str) -> String {
        if self.password.len() >= 3 {
            text.replace(&self.password, "***")
        } else {
            text.to_owned()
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

    /// The body of `response`, within what is left of `budget`.
    async fn body(
        &self,
        mut response: reqwest::Response,
        budget: &mut usize,
    ) -> Result<Vec<u8>, Failure> {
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
        Ok(body)
    }

    /// Signs in: a bearer token for this collection.
    async fn sign_in(&self, budget: &mut usize) -> Result<String, Failure> {
        #[derive(Deserialize)]
        struct Token {
            access_token: String,
        }
        if self.user.is_empty() || self.password.is_empty() {
            return Err(Failure::new(
                Reason::Login,
                "no account given: enter the user name and password of a Veeam Backup Viewer account on the check",
            ));
        }
        let response = self
            .http
            .post(format!("{}/api/oauth2/token", self.base))
            .header("x-api-version", API_VERSION)
            .form(&[
                ("grant_type", "password"),
                ("username", self.user.as_str()),
                ("password", self.password.as_str()),
            ])
            .send()
            .await
            .map_err(|e| self.failure(e))?;
        let status = response.status().as_u16();
        let body = self.body(response, budget).await?;
        match status {
            200 => read::<Token>(&body).map(|t| t.access_token),
            400 | 401 => Err(Failure::new(
                Reason::Login,
                format!(
                    "Veeam refused the account ({status}: {}): check its name, as DOMAIN\\name or name@domain, and its password",
                    said(&body)
                ),
            )),
            403 => Err(Failure::new(
                Reason::Permission,
                format!("the account may not use the REST API (403: {})", said(&body)),
            )),
            status => Err(Failure::new(
                Reason::Protocol,
                format!("the server answered {status} to its sign-in: {}", said(&body)),
            )),
        }
    }

    /// `GET path` with `query`.
    async fn get<T: DeserializeOwned>(
        &self,
        token: &str,
        path: &str,
        query: &[(&str, String)],
        budget: &mut usize,
    ) -> Result<T, Failure> {
        let response = self
            .http
            .get(format!("{}{path}", self.base))
            .query(query)
            .header("x-api-version", API_VERSION)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| self.failure(e))?;
        let status = response.status().as_u16();
        let body = self.body(response, budget).await?;
        match status {
            200 => read(&body),
            401 => Err(Failure::new(
                Reason::Login,
                format!(
                    "Veeam refused the session's token on {path} (401: {})",
                    said(&body)
                ),
            )),
            403 => Err(Failure::new(
                Reason::Permission,
                format!(
                    "the account may not read {path} (403: {}): give it the Backup Viewer role",
                    said(&body)
                ),
            )),
            status => Err(Failure::new(
                Reason::Protocol,
                format!("the server answered {status} to {path}: {}", said(&body)),
            )),
        }
    }

    /// Every page of the list at `path`, up to [`MAX_PAGES`].
    async fn list<T: DeserializeOwned>(
        &self,
        token: &str,
        path: &str,
        filters: &[(&str, String)],
        budget: &mut usize,
    ) -> Result<Vec<T>, Failure> {
        let mut out = Vec::new();
        for page in 0..MAX_PAGES {
            let mut query = filters.to_vec();
            query.push(("skip", (page * PAGE).to_string()));
            query.push(("limit", PAGE.to_string()));
            let got: Page<T> = self.get(token, path, &query, budget).await?;
            let count = got.data.len();
            out.extend(got.data);
            let total = got.pagination.and_then(|p| p.total).map(|t| t as usize);
            if count < PAGE || total.is_some_and(|t| out.len() >= t) {
                break;
            }
        }
        Ok(out)
    }

    async fn read(&self) -> Result<Vec<Sample>, Failure> {
        let started = Instant::now();
        let mut budget = BUDGET;
        let token = self.sign_in(&mut budget).await?;
        let read = self.collect(&token, &mut budget).await;
        // The session ends with the collection, whatever it gave.
        let _ = self
            .http
            .post(format!("{}/api/oauth2/logout", self.base))
            .header("x-api-version", API_VERSION)
            .bearer_auth(&token)
            .send()
            .await;
        let (jobs, now) = read?;
        let mut samples = vec![
            Sample::metric("up", 1.0),
            Sample::metric("response_seconds", started.elapsed().as_secs_f64()),
        ];
        samples.extend(backup::samples(&jobs, now));
        Ok(samples)
    }

    /// The jobs, read at the returned time (Unix seconds).
    async fn collect(&self, token: &str, budget: &mut usize) -> Result<(Vec<Job>, f64), Failure> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let states: Vec<JobState> = self.list(token, "/api/v1/jobs/states", &[], budget).await?;
        let since = monitorflow_common::time::Timestamp::from_second(now - SESSION_DAYS * 86_400)
            .map_err(|e| Failure::new(Reason::Protocol, e.to_string()))?
            .rfc3339_seconds();
        let sessions: Vec<Session> = self
            .list(
                token,
                "/api/v1/sessions",
                &[("createdAfterFilter", since)],
                budget,
            )
            .await?;
        let runs = runs(&sessions)?;
        let mut written = BTreeMap::new();
        let successes = runs.values().filter_map(|(_, success)| success.as_ref());
        for (id, _) in successes.take(MAX_SIZES) {
            // A session removed since, or an older API without sizes:
            // the job's size is left out, not the whole check.
            let path = format!("/api/v1/sessions/{id}");
            if let Ok(detail) = self.get::<SessionDetail>(token, &path, &[], budget).await {
                if let Some(size) = detail.progress.and_then(|p| p.transferred_size) {
                    written.insert(id.clone(), size);
                }
            }
        }
        Ok((jobs(&states, &runs, &written)?, now as f64))
    }
}

/// The first line of an error's body, as Veeam writes it.
fn said(body: &[u8]) -> String {
    #[derive(Deserialize)]
    struct Error {
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        error_description: Option<String>,
    }
    if let Ok(error) = serde_json::from_slice::<Error>(body) {
        if let Some(text) = error.message.or(error.error_description) {
            return text.chars().take(200).collect();
        }
    }
    let text = String::from_utf8_lossy(body);
    text.lines()
        .next()
        .unwrap_or_default()
        .trim()
        .chars()
        .take(200)
        .collect()
}

#[async_trait::async_trait]
impl Sensor for Veeam {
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
