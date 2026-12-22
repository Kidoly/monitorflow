//! The kinds of check the AI may suggest (ADR-0239): what an agent runs
//! on the server itself, with the parameters a person fills and the
//! metrics an alert can watch. Scripts are left out, as they run what
//! they name, and so are the checks only a probe runs.

use monitorflow_apps::templates::{self, Template};
use serde_json::{Map, Value};

/// The operating system of a server, which some kinds need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    Windows,
}

impl Os {
    /// From `servers.os_family`; a server not heard from yet counts as
    /// Linux, like most.
    pub fn of(family: Option<&str>) -> Self {
        match family {
            Some("windows") => Self::Windows,
            _ => Self::Linux,
        }
    }
}

/// Parameters never taken from the AI: a person enters them. restic's
/// storage account and key are credentials like a user and password.
pub const SECRETS: [&str; 7] = [
    "password",
    "token",
    "ca_certificate",
    "username",
    "user",
    "storage_user",
    "storage_key",
];

/// A kind built into the agent.
struct Base {
    kind: &'static str,
    what: &'static str,
    os: Option<Os>,
    /// Name and what it holds.
    params: &'static [(&'static str, &'static str)],
    /// The parameter the check's name is made from.
    name_from: &'static str,
    prefix: &'static str,
    /// Suffix and what it measures.
    metrics: &'static [(&'static str, &'static str)],
}

const BASE: &[Base] = &[
    Base {
        kind: "systemd",
        what: "systemd services",
        os: Some(Os::Linux),
        params: &[("units", "unit names, comma-separated, like `nginx.service`")],
        name_from: "units",
        prefix: "service",
        metrics: &[
            ("active", "1 while the unit is active, else 0"),
            ("failed", "1 while the unit has failed"),
            ("restarts", "restarts since boot"),
        ],
    },
    Base {
        kind: "windows_service",
        what: "Windows services",
        os: Some(Os::Windows),
        params: &[("services", "service names, comma-separated, like `W3SVC`")],
        name_from: "services",
        prefix: "service",
        metrics: &[
            ("active", "1 while the service runs, else 0"),
            ("failed", "1 while the service has stopped on an error"),
        ],
    },
    Base {
        kind: "port",
        what: "a TCP port answering",
        os: None,
        params: &[
            ("port", "the port number"),
            ("host", "the address to connect to, `127.0.0.1` by default"),
        ],
        name_from: "port",
        prefix: "port",
        metrics: &[
            ("up", "1 while the port accepts connections, else 0"),
            ("connect_seconds", "time to connect"),
        ],
    },
    Base {
        kind: "log",
        what: "lines of a log file",
        os: None,
        params: &[
            ("path", "the file's absolute path"),
            ("pattern", "a regular expression of the lines to count"),
            ("exclude", "a regular expression of lines to leave out"),
        ],
        name_from: "path",
        prefix: "log",
        metrics: &[("matches", "matching lines since the last run")],
    },
    Base {
        kind: "eventlog",
        what: "events of a Windows event log",
        os: Some(Os::Windows),
        params: &[
            ("channel", "the log, like `System` or `Application`"),
            ("providers", "sources, comma-separated"),
            (
                "levels",
                "comma-separated among critical, error, warning, information",
            ),
            ("event_ids", "event IDs, comma-separated"),
        ],
        name_from: "channel",
        prefix: "eventlog",
        metrics: &[("matches", "matching events since the last run")],
    },
    Base {
        kind: monitorflow_webcheck::KIND,
        what: "a website, from the server",
        os: None,
        params: &[
            ("url", "the page's address, `https://` or `http://`"),
            ("contains", "text the page must contain"),
            ("status", "the expected status codes, `200-299` by default"),
        ],
        name_from: "url",
        prefix: "http",
        metrics: &[
            ("up", "1 while the page answers as expected, else 0"),
            ("response_seconds", "time to answer"),
            ("cert_days_left", "days before the certificate expires"),
        ],
    },
];

/// A kind of the catalogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Base(&'static str),
    App(&'static str),
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Base(kind) | Self::App(kind) => kind,
        }
    }

    /// Whether an alert can watch `suffix` of this kind's checks.
    pub fn measures(self, suffix: &str) -> bool {
        match self {
            Self::Base(kind) => base(kind).metrics.iter().any(|(s, _)| *s == suffix),
            Self::App(kind) => app(kind).metrics.iter().any(|m| m.suffix == suffix),
        }
    }
}

fn base(kind: &str) -> &'static Base {
    BASE.iter()
        .find(|b| b.kind == kind)
        .expect("a base kind of the catalogue")
}

fn app(kind: &str) -> &'static Template {
    templates::of(kind).expect("a template of the catalogue")
}

/// The application templates an agent runs.
fn apps() -> impl Iterator<Item = &'static Template> {
    templates::TEMPLATES.iter().filter(|t| t.runs != "probe")
}

/// `kind` when the AI may suggest it for a server running `os`.
pub fn find(kind: &str, os: Os) -> Option<Kind> {
    if let Some(b) = BASE.iter().find(|b| b.kind == kind) {
        return b.os.is_none_or(|o| o == os).then_some(Kind::Base(b.kind));
    }
    apps().find(|t| t.kind == kind).map(|t| Kind::App(t.kind))
}

/// The catalogue for a server running `os`, as the AI reads it.
pub fn describe(os: Os) -> String {
    let mut out = String::new();
    for b in BASE.iter().filter(|b| b.os.is_none_or(|o| o == os)) {
        out.push_str(&format!("- `{}`: {}.\n  Parameters:", b.kind, b.what));
        for (name, what) in b.params {
            out.push_str(&format!(" `{name}` ({what});"));
        }
        out.push_str("\n  Metrics:");
        for (suffix, what) in b.metrics {
            out.push_str(&format!(" `{suffix}` ({what});"));
        }
        out.push('\n');
    }
    for t in apps() {
        out.push_str(&format!("- `{}`: {}.\n  Parameters:", t.kind, t.title));
        for p in t.params.iter().filter(|p| !SECRETS.contains(&p.name)) {
            out.push_str(&format!(" `{}` ({});", p.name, p.description));
        }
        out.push_str("\n  Metrics:");
        for m in t.metrics {
            out.push_str(&format!(" `{}` ({});", m.suffix, m.description));
        }
        out.push('\n');
    }
    out
}

/// The name of a new check, as the web interface's Add a check makes
/// it: `service_nginx`, `port_5432`, `http_shop_example_com`, or the
/// kind alone for an application.
pub fn check_name(kind: Kind, params: &Map<String, Value>) -> String {
    let Kind::Base(kind) = kind else {
        return kind.name().to_owned();
    };
    let b = base(kind);
    let value = text(params, b.name_from);
    let mut parts = vec![if b.kind == monitorflow_webcheck::KIND {
        slug(&host_of(&value))
    } else {
        slug(&value)
    }];
    let host = text(params, "host");
    if b.kind == "port" && !host.is_empty() && !LOCAL_HOSTS.contains(&host.as_str()) {
        parts.push(slug(&host));
    }
    let mut name = b.prefix.to_owned();
    for part in parts.into_iter().filter(|p| !p.is_empty()) {
        name.push('_');
        name.push_str(&part);
    }
    name.truncate(monitorflow_sensors::validate::MAX_NAME_LEN);
    name.trim_end_matches('_').to_owned()
}

const LOCAL_HOSTS: &[&str] = &["127.0.0.1", "localhost", "::1", "[::1]"];

fn text(params: &Map<String, Value>, key: &str) -> String {
    match params.get(key) {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// `host:port` of a URL, without the user.
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
        .to_owned()
}

/// Lowercase letters, digits and `_` of the last part of `text`, without
/// a known file extension.
fn slug(text: &str) -> String {
    let last = text.rsplit(['/', '\\']).next().unwrap_or_default();
    let lower = last.to_lowercase();
    let stem = [".service", ".log", ".sh", ".ps1"]
        .iter()
        .find_map(|ext| lower.strip_suffix(ext))
        .unwrap_or(&lower);
    let mut out = String::new();
    for c in stem.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_owned()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn params(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn kinds_follow_the_servers_system() {
        assert_eq!(find("systemd", Os::Linux), Some(Kind::Base("systemd")));
        assert_eq!(find("systemd", Os::Windows), None);
        assert_eq!(find("eventlog", Os::Linux), None);
        assert_eq!(find("port", Os::Windows), Some(Kind::Base("port")));
        assert_eq!(find("postgresql", Os::Linux), Some(Kind::App("postgresql")));
        // A script runs what it names; a probe's kind is not the agent's.
        for kind in ["script", "kubernetes", "ping", "cpu", "nonsense"] {
            assert_eq!(find(kind, Os::Linux), None, "{kind}");
        }
        assert_eq!(Os::of(Some("windows")), Os::Windows);
        assert_eq!(Os::of(None), Os::Linux);
    }

    #[test]
    fn alerts_watch_what_the_kind_measures() {
        assert!(Kind::Base("systemd").measures("active"));
        assert!(!Kind::Base("systemd").measures("up"));
        assert!(Kind::App("postgresql").measures("up"));
        assert!(!Kind::App("postgresql").measures("active"));
    }

    #[test]
    fn names_are_made_as_the_web_interface_makes_them() {
        let name = |kind, value| check_name(find(kind, Os::Linux).unwrap(), &params(value));
        assert_eq!(
            name("systemd", json!({"units": "nginx.service"})),
            "service_nginx"
        );
        assert_eq!(name("port", json!({"port": "5432"})), "port_5432");
        assert_eq!(
            name("port", json!({"port": 2049, "host": "nas.example.com"})),
            "port_2049_nas_example_com"
        );
        assert_eq!(
            name("log", json!({"path": "/var/log/app/Error.log"})),
            "log_error"
        );
        assert_eq!(
            name(
                "http",
                json!({"url": "https://alice@shop.example.com:8443/health"})
            ),
            "http_shop_example_com_8443"
        );
        assert_eq!(name("redis", json!({"port": "6379"})), "redis");
        let long = "x".repeat(100);
        assert_eq!(name("systemd", json!({ "units": long })).len(), 64);
    }

    #[test]
    fn the_description_leaves_secrets_and_other_systems_out() {
        let linux = describe(Os::Linux);
        assert!(linux.contains("`systemd`") && linux.contains("`postgresql`"));
        assert!(!linux.contains("`eventlog`") && !linux.contains("`script`"));
        assert!(!linux.contains("`password`") && !linux.contains("`token`"));
        assert!(describe(Os::Windows).contains("`windows_service`"));
    }
}
