//! HTTP to Wazuh (ADR-0247): the server API of the manager, with a token
//! kept until it is refused, and searches in the indexer, with the user
//! and password on each request.
//!
//! Only reads. Certificates are always checked, by the machine's
//! authorities or the fingerprint an administrator confirmed, during the
//! handshake and so before a password is sent. Redirects are not followed,
//! no proxy of the environment sees the passwords, answers have a deadline
//! and a size. Errors never carry a password or a token.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use monitorflow_common::redact::{Secret, REDACTED};
use monitorflow_common::tls::trust::{self, Trust, Verifier};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex;

/// The deadline of one request, its answer included.
pub const TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The most of an answer read; the rest is refused.
pub const MAX_ANSWER: usize = 16 << 20;
/// Agents asked for at once.
const PAGE: usize = 1000;
/// Pages read at most: a manager that never ends its list is not followed.
const MAX_PAGES: usize = 100;
/// Characters of Wazuh's own error text kept.
const ERROR_TEXT: usize = 300;
/// The fields read of an agent.
const AGENT_FIELDS: &str =
    "id,name,ip,registerIP,status,version,lastKeepAlive,dateAdd,os.platform,group";

/// Why Wazuh could not be read, for the web interface to say in the
/// reader's language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhReason)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Nothing answered at the address.
    Connect,
    /// No answer in time.
    Timeout,
    /// The certificate is not trusted, or it changed.
    Certificate,
    /// The user or password was refused.
    Login,
    /// The account may not read what is asked.
    Permission,
    /// The account sees no agent: its role is missing the right to.
    NoAgents,
    /// Something else answered, or Wazuh failed.
    Answer,
    /// The stored password does not open and must be entered again.
    Secret,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connect => "connect",
            Self::Timeout => "timeout",
            Self::Certificate => "certificate",
            Self::Login => "login",
            Self::Permission => "permission",
            Self::NoAgents => "no_agents",
            Self::Answer => "answer",
            Self::Secret => "secret",
        }
    }
}

/// A failure in plain words, safe to show and to log.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct WazuhError {
    pub reason: Reason,
    pub message: String,
}

impl WazuhError {
    pub fn new(reason: Reason, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
        }
    }
}

/// One of the two services and the account that reads it.
#[derive(Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// Like `https://wazuh.example.com:55000`, without a trailing slash.
    pub url: String,
    pub user: String,
    pub password: Secret,
    /// `AB:CD:…`, of a certificate the machine's authorities do not trust.
    pub fingerprint: Option<String>,
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Endpoint")
            .field("url", &self.url)
            .field("user", &self.user)
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

/// The certificate a service showed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhCertificate)]
pub struct Certificate {
    /// Its SHA-256 fingerprint, to send back as `fingerprint` to trust it.
    pub fingerprint: String,
    /// Its common name.
    pub subject: String,
    /// When it expires, in Unix seconds; 0 when it does not say.
    pub expires_at: i64,
    /// Whether the central server's authorities trust it for this address.
    pub trusted: bool,
}

/// A client of one endpoint.
struct Http {
    endpoint: Endpoint,
    http: reqwest::Client,
    verifier: Arc<Verifier>,
}

impl Http {
    fn new(endpoint: Endpoint, timeout: Duration) -> Result<Self, WazuhError> {
        let refused = |e: String| {
            WazuhError::new(
                Reason::Answer,
                format!("cannot prepare the connection: {e}"),
            )
        };
        let pin = match &endpoint.fingerprint {
            None => None,
            Some(text) => Some(trust::parse_fingerprint(text).ok_or_else(|| {
                WazuhError::new(
                    Reason::Certificate,
                    "the fingerprint is not a SHA-256 fingerprint",
                )
            })?),
        };
        let verifier = Verifier::new(trust::roots(), Trust::Verify(pin)).map_err(refused)?;
        let config = verifier.config().map_err(refused)?;
        let http = reqwest::Client::builder()
            .use_preconfigured_tls(config)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .https_only(true)
            .timeout(timeout)
            .connect_timeout(CONNECT_TIMEOUT.min(timeout))
            .user_agent(concat!("MonitorFlow/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| refused(e.to_string()))?;
        Ok(Self {
            endpoint,
            http,
            verifier,
        })
    }

    fn host(&self) -> String {
        crate::integrations::host(&self.endpoint.url)
    }

    /// Why a request got no answer.
    fn failure(&self, error: &reqwest::Error) -> WazuhError {
        let host = self.host();
        if error.is_timeout() {
            WazuhError::new(Reason::Timeout, format!("no answer from {host} in time"))
        } else if let Some(text) = self.verifier.failure() {
            WazuhError::new(Reason::Certificate, format!("{host}: {text}"))
        } else if error.is_connect() {
            WazuhError::new(Reason::Connect, format!("could not connect to {host}"))
        } else {
            WazuhError::new(Reason::Connect, format!("the connection to {host} broke"))
        }
    }

    /// The status and body of `request`.
    async fn send(&self, request: reqwest::RequestBuilder) -> Result<(u16, Vec<u8>), WazuhError> {
        let mut response = request.send().await.map_err(|e| self.failure(&e))?;
        let status = response.status().as_u16();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| self.failure(&e))? {
            if body.len() + chunk.len() > MAX_ANSWER {
                return Err(WazuhError::new(
                    Reason::Answer,
                    format!(
                        "{} sent an answer larger than {} MiB",
                        self.host(),
                        MAX_ANSWER >> 20
                    ),
                ));
            }
            body.extend_from_slice(&chunk);
        }
        Ok((status, body))
    }

    /// An answer that is not a success, `what` saying what was asked.
    fn refusal(&self, what: &str, status: u16, body: &[u8]) -> WazuhError {
        let reason = match status {
            401 => Reason::Login,
            403 => Reason::Permission,
            _ => Reason::Answer,
        };
        let text = self.scrub(&error_text(body));
        let host = self.host();
        WazuhError::new(
            reason,
            if text.is_empty() {
                format!("{host} answered {status} to {what}")
            } else {
                format!("{host} answered {status} to {what}: {text}")
            },
        )
    }

    /// `text` without the password, should Wazuh echo it.
    fn scrub(&self, text: &str) -> String {
        let secret = self.endpoint.password.expose();
        if secret.is_empty() {
            text.to_owned()
        } else {
            text.replace(secret, REDACTED)
        }
    }

    fn json(&self, what: &str, body: &[u8]) -> Result<Value, WazuhError> {
        serde_json::from_slice(body).map_err(|_| {
            WazuhError::new(
                Reason::Answer,
                format!(
                    "{} did not answer {what} in JSON: is it Wazuh?",
                    self.host()
                ),
            )
        })
    }

    fn certificate(&self) -> Option<Certificate> {
        self.verifier.seen().map(|seen| Certificate {
            fingerprint: trust::show_fingerprint(&seen.fingerprint),
            subject: seen.subject,
            expires_at: seen.not_after,
            trusted: seen.trusted,
        })
    }
}

/// Wazuh's words for a refusal, on one line and cut short: `detail` or
/// `title` of the server API, `error.reason` of the indexer. Text that is
/// not JSON is left out: it is some other server's page.
fn error_text(body: &[u8]) -> String {
    let Ok(json) = serde_json::from_slice::<Value>(body) else {
        return String::new();
    };
    let text = ["/detail", "/error/reason", "/message", "/title"]
        .iter()
        .find_map(|p| json.pointer(p).and_then(Value::as_str))
        .unwrap_or_default();
    one_line(text, ERROR_TEXT)
}

/// `text` without control characters, at most `max` characters.
pub(super) fn one_line(text: &str, max: usize) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// An agent as the server API lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Agent {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub ip: Option<String>,
    #[serde(default, rename = "registerIP")]
    pub register_ip: Option<String>,
    /// `active`, `disconnected`, `never_connected` or `pending`.
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default, rename = "lastKeepAlive")]
    pub last_keep_alive: Option<String>,
    #[serde(default)]
    pub os: Os,
    #[serde(default)]
    pub group: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Os {
    #[serde(default)]
    pub platform: Option<String>,
}

/// The server API of a Wazuh manager.
pub struct ServerApi {
    http: Http,
    /// Kept until it is refused: its life is a setting of Wazuh, and a
    /// changed role ends it early.
    token: Mutex<Option<Secret>>,
}

impl ServerApi {
    pub fn new(endpoint: Endpoint) -> Result<Self, WazuhError> {
        Self::with_timeout(endpoint, TIMEOUT)
    }

    pub fn with_timeout(endpoint: Endpoint, timeout: Duration) -> Result<Self, WazuhError> {
        Ok(Self {
            http: Http::new(endpoint, timeout)?,
            token: Mutex::new(None),
        })
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.http.endpoint
    }

    /// The certificate of the last handshake.
    pub fn certificate(&self) -> Option<Certificate> {
        self.http.certificate()
    }

    async fn sign_in(&self) -> Result<Secret, WazuhError> {
        let endpoint = &self.http.endpoint;
        let request = self
            .http
            .http
            .post(format!(
                "{}/security/user/authenticate?raw=true",
                endpoint.url
            ))
            .basic_auth(&endpoint.user, Some(endpoint.password.expose()));
        let (status, body) = self.http.send(request).await?;
        if status != 200 {
            return Err(self.http.refusal("the sign-in", status, &body));
        }
        // A JWT: three parts of base64url. Anything else is not Wazuh.
        let token = String::from_utf8(body).unwrap_or_default();
        let token = token.trim();
        let valid = token.split('.').count() == 3
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.=".contains(&b));
        if !valid {
            return Err(WazuhError::new(
                Reason::Answer,
                format!(
                    "{} answered the sign-in without a token: is it a Wazuh server API?",
                    self.http.host()
                ),
            ));
        }
        Ok(Secret::new(token))
    }

    /// The JSON answer of a `GET`. A refused token is asked again once.
    async fn get(&self, what: &str, path: &str) -> Result<Value, WazuhError> {
        let mut kept = self.token.lock().await;
        for fresh in [false, true] {
            let (token, asked) = match kept.as_ref() {
                Some(token) if !fresh => (token.clone(), false),
                _ => {
                    let token = self.sign_in().await?;
                    *kept = Some(token.clone());
                    (token, true)
                }
            };
            let request = self
                .http
                .http
                .get(format!("{}{path}", self.http.endpoint.url))
                .bearer_auth(token.expose());
            let (status, body) = self.http.send(request).await?;
            match status {
                200 => return self.http.json(what, &body),
                401 if !asked => *kept = None,
                _ => {
                    *kept = None;
                    return Err(self.http.refusal(what, status, &body));
                }
            }
        }
        Err(WazuhError::new(
            Reason::Login,
            format!("{} refused its own token", self.http.host()),
        ))
    }

    /// The version of the server API, like `4.14.12`.
    pub async fn version(&self) -> Result<String, WazuhError> {
        let answer = self.get("its version", "/").await?;
        let host = self.http.host();
        let version = answer
            .pointer("/data/api_version")
            .and_then(Value::as_str)
            .map(|v| one_line(v, 32))
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                WazuhError::new(
                    Reason::Answer,
                    format!("{host} does not say which Wazuh it is"),
                )
            })?;
        if generation(&version).is_none() {
            return Err(WazuhError::new(
                Reason::Answer,
                format!("{host} runs Wazuh {version}; MonitorFlow reads 4.x and 5.x"),
            ));
        }
        Ok(version)
    }

    /// Every agent the account may read. None at all is an error: Wazuh
    /// answers an account without the right to read agents with an empty
    /// list, which must not pass for "nothing to see".
    pub async fn agents(&self) -> Result<Vec<Agent>, WazuhError> {
        let mut agents: Vec<Agent> = Vec::new();
        for page in 0..MAX_PAGES {
            let path = format!(
                "/agents?limit={PAGE}&offset={}&sort=%2Bid&select={AGENT_FIELDS}",
                page * PAGE
            );
            let mut answer = self.get("the list of agents", &path).await?;
            let malformed = || {
                WazuhError::new(
                    Reason::Answer,
                    format!(
                        "{} answered the list of agents in an unknown form",
                        self.http.host()
                    ),
                )
            };
            let total = answer
                .pointer("/data/total_affected_items")
                .and_then(Value::as_u64)
                .ok_or_else(malformed)?;
            let items = answer
                .pointer_mut("/data/affected_items")
                .map(Value::take)
                .ok_or_else(malformed)?;
            let items: Vec<Agent> = serde_json::from_value(items).map_err(|_| malformed())?;
            let last = items.len() < PAGE;
            agents.extend(items);
            if last || agents.len() as u64 >= total {
                break;
            }
        }
        if agents.is_empty() {
            return Err(WazuhError::new(
                Reason::NoAgents,
                format!(
                    "{} shows this account no agent: give its role the policy agents_read_agents",
                    self.http.host()
                ),
            ));
        }
        Ok(agents)
    }
}

/// The two families of field and index names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Generation {
    /// 4.x: alerts with a numeric level.
    V4,
    /// 5.x: findings with a named level, under `wazuh.`.
    V5,
}

/// The generation of `version`; `None` for one MonitorFlow does not know.
pub fn generation(version: &str) -> Option<Generation> {
    match version.trim_start_matches('v').split('.').next()? {
        "4" => Some(Generation::V4),
        "5" => Some(Generation::V5),
        _ => None,
    }
}

/// The Wazuh indexer.
pub struct Indexer {
    http: Http,
}

impl Indexer {
    pub fn new(endpoint: Endpoint) -> Result<Self, WazuhError> {
        Self::with_timeout(endpoint, TIMEOUT)
    }

    pub fn with_timeout(endpoint: Endpoint, timeout: Duration) -> Result<Self, WazuhError> {
        Ok(Self {
            http: Http::new(endpoint, timeout)?,
        })
    }

    pub fn certificate(&self) -> Option<Certificate> {
        self.http.certificate()
    }

    /// The answer to a search in `index`. A partial one is an error: a
    /// count of half the shards reads as an improvement.
    pub async fn search(&self, index: &str, query: &Value) -> Result<Value, WazuhError> {
        let endpoint = &self.http.endpoint;
        let request = self
            .http
            .http
            .post(format!(
                "{}/{index}/_search?ignore_unavailable=true&allow_no_indices=true",
                endpoint.url
            ))
            .basic_auth(&endpoint.user, Some(endpoint.password.expose()))
            .json(query);
        let (status, body) = self.http.send(request).await?;
        if status != 200 {
            return Err(self.http.refusal("a search", status, &body));
        }
        let answer = self.http.json("a search", &body)?;
        let partial = answer["timed_out"].as_bool() == Some(true)
            || answer["_shards"]["failed"].as_u64().unwrap_or(0) > 0;
        if partial || !answer["hits"].is_object() {
            return Err(WazuhError::new(
                Reason::Answer,
                format!("{} answered a search only in part", self.http.host()),
            ));
        }
        Ok(answer)
    }
}

/// `url` checked and in the form stored: https, a host, no user, password,
/// query, fragment or path; `default_port` when it names none. The error
/// is a sentence for the form.
pub fn normalize_url(url: &str, default_port: u16) -> Result<String, String> {
    let url = url.trim();
    let example = format!("https://wazuh.example.com:{default_port}");
    // "wazuh.example.com:55000" would read as a scheme.
    let full = if url.contains("://") {
        url.to_owned()
    } else {
        format!("https://{url}")
    };
    let parsed = reqwest::Url::parse(&full)
        .ok()
        .filter(|u| u.host_str().is_some() && url.len() <= 2048 && !url.is_empty())
        .ok_or_else(|| format!("Enter a full address, like {example}."))?;
    if parsed.scheme() != "https" {
        return Err(format!(
            "Wazuh answers over https: enter an address like {example}."
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Put no user or password in the address.".into());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() || parsed.path() != "/" {
        return Err(format!(
            "Enter only the address and the port, like {example}."
        ));
    }
    // reqwest drops 443, https's own port: it was typed if it is there.
    let typed_443 = full.trim_end_matches('/').ends_with(":443");
    let port = parsed
        .port()
        .unwrap_or(if typed_443 { 443 } else { default_port });
    let host = parsed.host_str().unwrap_or_default();
    Ok(format!("https://{host}:{port}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_take_their_port_and_nothing_else() {
        let ok = |url: &str| normalize_url(url, 55000).unwrap();
        assert_eq!(ok(" wazuh.example.com "), "https://wazuh.example.com:55000");
        assert_eq!(
            ok("wazuh.example.com:9443"),
            "https://wazuh.example.com:9443"
        );
        assert_eq!(ok("https://192.0.2.10:55000/"), "https://192.0.2.10:55000");
        assert_eq!(
            ok("https://wazuh.example.com:443"),
            "https://wazuh.example.com:443"
        );
        assert_eq!(ok("https://[2001:db8::1]"), "https://[2001:db8::1]:55000");
        for bad in [
            "",
            "http://wazuh.example.com",
            "https://user:secret@wazuh.example.com",
            "https://wazuh.example.com/api",
            "https://wazuh.example.com?x=1",
            "ftp://wazuh.example.com",
        ] {
            let error = normalize_url(bad, 55000).unwrap_err();
            assert!(!error.contains("secret"), "{error}");
        }
    }

    #[test]
    fn versions_have_a_generation() {
        assert_eq!(generation("4.14.12"), Some(Generation::V4));
        assert_eq!(generation("v5.0.0"), Some(Generation::V5));
        assert_eq!(generation("6.0.0"), None);
        assert_eq!(generation(""), None);
    }

    #[test]
    fn refusals_are_one_short_line_of_wazuh() {
        assert_eq!(
            error_text(br#"{"title":"Unauthorized","detail":"Invalid credentials"}"#),
            "Invalid credentials"
        );
        assert_eq!(
            error_text(br#"{"error":{"reason":"no permissions\nfor x"},"status":403}"#),
            "no permissions for x"
        );
        assert_eq!(error_text(b"<html>proxy</html>"), "");
        assert_eq!(
            error_text(format!(r#"{{"detail":"{}"}}"#, "x".repeat(9000)).as_bytes()).len(),
            ERROR_TEXT
        );
    }

    #[test]
    fn debug_output_hides_the_password() {
        let endpoint = Endpoint {
            url: "https://wazuh.example.com:55000".into(),
            user: "monitorflow".into(),
            password: Secret::new("hunter2hunter2"),
            fingerprint: None,
        };
        assert!(!format!("{endpoint:?}").contains("hunter2"));
    }

    #[test]
    fn agents_read_what_both_generations_list() {
        // 4.14.12's manager as agent 000, then 5.0.0's first agent.
        let agents: Vec<Agent> = serde_json::from_str(
            r#"[{"os":{"platform":"amzn"},"ip":"127.0.0.1","lastKeepAlive":"9999-12-31T23:59:59+00:00","version":"Wazuh v4.14.12","status":"active","name":"wazuh.manager","dateAdd":"2026-12-24T05:03:30+00:00","registerIP":"127.0.0.1","id":"000"},
                {"os":{"platform":"debian"},"status":"active","lastKeepAlive":"2026-12-24T05:06:40+00:00","name":"web-01","id":"001","ip":"192.0.2.4","group":["default"],"registerIP":"any","version":"v5.0.0"},
                {"id":"002","name":"new","status":"never_connected","registerIP":"any"}]"#,
        )
        .unwrap();
        assert_eq!(agents[0].id, "000");
        assert_eq!(agents[1].group, ["default"]);
        assert_eq!(agents[1].os.platform.as_deref(), Some("debian"));
        assert_eq!(agents[2].last_keep_alive, None);
    }
}
