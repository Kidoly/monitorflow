//! User macros (`{$NAME}`, `{$NAME:"context"}`) resolved as Zabbix does
//! for one host: the host's own, then its templates' in link order, then
//! global ones. A macro with a context is looked for with that context on
//! every level first, then with a regular expression context matching it,
//! then without context. Host macros (`{HOST.CONN}` and the like) come
//! from the host's main interface.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use regex::Regex;

use super::config::Macro;

/// What `{HOST.*}` macros give.
#[derive(Debug, Clone, Default)]
pub struct HostValues {
    /// `{HOST.HOST}`.
    pub host: String,
    /// `{HOST.NAME}`.
    pub name: String,
    pub ip: String,
    pub dns: String,
    /// `{HOST.CONN}`: the IP or the DNS name Zabbix connects to.
    pub conn: String,
}

/// The macros one host sees.
#[derive(Debug, Clone, Default)]
pub struct Macros {
    index: Index,
    host: HostValues,
    /// Regular expressions of contexts, compiled once per pattern; `None`
    /// for one that does not compile. Shared by the hosts of one reading
    /// with [`Macros::sharing`].
    regexes: Rc<RefCell<HashMap<String, Option<Regex>>>>,
}

/// The macros of every level by name, the first level that has one
/// winning, so a lookup costs the same however many there are.
#[derive(Debug, Clone, Default)]
struct Index {
    /// By name and fixed context.
    exact: HashMap<(String, String), Option<String>>,
    /// Those with a regular expression context, by name, in order.
    regex: HashMap<String, Vec<(String, Option<String>)>>,
    /// Without context, by name.
    plain: HashMap<String, Option<String>>,
    /// Fixed contexts with a value, LLD macros left out, by name.
    contexts: HashMap<String, Vec<(String, String)>>,
}

impl Index {
    fn new(levels: &[Vec<Macro>]) -> Self {
        let mut index = Self::default();
        let mut seen: HashSet<(String, String)> = HashSet::new();
        for m in levels.iter().flatten() {
            let Some((base, context)) = split(&m.name) else {
                continue;
            };
            match context {
                None => {
                    index
                        .plain
                        .entry(base.to_owned())
                        .or_insert_with(|| m.value.clone());
                }
                Some(Context::Static(c)) => {
                    if let Some(value) = &m.value {
                        if !c.contains("{#") && seen.insert((base.to_owned(), c.clone())) {
                            index
                                .contexts
                                .entry(base.to_owned())
                                .or_default()
                                .push((c.clone(), value.clone()));
                        }
                    }
                    index
                        .exact
                        .entry((base.to_owned(), c))
                        .or_insert_with(|| m.value.clone());
                }
                Some(Context::Regex(pattern)) => index
                    .regex
                    .entry(base.to_owned())
                    .or_default()
                    .push((pattern, m.value.clone())),
            }
        }
        index
    }
}

/// `{$NAME:context}` split, the context unquoted.
fn split(name: &str) -> Option<(&str, Option<Context>)> {
    let inner = name.strip_prefix("{$")?.strip_suffix('}')?;
    match inner.split_once(':') {
        None => Some((inner, None)),
        Some((base, context)) => {
            let context = context.trim();
            if let Some(pattern) = context.strip_prefix("regex:") {
                return Some((base, Some(Context::Regex(unquote(pattern.trim())))));
            }
            Some((base, Some(Context::Static(unquote(context)))))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Context {
    Static(String),
    Regex(String),
}

fn unquote(text: &str) -> String {
    match text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        Some(inner) => inner.replace("\\\"", "\""),
        None => text.to_owned(),
    }
}

/// How a lookup ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    Found(String),
    /// Defined, but its value is secret.
    Hidden,
    Missing,
}

impl Lookup {
    fn of(value: &Option<String>) -> Self {
        match value {
            Some(v) => Self::Found(v.clone()),
            None => Self::Hidden,
        }
    }
}

impl Macros {
    pub fn new(levels: Vec<Vec<Macro>>, host: HostValues) -> Self {
        Self {
            index: Index::new(&levels),
            host,
            regexes: Rc::default(),
        }
    }

    /// These macros, compiling regular expressions once with `other`.
    pub fn sharing(mut self, other: &Macros) -> Self {
        self.regexes = Rc::clone(&other.regexes);
        self
    }

    /// Whether the regular expression `pattern` matches `text`.
    fn matches(&self, pattern: &str, text: &str) -> bool {
        let mut regexes = self.regexes.borrow_mut();
        regexes
            .entry(pattern.to_owned())
            .or_insert_with(|| Regex::new(pattern).ok())
            .as_ref()
            .is_some_and(|r| r.is_match(text))
    }

    /// The value of a user macro as written in an expression or a key.
    pub fn get(&self, name: &str) -> Lookup {
        let Some((base, context)) = split(name) else {
            return Lookup::Missing;
        };
        if let Some(Context::Static(wanted)) = &context {
            // Exact context, on every level.
            if let Some(value) = self.index.exact.get(&(base.to_owned(), wanted.clone())) {
                return Lookup::of(value);
            }
            // A regular expression context matching it.
            for (pattern, value) in self.index.regex.get(base).into_iter().flatten() {
                if self.matches(pattern, wanted) {
                    return Lookup::of(value);
                }
            }
        }
        self.index
            .plain
            .get(base)
            .map_or(Lookup::Missing, Lookup::of)
    }

    /// Macros of this name with a fixed context, on any level: the
    /// overrides a host makes for some file systems or disks, as
    /// `(context, value)`, the first level winning.
    pub fn contexts(&self, base_name: &str) -> Vec<(String, String)> {
        let Some((base, _)) = split(base_name) else {
            return vec![];
        };
        self.index.contexts.get(base).cloned().unwrap_or_default()
    }

    /// `text` with its user and host macros replaced; LLD macros
    /// (`{#FSNAME}`) and unknown built-in ones stay. `Err` names the first
    /// user macro without a value.
    pub fn expand(&self, text: &str) -> Result<String, String> {
        let mut out = String::new();
        let mut rest = text;
        while let Some(at) = rest.find('{') {
            out.push_str(&rest[..at]);
            let tail = &rest[at..];
            let Some(end) = closing(tail) else {
                out.push_str(tail);
                return Ok(out);
            };
            let name = &tail[..=end];
            if name.starts_with("{$") {
                match self.get(name) {
                    Lookup::Found(value) => out.push_str(&value),
                    _ => return Err(name.to_owned()),
                }
            } else {
                let host = &self.host;
                let value = match name {
                    "{HOST.HOST}" | "{HOSTNAME}" => Some(&host.host),
                    "{HOST.NAME}" => Some(&host.name),
                    "{HOST.IP}" | "{IPADDRESS}" => Some(&host.ip),
                    "{HOST.DNS}" => Some(&host.dns),
                    "{HOST.CONN}" => Some(&host.conn),
                    _ => None,
                };
                out.push_str(value.map_or(name, String::as_str));
            }
            rest = &tail[end + 1..];
        }
        out.push_str(rest);
        Ok(out)
    }
}

/// The index of the `}` closing the macro at the start of `text`.
fn closing(text: &str) -> Option<usize> {
    let mut depth = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (at, c) in text.char_indices() {
        if quoted {
            match c {
                '\\' if !escaped => escaped = true,
                '"' if !escaped => quoted = false,
                _ => escaped = false,
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(name: &str, value: &str) -> Macro {
        Macro {
            name: name.into(),
            value: Some(value.into()),
        }
    }

    fn macros() -> Macros {
        Macros::new(
            vec![
                // Host.
                vec![
                    m("{$CPU.UTIL.CRIT}", "80"),
                    m("{$VFS.FS.PUSED.MAX.CRIT:\"/var/lib/postgresql\"}", "95"),
                    Macro {
                        name: "{$PASSWORD}".into(),
                        value: None,
                    },
                ],
                // Template.
                vec![
                    m("{$CPU.UTIL.CRIT}", "90"),
                    m("{$VFS.FS.PUSED.MAX.CRIT}", "90"),
                    m("{$VFS.FS.PUSED.MAX.CRIT:regex:\"^/srv\"}", "97"),
                    m("{$NGINX.PORT}", "80"),
                ],
                // Global.
                vec![m("{$DB.CPU.HIGH}", "85"), m("{$CPU.UTIL.CRIT}", "70")],
            ],
            HostValues {
                host: "web-01".into(),
                name: "Web server 01".into(),
                ip: "192.0.2.10".into(),
                dns: "web-01.example.com".into(),
                conn: "192.0.2.10".into(),
            },
        )
    }

    #[test]
    fn the_nearest_level_wins() {
        let macros = macros();
        assert_eq!(macros.get("{$CPU.UTIL.CRIT}"), Lookup::Found("80".into()));
        assert_eq!(macros.get("{$NGINX.PORT}"), Lookup::Found("80".into()));
        assert_eq!(macros.get("{$DB.CPU.HIGH}"), Lookup::Found("85".into()));
        assert_eq!(macros.get("{$NONE}"), Lookup::Missing);
        assert_eq!(macros.get("{$PASSWORD}"), Lookup::Hidden);
    }

    #[test]
    fn contexts_then_regular_expressions_then_the_default() {
        let macros = macros();
        assert_eq!(
            macros.get("{$VFS.FS.PUSED.MAX.CRIT:\"/var/lib/postgresql\"}"),
            Lookup::Found("95".into())
        );
        assert_eq!(
            macros.get("{$VFS.FS.PUSED.MAX.CRIT:/var/lib/postgresql}"),
            Lookup::Found("95".into())
        );
        assert_eq!(
            macros.get("{$VFS.FS.PUSED.MAX.CRIT:\"/srv/data\"}"),
            Lookup::Found("97".into())
        );
        assert_eq!(
            macros.get("{$VFS.FS.PUSED.MAX.CRIT:\"/\"}"),
            Lookup::Found("90".into())
        );
        assert_eq!(
            macros.get("{$VFS.FS.PUSED.MAX.CRIT:\"{#FSNAME}\"}"),
            Lookup::Found("90".into())
        );
        assert_eq!(
            macros.contexts("{$VFS.FS.PUSED.MAX.CRIT:\"{#FSNAME}\"}"),
            vec![("/var/lib/postgresql".to_owned(), "95".to_owned())]
        );
    }

    #[test]
    fn text_is_expanded() {
        let macros = macros();
        assert_eq!(
            macros
                .expand("net.tcp.service[http,\"{HOST.CONN}\",\"{$NGINX.PORT}\"]")
                .unwrap(),
            "net.tcp.service[http,\"192.0.2.10\",\"80\"]"
        );
        assert_eq!(
            macros.expand("vfs.fs.size[{#FSNAME},pused]").unwrap(),
            "vfs.fs.size[{#FSNAME},pused]"
        );
        assert_eq!(
            macros.expand("{HOST.NAME} {EVENT.ID}").unwrap(),
            "Web server 01 {EVENT.ID}"
        );
        assert_eq!(
            macros.expand("x[{$MISSING}]").unwrap_err(),
            "{$MISSING}".to_owned()
        );
        assert_eq!(
            macros.expand("x[{$PASSWORD}]").unwrap_err(),
            "{$PASSWORD}".to_owned()
        );
    }
}
