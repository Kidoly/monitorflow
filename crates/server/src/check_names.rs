//! Names of checks people read: "Port 80", not `port_80_up`.
//!
//! A metric's name comes from its check's (ADR-0015), a technical name.
//! [`attach`] finds the check that writes a metric, for the API to say what
//! it watches, and [`title`] names it in the English of notifications and
//! tickets, with the words the web interface uses (`web/src/lib/sensors.ts`).

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::alerting::reason;
use crate::api::sensors::PrimaryMetric;

const PREFIX: &str = "monitorflow_";

/// The settings a title is made of. No other one leaves with a [`CheckRef`]:
/// some hold credentials.
const SHOWN: [&str; 17] = [
    "channel",
    "glob",
    "host",
    "key1",
    "lookup1",
    "name1",
    "path",
    "pattern",
    "port",
    "protocol",
    "repository",
    "script",
    "services",
    "table",
    "type1",
    "units",
    "url",
];

/// The check behind a metric, enough to name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct CheckRef {
    /// Like `port`, `systemd` or `http`.
    pub kind: String,
    /// The check's technical name, which its metrics start with.
    pub name: String,
    /// The settings that say what it watches, like `port`, `host` or
    /// `url`; never a password, nor what a URL holds besides its address.
    pub params: BTreeMap<String, String>,
    /// Who runs it (ADR-0148): `null` for the agent, `central` or `relay`.
    pub probe: Option<String>,
    /// As in `GET /api/servers/{id}/sensors`; absent for a kind without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary: Option<PrimaryMetric>,
}

impl CheckRef {
    fn new(kind: String, name: String, params: &Value, probe: Option<String>) -> Self {
        let params = SHOWN
            .into_iter()
            .filter_map(|key| {
                let value = match params.get(key)? {
                    Value::String(s) => s.clone(),
                    Value::Null => return None,
                    other => other.to_string(),
                };
                Some((key.to_owned(), address_only(&value)))
            })
            .collect();
        let primary = PrimaryMetric::of(&kind);
        Self {
            kind,
            name,
            params,
            probe,
            primary,
        }
    }
}

/// A URL without its user, password, query and fragment; another value as is.
fn address_only(value: &str) -> String {
    let Some((scheme, rest)) = value.split_once("://") else {
        return value.to_owned();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let path = path.split(['?', '#']).next().unwrap_or_default();
    format!("{scheme}://{host}{path}")
}

/// Finds the check that writes each row's metric and hands it to `set`.
/// `key` gives a row's server, metric and instance; `None` for a relay's.
/// The check is the one with the longest name the metric starts with, among
/// the server's own, its tags' and its site's. Nothing is set for a built-in
/// metric nor for a check removed since.
pub async fn attach<T>(
    pool: &PgPool,
    rows: &mut [T],
    key: impl Fn(&T) -> Option<(Uuid, &str, &str)>,
    set: impl Fn(&mut T, CheckRef),
) -> Result<(), sqlx::Error> {
    let (mut at, mut servers) = (Vec::<i64>::new(), Vec::new());
    let (mut metrics, mut instances) = (Vec::new(), Vec::new());
    for (index, row) in rows.iter().enumerate() {
        if let Some((server, metric, instance)) = key(row) {
            at.push(index as i64);
            servers.push(server);
            metrics.push(metric.to_owned());
            instances.push(instance.to_owned());
        }
    }
    if at.is_empty() {
        return Ok(());
    }
    let found: Vec<(i64, String, String, Value, Option<String>)> = sqlx::query_as(
        "SELECT w.at, c.kind, c.name, c.params, c.probe
         FROM unnest($1::int8[], $2::uuid[], $3::text[], $4::text[])
              AS w (at, server_id, metric, instance)
         JOIN servers s ON s.id = w.server_id
         CROSS JOIN LATERAL (
             SELECT sc.kind, sc.name, sc.params, sc.probe FROM sensor_configs sc
             WHERE (sc.server_id = s.id OR sc.site_id = s.site_id OR sc.tag_id IN (
                        SELECT st.tag_id FROM server_tags st WHERE st.server_id = s.id))
               AND starts_with(w.metric, 'monitorflow_' || sc.name || '_')
             ORDER BY length(sc.name) DESC, sc.instance = w.instance DESC, sc.enabled DESC,
                      sc.server_id IS NOT NULL DESC, sc.tag_id IS NOT NULL DESC, sc.id
             LIMIT 1) c",
    )
    .bind(at)
    .bind(servers)
    .bind(metrics)
    .bind(instances)
    .fetch_all(pool)
    .await?;
    for (at, kind, name, params, probe) in found {
        if let Some(row) = usize::try_from(at).ok().and_then(|i| rows.get_mut(i)) {
            set(row, CheckRef::new(kind, name, &params, probe));
        }
    }
    Ok(())
}

/// The built-in metrics alerts are about, as the web interface titles them.
const BUILTIN: [(&str, &str); 25] = [
    ("cpu_usage_ratio", "CPU usage"),
    ("cpu_load1", "Load average, 1 min"),
    ("cpu_load5", "Load average, 5 min"),
    ("cpu_load15", "Load average, 15 min"),
    ("memory_used_bytes", "Memory used"),
    ("memory_available_ratio", "Memory available"),
    ("memory_available_bytes", "Memory available (bytes)"),
    ("memory_swap_free_bytes", "Swap free"),
    ("disk_used_ratio", "Disk used"),
    ("disk_available_bytes", "Disk available"),
    ("disk_free_bytes", "Disk free"),
    ("disk_inodes_free", "Free inodes"),
    ("diskio_busy_ratio", "Disk busy"),
    ("diskio_wait_seconds", "Disk wait"),
    ("diskio_read_bytes_per_second", "Disk read"),
    ("diskio_written_bytes_per_second", "Disk write"),
    ("diskio_queue_depth", "Disk queue"),
    ("net_receive_bytes_per_second", "Network in"),
    ("net_transmit_bytes_per_second", "Network out"),
    ("ping_up", "Ping"),
    ("ping_loss_ratio", "Ping loss"),
    ("ping_rtt_seconds", "Ping round trip"),
    ("snmp_up", "SNMP"),
    ("snmp_if_oper_up", "Interface up"),
    ("snmp_if_admin_up", "Interface enabled"),
];

/// What a check measures besides its state.
const MEASURES: [(&str, &str); 14] = [
    ("answered", "answer"),
    ("cert_days_left", "days left on the certificate"),
    ("cert_name_ok", "certificate name"),
    ("cert_not_after", "certificate end date"),
    ("cert_ok", "certificate"),
    ("connect_seconds", "connection time"),
    ("content_ok", "content"),
    ("duration_seconds", "duration"),
    ("failed", "failure"),
    ("lag_bytes", "unread part"),
    ("response_seconds", "response time"),
    ("restarts", "restarts"),
    ("state_age_seconds", "time in this state"),
    ("status_code", "HTTP code"),
];

/// The end of a service check's metrics.
const SERVICE: [&str; 7] = [
    "state_age_seconds",
    "installed",
    "restarts",
    "active",
    "failed",
    "loaded",
    "state",
];

/// The end of a website check's metrics.
const WEBSITE: [&str; 8] = [
    "response_seconds",
    "cert_days_left",
    "cert_not_after",
    "cert_name_ok",
    "status_code",
    "content_ok",
    "cert_ok",
    "up",
];

fn known<'a>(list: &[(&str, &'a str)], name: &str) -> Option<&'a str> {
    list.iter().find(|(n, _)| *n == name).map(|(_, t)| *t)
}

/// "Port 80", or "Port 80 · response time" for a metric other than the state.
fn measured(check: String, suffix: &str) -> String {
    match suffix {
        "" | "up" | "active" | "installed" | "loaded" | "matches" | "status" => check,
        _ => match known(&MEASURES, suffix) {
            Some(words) => format!("{check} · {words}"),
            None => format!("{check} · {}", suffix.replace('_', " ")),
        },
    }
}

fn service(unit: &str) -> String {
    format!("Service {}", unit.strip_suffix(".service").unwrap_or(unit))
}

/// "shop.example.com/health" for a website's URL.
fn site_label(url: &str) -> String {
    let url = address_only(url);
    let (scheme, rest) = url.split_once("://").unwrap_or(("", &url));
    let rest = rest.trim_end_matches('/');
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let port = match scheme {
        "https" => ":443",
        "http" => ":80",
        _ => "",
    };
    format!("{}{path}", host.strip_suffix(port).unwrap_or(host))
}

/// What the metric `short` of `check` is about on `instance`.
fn check_title(check: &Value, short: &str, instance: &str) -> Option<String> {
    let name = check["name"].as_str()?;
    let suffix = short.strip_prefix(name)?.strip_prefix('_')?;
    let param = |key: &str| check["params"][key].as_str().filter(|v| !v.is_empty());
    let host = || param("host").filter(|h| *h != "127.0.0.1");
    let probed = check["probe"].as_str().is_some();
    // The instance is in the title, or says who runs the check.
    let mut said = probed || instance.is_empty();
    let mut title = match check["kind"].as_str()? {
        "port" => {
            let what = match param("protocol") {
                Some("udp") => "UDP port",
                _ => "Port",
            };
            let port = param("port")?;
            host().map_or_else(
                || format!("{what} {port}"),
                |host| format!("{what} {port} of {host}"),
            )
        }
        "ping" => param("host").map_or_else(|| "Ping".into(), |host| format!("Ping of {host}")),
        "http" => format!("Website {}", site_label(param("url")?)),
        "systemd" | "windows_service" => {
            let units = param("units").or_else(|| param("services"));
            let unit = if instance.is_empty() {
                units?
            } else {
                instance
            };
            said = true;
            service(unit)
        }
        "log" => format!("\"{}\" in {}", param("pattern")?, param("path")?),
        "eventlog" => format!("{} event log", param("channel")?),
        "script" => format!("Script {}", param("script")?),
        // A disk check of its own name measures what the built-in one does.
        kind @ ("cpu" | "memory" | "disk" | "diskio" | "net") => {
            let title = known(&BUILTIN, &format!("{kind}_{suffix}"))?;
            return Some(format!("{title} {instance}").trim_end().to_owned());
        }
        kind => {
            let app = monitorflow_apps::templates::of(kind)?.title;
            host().map_or_else(|| app.to_owned(), |host| format!("{app} of {host}"))
        }
    };
    title = measured(title, suffix);
    if !said {
        title = format!("{title} {instance}");
    }
    Some(match check["probe"].as_str() {
        Some("central") => format!("{title} from the central server"),
        Some(_) if !instance.is_empty() => format!("{title} from {instance}"),
        _ => title,
    })
}

/// The title the name of a check's metric tells by itself, as the interface
/// names checks: for a check removed since.
fn title_from_name(short: &str, instance: &str) -> Option<String> {
    for (start, what) in [("port_", "Port"), ("udp_", "UDP port")] {
        if let Some((port, suffix)) = short.strip_prefix(start).and_then(|s| s.split_once('_')) {
            if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) {
                return Some(measured(format!("{what} {port}"), suffix));
            }
        }
    }
    let ending = |rest: &str, ends: &[&'static str]| {
        ends.iter()
            .find_map(|end| Some((rest.strip_suffix(end)?.to_owned(), *end)))
    };
    if let Some(rest) = short.strip_prefix("service_") {
        let (name, suffix) = ending(rest, &SERVICE)?;
        let name = name.strip_suffix('_').filter(|n| !n.is_empty())?;
        let unit = if instance.is_empty() { name } else { instance };
        return Some(measured(service(unit), suffix));
    }
    // A check of several services, as the built-in one of Windows servers.
    for start in ["services_", "systemd_", "windows_service_"] {
        if let Some(suffix) = short.strip_prefix(start).filter(|s| SERVICE.contains(s)) {
            return Some(measured(service(instance).trim_end().into(), suffix));
        }
    }
    let (slug, suffix) = ending(short.strip_prefix("http_")?, &WEBSITE)?;
    let host = slug.trim_end_matches('_').replace('_', ".");
    Some(measured(
        format!("Website {host}").trim_end().into(),
        suffix,
    ))
}

/// The sensor of an incident as people read it: "Disk used /var",
/// "Port 80". `check` is the [`CheckRef`] of its metric, if known; a metric
/// of an unknown check keeps its own name.
pub fn title(metric: &str, instance: &str, check: &Value) -> String {
    let short = metric.strip_prefix(PREFIX).unwrap_or(metric);
    let shown = if instance == "total" { "" } else { instance };
    if let Some(title) = check_title(check, short, shown) {
        return title;
    }
    let title = match known(&BUILTIN, short) {
        Some(title) => title,
        None => match title_from_name(short, shown) {
            Some(title) => return title,
            None => short,
        },
    };
    format!("{title} {shown}").trim_end().to_owned()
}

/// The check itself, from its technical name: "Port 80" for `port_80`.
/// `check` is its [`CheckRef`], if known.
pub fn check_named(name: &str, check: &Value) -> String {
    let main = format!("{name}_up");
    check_title(check, &main, "")
        .or_else(|| title_from_name(&main, ""))
        .or_else(|| title_from_name(&format!("{name}_active"), ""))
        .unwrap_or_else(|| name.to_owned())
}

/// What a sensor does now, after its title: "is closed", "is 97%".
pub fn state(metric: &str, value: f64, check: &Value) -> String {
    let short = metric.strip_prefix(PREFIX).unwrap_or(metric);
    let on = value >= 1.0;
    let kind = check["kind"].as_str();
    let words = |yes: &str, no: &str| format!("is {}", if on { yes } else { no });
    if matches!(kind, Some("log" | "eventlog")) && short.ends_with("_matches") {
        return match value {
            1.0 => "matched once".into(),
            v => format!("matched {} times", reason::format_value(metric, v)),
        };
    }
    if kind == Some("script") && short.ends_with("_status") {
        return format!("reports {}", reason::script_word(value));
    }
    if short.ends_with("_oper_up") || short.ends_with("_admin_up") {
        return words("up", "down");
    }
    if short.ends_with("_up") {
        let port = kind == Some("port") || short.starts_with("port_") || short.starts_with("udp_");
        return match (port, on) {
            (true, _) => words("open", "closed"),
            (false, true) => "answers".into(),
            (false, false) if kind == Some("http") || short.starts_with("http_") => "fails".into(),
            (false, false) => "does not answer".into(),
        };
    }
    match short.rsplit('_').next() {
        Some("active") => words("active", "inactive"),
        Some("loaded") => words("loaded", "not loaded"),
        Some("installed") => words("installed", "not installed"),
        _ => format!("is {}", reason::format_value(metric, value)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn check(kind: &str, name: &str, params: Value) -> Value {
        serde_json::to_value(CheckRef::new(kind.into(), name.into(), &params, None)).unwrap()
    }

    #[test]
    fn a_check_is_named_by_what_it_watches() {
        let port = check(
            "port",
            "port_80",
            json!({"port": "80", "host": "127.0.0.1"}),
        );
        assert_eq!(title("monitorflow_port_80_up", "", &port), "Port 80");
        assert_eq!(
            title("monitorflow_port_80_connect_seconds", "", &port),
            "Port 80 · connection time"
        );
        let site = check(
            "http",
            "http",
            json!({"url": "https://my-shop.example.com:443/"}),
        );
        assert_eq!(
            title("monitorflow_http_up", "", &site),
            "Website my-shop.example.com"
        );
        let nginx = check(
            "systemd",
            "service_nginx",
            json!({"units": "nginx.service"}),
        );
        assert_eq!(
            title("monitorflow_service_nginx_active", "nginx.service", &nginx),
            "Service nginx"
        );
        let mut far = check("port", "db", json!({"port": 5432, "host": "192.0.2.5"}));
        far["probe"] = "relay".into();
        assert_eq!(
            title("monitorflow_db_up", "relay-paris", &far),
            "Port 5432 of 192.0.2.5 from relay-paris"
        );
    }

    #[test]
    fn a_metric_without_its_check_is_named_from_its_name() {
        let title = |metric: &str, instance: &str| title(metric, instance, &Value::Null);
        assert_eq!(title("monitorflow_port_80_up", ""), "Port 80");
        assert_eq!(title("monitorflow_udp_53_up", ""), "UDP port 53");
        assert_eq!(
            title("monitorflow_service_nginx_active", ""),
            "Service nginx"
        );
        assert_eq!(title("monitorflow_services_active", "DFSR"), "Service DFSR");
        assert_eq!(
            title("monitorflow_http_127_0_0_1_up", ""),
            "Website 127.0.0.1"
        );
        assert_eq!(title("monitorflow_http_up", ""), "Website");
        assert_eq!(
            title("monitorflow_disk_used_ratio", "/var"),
            "Disk used /var"
        );
        assert_eq!(title("monitorflow_cpu_usage_ratio", "total"), "CPU usage");
        assert_eq!(title("monitorflow_backup_age", "db"), "backup_age db");
    }

    #[test]
    fn a_check_is_named_without_a_metric() {
        let site = check("http", "http", json!({"url": "https://shop.example.com"}));
        assert_eq!(check_named("http", &site), "Website shop.example.com");
        let none = Value::Null;
        assert_eq!(check_named("port_80", &none), "Port 80");
        assert_eq!(check_named("service_nginx", &none), "Service nginx");
        assert_eq!(check_named("backup", &none), "backup");
    }

    #[test]
    fn a_state_reads_in_words() {
        let none = Value::Null;
        assert_eq!(state("monitorflow_port_80_up", 0.0, &none), "is closed");
        assert_eq!(state("monitorflow_http_up", 0.0, &none), "fails");
        assert_eq!(state("monitorflow_ping_up", 0.0, &none), "does not answer");
        assert_eq!(
            state("monitorflow_service_nginx_active", 0.0, &none),
            "is inactive"
        );
        assert_eq!(
            state("monitorflow_disk_used_ratio", 0.972, &none),
            "is 97.2%"
        );
        let script = check("script", "backup", json!({"script": "backup.sh"}));
        assert_eq!(
            state("monitorflow_backup_status", 2.0, &script),
            "reports critical"
        );
    }

    #[test]
    fn no_credential_leaves_with_a_check() {
        let check = check(
            "http",
            "http",
            json!({"url": "https://alice:pw@shop.example.com/a?token=x#y", "password": "pw",
                   "headers": "Authorization: x"}),
        );
        assert_eq!(
            check["params"],
            json!({"url": "https://shop.example.com/a"})
        );
    }
}
