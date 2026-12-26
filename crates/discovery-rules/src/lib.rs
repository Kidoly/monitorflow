//! Discovery rules (ADR-0229): what a piece of software looks like on a
//! machine, by its services and well-known ports, and the checks it calls
//! for. One TOML file per software in `rules/`, described in
//! `rules/README.md`, compiled in by `build.rs`: nothing is read from the
//! disk at run time, and a new rule comes with a release.
//!
//! The server turns what an agent saw into recommendations with [`find`].
//! Every file has a test of its own: it parses, it is valid, and each of
//! its examples proposes what it says.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use serde::{Deserialize, Deserializer};

include!(concat!(env!("OUT_DIR"), "/rules.rs"));

/// A system a rule applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum System {
    Linux,
    Windows,
}

/// A text in each language of the interface.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Words {
    pub en: String,
    pub fr: String,
}

/// A step a person takes by hand, in each language of the interface.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub en: String,
    pub fr: String,
    /// Sockets of `detect.sockets`: the note shows only when one of them
    /// exists and the agent may not use it. Always shown when empty.
    #[serde(default)]
    pub if_unusable: Vec<String>,
}

/// One piece of software, from its file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// The file's name without `.toml`; recommendations and their
    /// dismissals are known by it.
    pub key: String,
    /// "PostgreSQL", in "PostgreSQL is running".
    pub name: Words,
    pub systems: Vec<System>,
    /// Looked at after every other rule, so it only gets the ports they
    /// left: a web server none of them recognised.
    #[serde(default)]
    pub fallback: bool,
    /// Whether each port found gets a port check; `false` when a check of
    /// the rule's own connects to it already, like a database's.
    #[serde(default = "yes")]
    pub port_checks: bool,
    pub detect: Detect,
    /// Checks proposed besides the services and ports found.
    #[serde(default, rename = "check")]
    pub checks: Vec<Check>,
    /// A step a person takes by hand, shown with the recommendation.
    #[serde(default)]
    pub note: Option<Note>,
    #[serde(default, rename = "example")]
    pub examples: Vec<Example>,
}

/// What shows the software is there.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Detect {
    /// systemd units without `.service`, matched exactly or as a template:
    /// `postgresql` matches `postgresql@16-main.service`.
    #[serde(default)]
    pub units: Vec<String>,
    /// Windows service names, matched regardless of case; one ending in
    /// `$` matches every instance: `MSSQL$` matches `MSSQL$SQLEXPRESS`.
    #[serde(default)]
    pub windows_services: Vec<String>,
    /// TCP ports it listens on.
    #[serde(default)]
    pub ports: Vec<u16>,
    /// Whether one of `ports` listening is enough without a service: for
    /// ports nothing else uses, like a database's in a container.
    #[serde(default)]
    pub port_alone: bool,
    /// Absolute paths, found when they exist: `/etc/pve`.
    #[serde(default)]
    pub files: Vec<String>,
    /// Unix sockets, found when they exist, usable by the agent or not:
    /// `/run/docker.sock`.
    #[serde(default)]
    pub sockets: Vec<String>,
    /// Commands of [`COMMANDS`], found when they exit with 0.
    #[serde(default)]
    pub commands: Vec<Vec<String>>,
}

/// The only commands a rule may run, word for word (ADR-0229): read-only,
/// run by the agent without a shell, as its own unprivileged user, with
/// `LC_ALL=C` and a time limit. One is added here, with a review of what
/// it does, before a rule can name it.
pub const COMMANDS: &[&[&str]] = &[
    // Succeeds when the agent's user can read Docker's containers.
    &["docker", "ps", "--quiet"],
];

/// A system's probes: what the agent looks at for the rules of its
/// system besides services and ports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Probes {
    pub files: BTreeSet<String>,
    pub sockets: BTreeSet<String>,
    pub commands: BTreeSet<Vec<String>>,
}

/// What `rules` ask an agent of `system` to probe; `None` for every
/// system, as the server bounds a report with.
pub fn probes(rules: &[Rule], system: Option<System>) -> Probes {
    let mut out = Probes::default();
    for rule in rules {
        if system.is_some_and(|s| !rule.systems.contains(&s)) {
            continue;
        }
        out.files.extend(rule.detect.files.iter().cloned());
        out.sockets.extend(rule.detect.sockets.iter().cloned());
        out.commands.extend(rule.detect.commands.iter().cloned());
    }
    out
}

/// A command as facts and reports write it: its words joined by spaces.
pub fn command_line(words: &[String]) -> String {
    words.join(" ")
}

/// A check a rule proposes besides the services and ports it found.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    /// A kind of check, as the API takes it: `postgresql`, `http`.
    pub kind: String,
    /// Its parameters, as the API takes them.
    #[serde(default, deserialize_with = "scalars")]
    pub params: BTreeMap<String, String>,
    /// How often it runs, in seconds; the site's interval when absent.
    #[serde(default)]
    pub interval_s: Option<u32>,
    /// The alerts that come with it; the kind's recommended alerts when
    /// there are none.
    #[serde(default, rename = "alert")]
    pub alerts: Vec<Alert>,
    /// Parameters a person gives before it works, like `password`.
    #[serde(default)]
    pub asks: Vec<String>,
}

fn yes() -> bool {
    true
}

/// An alert on one metric of a check.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alert {
    /// The check's metric, by its suffix: `up`, `active`.
    pub metric: String,
    /// `<`, `<=`, `>` or `>=`.
    pub comparison: String,
    #[serde(default)]
    pub warning: Option<f64>,
    #[serde(default)]
    pub critical: Option<f64>,
    /// How long it must hold before it alerts, in seconds.
    #[serde(default)]
    pub duration_s: u32,
}

/// What the rule proposes for example facts, run alone.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Example {
    /// The rule's first system when absent.
    #[serde(default)]
    pub system: Option<System>,
    /// Running services, like `nginx.service`.
    #[serde(default)]
    pub units: Vec<String>,
    #[serde(default)]
    pub windows_services: Vec<String>,
    /// Listening ports that a check on 127.0.0.1 reaches.
    #[serde(default)]
    pub ports: Vec<u16>,
    /// Paths that exist.
    #[serde(default)]
    pub files: Vec<String>,
    /// Unix sockets that exist, and those of them the agent may use.
    #[serde(default)]
    pub sockets: Vec<String>,
    #[serde(default)]
    pub usable_sockets: Vec<String>,
    /// Commands that exited with 0, as `docker ps --quiet`.
    #[serde(default)]
    pub commands: Vec<String>,
    /// The checks proposed, as `kind name=value …`; empty when the rule
    /// finds nothing.
    pub proposes: Vec<String>,
    /// Whether the rule's note shows; not looked at when absent.
    #[serde(default)]
    pub note: Option<bool>,
}

/// A parameter value: a string, or a number or boolean written as one.
fn scalars<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Scalar {
        Text(String),
        Integer(i64),
        Boolean(bool),
    }
    let map = BTreeMap::<String, Scalar>::deserialize(d)?;
    Ok(map
        .into_iter()
        .map(|(key, value)| {
            let value = match value {
                Scalar::Text(s) => s,
                Scalar::Integer(n) => n.to_string(),
                Scalar::Boolean(b) => b.to_string(),
            };
            (key, value)
        })
        .collect())
}

/// A rule file that cannot be used, and why.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("rules/{file}: {problem}")]
pub struct RuleError {
    pub file: String,
    pub problem: String,
}

/// What a machine runs, as the agent reported it.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    pub system: System,
    /// Running systemd services, like `nginx.service`.
    pub units: &'a [String],
    pub windows_services: &'a [String],
    /// Listening TCP ports that a check on 127.0.0.1 reaches.
    pub ports: &'a [u16],
    /// Paths that exist, among those the rules name.
    pub files: &'a [String],
    /// Unix sockets that exist, among those the rules name, and those of
    /// them the agent may use.
    pub sockets: &'a [String],
    pub usable_sockets: &'a [String],
    /// Commands of the rules that exited with 0, as [`command_line`]
    /// writes them.
    pub commands: &'a [String],
}

impl<'a> Facts<'a> {
    /// Running services and listening ports of `system`, and nothing else.
    pub fn new(system: System, units: &'a [String], ports: &'a [u16]) -> Self {
        Self {
            system,
            units,
            windows_services: &[],
            ports,
            files: &[],
            sockets: &[],
            usable_sockets: &[],
            commands: &[],
        }
    }
}

impl Example {
    /// The facts of this example of `rule`.
    pub fn facts<'a>(&'a self, rule: &Rule) -> Facts<'a> {
        Facts {
            system: self.system.unwrap_or(rule.systems[0]),
            units: &self.units,
            windows_services: &self.windows_services,
            ports: &self.ports,
            files: &self.files,
            sockets: &self.sockets,
            usable_sockets: &self.usable_sockets,
            commands: &self.commands,
        }
    }
}

/// What a rule found on a machine.
#[derive(Debug, Clone)]
pub struct Finding<'r> {
    pub rule: &'r Rule,
    /// Its running systemd services, as reported.
    pub units: Vec<String>,
    /// Its running Windows services, as reported.
    pub windows_services: Vec<String>,
    /// Its listening ports, without those an earlier rule took.
    pub ports: Vec<u16>,
    /// Its paths and sockets that exist.
    pub files: Vec<String>,
    pub sockets: Vec<String>,
    /// Those of its sockets the agent may not use.
    pub unusable_sockets: Vec<String>,
    /// Its commands that succeeded.
    pub commands: Vec<String>,
}

/// A check a finding proposes, with its alerts.
#[derive(Debug, Clone, PartialEq)]
pub struct Proposal {
    pub kind: String,
    pub params: BTreeMap<String, String>,
    /// In seconds; `None` for the site's interval.
    pub interval_s: Option<u32>,
    /// Empty for the kind's recommended alerts.
    pub alerts: Vec<Alert>,
    /// Parameters a person gives before it works.
    pub asks: Vec<String>,
}

/// The alert of a found service or port: critical once it is down for a
/// minute, as when a check is added by hand.
pub fn down_alert(metric: &str) -> Alert {
    Alert {
        metric: metric.to_owned(),
        comparison: "<".into(),
        warning: None,
        critical: Some(1.0),
        duration_s: 60,
    }
}

impl Finding<'_> {
    /// A service was found, not only a port.
    pub fn running(&self) -> bool {
        !self.units.is_empty() || !self.windows_services.is_empty()
    }

    /// A file, socket or command was found.
    pub fn installed(&self) -> bool {
        !self.files.is_empty() || !self.sockets.is_empty() || !self.commands.is_empty()
    }

    /// The rule's note, unless it is for sockets the agent may use.
    pub fn note(&self) -> Option<&Note> {
        self.rule.note.as_ref().filter(|note| {
            note.if_unusable.is_empty()
                || note
                    .if_unusable
                    .iter()
                    .any(|path| self.unusable_sockets.contains(path))
        })
    }

    /// A check per service and port found, then the rule's own checks.
    pub fn proposals(&self) -> Vec<Proposal> {
        let presence = |kind: &str, params: &[(&str, &str)], metric: &str| Proposal {
            kind: kind.to_owned(),
            params: params
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            interval_s: None,
            alerts: vec![down_alert(metric)],
            asks: Vec::new(),
        };
        let mut out: Vec<Proposal> = Vec::new();
        for unit in &self.units {
            out.push(presence("systemd", &[("units", unit)], "active"));
        }
        for service in &self.windows_services {
            out.push(presence(
                "windows_service",
                &[("services", service)],
                "active",
            ));
        }
        for port in self.ports.iter().filter(|_| self.rule.port_checks) {
            let port = port.to_string();
            out.push(presence(
                "port",
                &[("host", "127.0.0.1"), ("port", &port)],
                "up",
            ));
        }
        out.extend(self.rule.checks.iter().map(|c| Proposal {
            kind: c.kind.clone(),
            params: c.params.clone(),
            interval_s: c.interval_s,
            alerts: c.alerts.clone(),
            asks: c.asks.clone(),
        }));
        out
    }
}

impl Proposal {
    /// `port host=127.0.0.1 port=5432`, as examples write it.
    pub fn render(&self) -> String {
        let mut text = self.kind.clone();
        for (key, value) in &self.params {
            text.push_str(&format!(" {key}={value}"));
        }
        text
    }
}

/// `name` is the service `pattern` regardless of case, or, for a pattern
/// ending in `$`, one of its instances: `MSSQL$` matches
/// `MSSQL$SQLEXPRESS`, not `MSSQL$` alone.
fn windows_service_matches(name: &str, pattern: &str) -> bool {
    if pattern.ends_with('$') {
        name.len() > pattern.len()
            && name
                .get(..pattern.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(pattern))
    } else {
        name.eq_ignore_ascii_case(pattern)
    }
}

/// The `wanted` paths that are among `found`.
fn present(wanted: &[String], found: &[String]) -> Vec<String> {
    wanted
        .iter()
        .filter(|path| found.contains(path))
        .cloned()
        .collect()
}

fn unit_matches(unit: &str, stems: &[String]) -> bool {
    let stem = unit.strip_suffix(".service").unwrap_or(unit);
    stems.iter().any(|s| {
        stem == s
            || stem
                .strip_prefix(s.as_str())
                .is_some_and(|rest| rest.starts_with('@'))
    })
}

impl Rule {
    /// What this rule finds in `facts`, leaving the ports in `taken`.
    pub fn detect_in<'r>(&'r self, facts: &Facts, taken: &BTreeSet<u16>) -> Option<Finding<'r>> {
        if !self.systems.contains(&facts.system) {
            return None;
        }
        let found = Finding {
            rule: self,
            units: facts
                .units
                .iter()
                .filter(|u| unit_matches(u, &self.detect.units))
                .cloned()
                .collect(),
            windows_services: facts
                .windows_services
                .iter()
                .filter(|s| {
                    self.detect
                        .windows_services
                        .iter()
                        .any(|w| windows_service_matches(s, w))
                })
                .cloned()
                .collect(),
            ports: self
                .detect
                .ports
                .iter()
                .copied()
                .filter(|p| facts.ports.contains(p) && !taken.contains(p))
                .collect(),
            files: present(&self.detect.files, facts.files),
            sockets: present(&self.detect.sockets, facts.sockets),
            unusable_sockets: present(&self.detect.sockets, facts.sockets)
                .into_iter()
                .filter(|path| !facts.usable_sockets.contains(path))
                .collect(),
            commands: self
                .detect
                .commands
                .iter()
                .map(|words| command_line(words))
                .filter(|line| facts.commands.contains(line))
                .collect(),
        };
        let enough = found.running()
            || found.installed()
            || (self.detect.port_alone && !found.ports.is_empty());
        enough.then_some(found)
    }
}

/// Whether `service` of `system` is known to listen on `port`: a rule that
/// recognises the service names the port. A fallback rule names ports for
/// services it does not recognise, so it says nothing of one.
pub fn may_listen(rules: &[Rule], system: System, service: &str, port: u16) -> bool {
    rules.iter().any(|rule| {
        let detect = &rule.detect;
        !rule.fallback
            && rule.systems.contains(&system)
            && detect.ports.contains(&port)
            && match system {
                System::Linux => unit_matches(service, &detect.units),
                System::Windows => detect
                    .windows_services
                    .iter()
                    .any(|w| windows_service_matches(service, w)),
            }
    })
}

/// What `rules` find in `facts`, in their order. A port goes to the first
/// rule that finds it, so one port gets one check.
pub fn find<'r>(rules: &'r [Rule], facts: &Facts) -> Vec<Finding<'r>> {
    let mut taken = BTreeSet::new();
    let mut out = Vec::new();
    for rule in rules {
        if let Some(found) = rule.detect_in(facts, &taken) {
            taken.extend(found.ports.iter().copied());
            out.push(found);
        }
    }
    out
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let mut rules: Vec<Rule> = FILES
        .iter()
        .filter_map(|(file, text)| match parse(file, text) {
            Ok(rule) => Some(rule),
            // Unreachable in a build whose tests passed.
            Err(error) => {
                tracing::error!(%error, "discovery rule left out");
                None
            }
        })
        .collect();
    rules.sort_by(|a, b| (a.fallback, &a.key).cmp(&(b.fallback, &b.key)));
    rules
});

/// Every rule, by key, those marked `fallback` last.
pub fn rules() -> &'static [Rule] {
    &RULES
}

/// Reads and checks the rule file `file` (`postgresql.toml`).
pub fn parse(file: &str, text: &str) -> Result<Rule, RuleError> {
    let error = |problem: String| RuleError {
        file: file.to_owned(),
        problem,
    };
    let rule: Rule = toml::from_str(text).map_err(|e| error(e.to_string()))?;
    let stem = file.strip_suffix(".toml").unwrap_or(file);
    let problems = rule.problems(stem);
    if problems.is_empty() {
        Ok(rule)
    } else {
        Err(error(problems.join("; ")))
    }
}

const MAX_NAME: usize = 64;
const MAX_NOTE: usize = 600;
const MAX_VALUE: usize = 1024;
const MAX_PATH: usize = 256;

/// An absolute path without `.` or `..` parts, as a probe takes it.
pub fn valid_path(path: &str) -> bool {
    path.starts_with('/')
        && path.len() > 1
        && path.len() <= MAX_PATH
        && !path.ends_with('/')
        && !path.chars().any(char::is_control)
        && path[1..]
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."))
}

fn identifier(text: &str) -> bool {
    text.len() <= 64
        && text.starts_with(|c: char| c.is_ascii_lowercase())
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// A unit's name before `.service`, in systemd's charset (ADR-0021),
/// without a template's `@`.
fn valid_stem(stem: &str) -> bool {
    !stem.is_empty()
        && stem.len() <= 200
        && !stem.starts_with(['-', '.'])
        && !stem.ends_with(".service")
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":_.\\-".contains(&b))
}

/// A Windows service name (not its display name).
fn valid_windows_service(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.$-".contains(&b))
}

fn valid_words(words: &Words, max: usize) -> bool {
    valid_text(&words.en, max) && valid_text(&words.fr, max)
}

fn valid_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty()
        && text.trim() == text
        && text.chars().count() <= max
        && !text.chars().any(char::is_control)
}

impl Rule {
    /// What is wrong with this rule from the file `stem`.toml, in words.
    fn problems(&self, stem: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut problem = |ok: bool, text: &dyn Fn() -> String| {
            if !ok {
                out.push(text());
            }
        };
        problem(self.key == stem, &|| {
            format!("key `{}` must be the file's name, `{stem}`", self.key)
        });
        problem(valid_words(&self.name, MAX_NAME), &|| {
            format!(
                "name: en and fr must each be 1 to {MAX_NAME} characters, without spaces around"
            )
        });
        if let Some(note) = &self.note {
            problem(
                valid_text(&note.en, MAX_NOTE) && valid_text(&note.fr, MAX_NOTE),
                &|| {
                    format!("note: en and fr must each be 1 to {MAX_NOTE} characters, without spaces around")
                },
            );
            for path in &note.if_unusable {
                problem(self.detect.sockets.contains(path), &|| {
                    format!("note.if_unusable: `{path}` must be one of detect.sockets")
                });
            }
        }
        problem(!self.systems.is_empty(), &|| {
            "systems: name at least one, \"linux\" or \"windows\"".into()
        });
        let linux = self.systems.contains(&System::Linux);
        let windows = self.systems.contains(&System::Windows);
        let detect = &self.detect;
        problem(
            !(detect.units.is_empty()
                && detect.windows_services.is_empty()
                && detect.ports.is_empty()
                && detect.files.is_empty()
                && detect.sockets.is_empty()
                && detect.commands.is_empty()),
            &|| "detect: give units, windows_services, ports, files, sockets or commands".into(),
        );
        for unit in &detect.units {
            problem(valid_stem(unit), &|| {
                format!(
                    "detect.units: `{unit}` is not a unit name without `.service` (letters, \
                     digits, `:_.\\-`; write `postgresql` for `postgresql@16-main.service`)"
                )
            });
        }
        problem(detect.units.is_empty() || linux, &|| {
            "detect.units are systemd services: add \"linux\" to systems".into()
        });
        for name in &detect.windows_services {
            problem(valid_windows_service(name), &|| {
                format!(
                    "detect.windows_services: `{name}` is not a service name (letters, digits, `_.$-`)"
                )
            });
        }
        problem(detect.windows_services.is_empty() || windows, &|| {
            "detect.windows_services need \"windows\" in systems".into()
        });
        problem(!detect.ports.contains(&0), &|| {
            "detect.ports: 0 is not a port (1 to 65535)".into()
        });
        for (field, paths) in [("files", &detect.files), ("sockets", &detect.sockets)] {
            for path in paths {
                problem(valid_path(path), &|| {
                    format!(
                        "detect.{field}: `{path}` is not an absolute path of at most \
                         {MAX_PATH} bytes without `.` or `..` parts"
                    )
                });
            }
            problem(paths.is_empty() || linux, &|| {
                format!("detect.{field} are Linux paths: add \"linux\" to systems")
            });
        }
        for words in &detect.commands {
            problem(COMMANDS.iter().any(|allowed| allowed == words), &|| {
                format!(
                    "detect.commands: `{}` is not one of the commands a rule may run \
                         (COMMANDS in crates/discovery-rules/src/lib.rs)",
                    command_line(words)
                )
            });
        }
        problem(!detect.port_alone || !detect.ports.is_empty(), &|| {
            "detect.port_alone needs detect.ports".into()
        });
        for (i, check) in self.checks.iter().enumerate() {
            let at = format!("check {}", i + 1);
            problem(identifier(&check.kind), &|| {
                format!("{at}: kind `{}` is not a kind of check", check.kind)
            });
            for (key, value) in &check.params {
                problem(
                    identifier(key)
                        && value.len() <= MAX_VALUE
                        && !value.chars().any(char::is_control),
                    &|| {
                        format!("{at}: param `{key}` must be a lowercase name with a value of at most {MAX_VALUE} bytes")
                    },
                );
            }
            for asked in &check.asks {
                problem(
                    identifier(asked) && !check.params.contains_key(asked),
                    &|| {
                        format!("{at}: asks `{asked}` must be a parameter name that params does not give")
                    },
                );
            }
            problem(
                check.interval_s.is_none_or(|s| (10..=86_400).contains(&s)),
                &|| format!("{at}: interval_s must be 10 to 86400"),
            );
            for alert in &check.alerts {
                problem(identifier(&alert.metric), &|| {
                    format!(
                        "{at}: alert metric `{}` is not a metric suffix like `up`",
                        alert.metric
                    )
                });
                problem(
                    ["<", "<=", ">", ">="].contains(&alert.comparison.as_str()),
                    &|| format!("{at}: alert comparison must be <, <=, > or >="),
                );
                let levels = [alert.warning, alert.critical];
                problem(
                    levels.iter().any(Option::is_some)
                        && levels.iter().flatten().all(|v| v.is_finite()),
                    &|| {
                        format!(
                            "{at}: alert on `{}` needs warning, critical or both",
                            alert.metric
                        )
                    },
                );
                problem(alert.duration_s <= 86_400, &|| {
                    format!("{at}: alert duration_s must be at most 86400")
                });
            }
        }
        problem(
            self.examples.iter().any(|e| !e.proposes.is_empty()),
            &|| "give at least one [[example]] that proposes checks".into(),
        );
        for (i, example) in self.examples.iter().enumerate() {
            problem(
                example.units.iter().all(|u| {
                    u.strip_suffix(".service")
                        .is_some_and(valid_stem_or_instance)
                }),
                &|| {
                    format!(
                        "example {}: units are full names, like `nginx.service`",
                        i + 1
                    )
                },
            );
        }
        out
    }
}

/// `postgresql` or `postgresql@16-main`.
fn valid_stem_or_instance(stem: &str) -> bool {
    match stem.split_once('@') {
        Some((template, instance)) => {
            valid_stem(template) && (instance.is_empty() || valid_stem(instance))
        }
        None => valid_stem(stem),
    }
}

#[cfg(test)]
mod tests;
