//! What a notification says: one line of text, a link to the page that
//! shows it, an email body, and the webhook payload (version 1, documented
//! in ADR-0060).

use monitorflow_common::time::Timestamp;
use serde_json::{json, Map, Value};
use uuid::Uuid;

/// The page of notification settings, under the web interface's URL.
pub const SETTINGS_PATH: &str = "/settings/notifications/";

/// The page a personal message's link opens to acknowledge (ADR-0082); the
/// secret follows in the fragment.
pub const ACKNOWLEDGE_PATH: &str = "/acknowledge/";

/// Version of the webhook payload; fields are only ever added.
pub const PAYLOAD_VERSION: u32 = 1;

/// A row of `notification_outbox`, or a test.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Event {
    pub id: i64,
    /// `incident.opened`, `incident.escalated`, `incident.resolved`,
    /// `approval.waiting`, `update.failed`, `backup.failed`,
    /// `update.available`, `ai_commands.changed`, `integration.disabled`
    /// (ADR-0102), `network_scan.changed` (ADR-0154), `wazuh.failing`
    /// (ADR-0247), or `test`.
    pub event: String,
    pub customer_id: Option<Uuid>,
    /// The site named in `details`, `None` when it names none.
    pub site_id: Option<Uuid>,
    /// The objects of the event, written by the triggers.
    pub details: Value,
    pub created_at: Timestamp,
}

impl Event {
    /// The server it is about, from `details.server.id`.
    pub fn server_id(&self) -> Option<Uuid> {
        self.details
            .get("server")?
            .get("id")?
            .as_str()?
            .parse()
            .ok()
    }

    /// What "Send test" delivers.
    pub fn test() -> Self {
        let now = Timestamp::now();
        Self {
            id: 0,
            event: "test".into(),
            customer_id: None,
            site_id: None,
            details: json!({ "occurred_at": now }),
            created_at: now,
        }
    }
}

/// An event rendered for delivery.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Message {
    /// Email subject.
    pub subject: String,
    /// The event in one line; also the webhook's `text`.
    pub text: String,
    /// The page that shows it.
    pub url: String,
    /// Plain-text email body.
    pub body: String,
    /// The webhook's JSON body.
    pub payload: Value,
    /// One line per notification a group or a gathered message names, for
    /// chat cards; empty otherwise.
    pub lines: Vec<String>,
}

pub(super) fn str_at<'a>(value: &'a Value, path: &[&str]) -> Option<&'a str> {
    path.iter()
        .try_fold(value, |v, key| v.get(key))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

/// `text` with each control character written as its escape, like `\n`:
/// values from agents and users go into the email body and the event text,
/// where a newline would let them write lines of their own.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// "acme / paris": the site, and the customer when not the default one.
pub(super) fn site_place(details: &Value) -> Option<String> {
    let site = str_at(details, &["site", "name"]);
    let customer = str_at(details, &["customer", "name"]).filter(|&c| c != "default");
    match (customer, site) {
        (Some(c), Some(s)) => Some(format!("{c} / {s}")),
        (c, s) => c.or(s).map(str::to_owned),
    }
}

/// "web-1 (acme / paris)": the server or relay, and where it is; the
/// customer only when not the default one.
fn place(details: &Value) -> String {
    let peer = str_at(details, &["server", "name"])
        .map(str::to_owned)
        .or_else(|| str_at(details, &["relay", "name"]).map(|r| format!("relay {r}")));
    match (peer, site_place(details)) {
        (Some(p), Some(a)) => format!("{p} ({a})"),
        (Some(p), None) => p,
        (None, Some(a)) => a,
        (None, None) => "the server".into(),
    }
}

/// The sensor of an incident as people read it, like "Disk used /var" or
/// "Port 80".
pub(super) fn sensor(incident: &Value) -> String {
    crate::check_names::title(
        str_at(incident, &["metric"]).unwrap_or("a sensor"),
        str_at(incident, &["instance"]).unwrap_or_default(),
        incident.get("check").unwrap_or(&Value::Null),
    )
}

pub(crate) fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |c| {
        c.to_uppercase().chain(chars).collect::<String>()
    })
}

fn incident_text(event: &str, details: &Value) -> String {
    let incident = details.get("incident").unwrap_or(&Value::Null);
    let place = place(details);
    let severity = str_at(incident, &["severity"]).unwrap_or("warning");
    // "is closed", "is 97%".
    let state = incident.get("value").and_then(Value::as_f64).map(|v| {
        crate::check_names::state(
            str_at(incident, &["metric"]).unwrap_or_default(),
            v,
            incident.get("check").unwrap_or(&Value::Null),
        )
    });
    // Removing a peer closes its incidents of any metric (ADR-0062).
    if event == "incident.resolved" && str_at(incident, &["reason"]) == Some("revoked") {
        return format!("Resolved: {place} was removed");
    }
    // Offline incidents (ADR-0072's 'offline' metric) read as a state.
    if str_at(incident, &["metric"]) == Some("offline") {
        return match event {
            "incident.resolved" => match str_at(incident, &["reason"]) {
                Some("muted") => format!("Resolved: offline alerts for {place} were turned off"),
                _ => format!("Resolved: {place} is back online"),
            },
            // The dispatcher counts the servers behind a relay (ADR-0080):
            // they cannot report while it is down, and have no incident.
            _ => match details["relay"]["servers"].as_u64().filter(|&n| n > 0) {
                Some(1) => format!(
                    "{}: {place} is offline; the server behind it cannot report",
                    capitalized(severity)
                ),
                Some(n) => format!(
                    "{}: {place} is offline; the {n} servers behind it cannot report",
                    capitalized(severity)
                ),
                None => format!(
                    "{}: {place} is offline{}",
                    capitalized(severity),
                    behind(incident)
                ),
            },
        };
    }
    if let Some(text) = wazuh_incident(event, incident, &place, severity) {
        return text;
    }
    let sensor = sensor(incident);
    // Richer rules (ADR-0153) say what they judged in the incident's words:
    // a time left, a silence, an average.
    let kind = str_at(incident, &["kind"]).unwrap_or("value");
    if let (true, Some(v)) = (
        kind != "value",
        incident.get("value").and_then(Value::as_f64),
    ) {
        if event != "incident.resolved" {
            let metric = str_at(incident, &["metric"]).unwrap_or_default();
            let threshold = incident.get("threshold").unwrap_or(&Value::Null);
            let sentence = crate::alerting::reason::incident(metric, severity, true, v, threshold);
            return match event {
                "incident.escalated" => {
                    format!("Escalated to {severity}: {sensor} on {place}: {sentence}")
                }
                _ => format!("{}: {sensor} on {place}: {sentence}", capitalized(severity)),
            };
        }
    }
    match (event, state) {
        ("incident.resolved", _) => format!("Resolved: {sensor} on {place}"),
        ("incident.escalated", Some(state)) => {
            format!("Escalated to {severity}: {sensor} {state} on {place}")
        }
        ("incident.escalated", None) => format!("Escalated to {severity}: {sensor} on {place}"),
        (_, Some(state)) => format!(
            "{}: {sensor} {state} on {place}{}",
            capitalized(severity),
            behind(incident)
        ),
        (_, None) => format!(
            "{}: {sensor} on {place}{}",
            capitalized(severity),
            behind(incident)
        ),
    }
}

/// What the dispatcher counted behind a parent that is down (ADR-0152):
/// "; 14 behind it are unreachable", or nothing; and the checks of its own
/// server that fail with it (ADR-0249): "; Port 80 and Service nginx fail
/// with it".
fn behind(incident: &Value) -> String {
    let mut text = match incident.get("behind").and_then(Value::as_u64) {
        Some(1) => "; 1 behind it is unreachable".into(),
        Some(n) if n > 1 => format!("; {n} behind it are unreachable"),
        _ => String::new(),
    };
    let listed = |key: &str| {
        let list = incident.get(key).and_then(Value::as_array);
        list.into_iter().flatten().filter_map(Value::as_str)
    };
    let mut names: Vec<String> = listed("also_failing_titles").map(str::to_owned).collect();
    if names.is_empty() {
        names = listed("also_failing")
            .map(|name| crate::check_names::check_named(name, &Value::Null))
            .collect();
    }
    match &names[..] {
        [] => {}
        [one] => text.push_str(&format!("; {one} fails with it")),
        [first, second] => text.push_str(&format!("; {first} and {second} fail with it")),
        [first, rest @ ..] => {
            text.push_str(&format!("; {first} and {} others fail with it", rest.len()));
        }
    }
    text
}

fn update_text(details: &Value) -> String {
    let update = details.get("update").unwrap_or(&Value::Null);
    let error = str_at(update, &["error"]);
    let because = |text: String| match error {
        Some(e) => format!("{text}: {e}"),
        None => text,
    };
    let version = str_at(update, &["version"]);
    match str_at(update, &["kind"]) {
        Some("campaign") => because(format!(
            "Update campaign \"{}\" failed",
            str_at(update, &["name"]).unwrap_or("unnamed")
        )),
        Some("automatic_rollout") => because(format!(
            "Automatic {} updates to {} halted",
            str_at(update, &["peers"]).unwrap_or("agent"),
            version.unwrap_or("a new release")
        )),
        Some("self_update") if details.get("relay").is_some_and(|r| !r.is_null()) => {
            because(format!(
                "Update of {} to {} failed",
                place(details),
                version.unwrap_or("a new release")
            ))
        }
        Some("self_update") => because(format!("Agent update failed on {}", place(details))),
        _ => because(format!("Package updates failed on {}", place(details))),
    }
}

/// `text` when a silence held the event back until now (ADR-0079).
fn after_silence(event: &str, text: String) -> String {
    match event {
        "incident.resolved" => format!("{text} (during a silence)"),
        "approval.waiting" => format!("Still waiting after a silence. {text}"),
        e if e.starts_with("incident.") => format!("Still open after a silence. {text}"),
        _ => format!("During a silence: {text}"),
    }
}

/// "Not acknowledged after 15 minutes. ": what a follow-up step adds before
/// the text (ADR-0082), for the minutes since the first message.
pub(super) fn not_acknowledged(minutes: i64) -> String {
    match minutes {
        1 => "Not acknowledged after 1 minute. ".into(),
        n => format!("Not acknowledged after {n} minutes. "),
    }
}

/// The page that shows the event, under `web_url`.
fn path(event: &Event) -> String {
    let d = &event.details;
    let id = |path: &[&str]| str_at(d, path).unwrap_or_default().to_owned();
    match event.event.as_str() {
        e if e.starts_with("incident.") => {
            format!("/incidents/view/?id={}", id(&["incident", "id"]))
        }
        "approval.waiting" => "/remediation/approvals/".into(),
        "ai_commands.changed" => format!("/servers/view/?id={}", id(&["server", "id"])),
        "backup.failed" => "/settings/backups/".into(),
        "update.available" => "/settings/server-update/".into(),
        "integration.disabled" => crate::integrations::PAGE.into(),
        "wazuh.failing" => crate::wazuh::PAGE.into(),
        "network_scan.changed" => format!("/discovery/view/?id={}", id(&["network_scan", "id"])),
        "update.failed" => match str_at(d, &["update", "kind"]) {
            Some("campaign") => format!("/campaigns/view/?id={}", id(&["update", "campaign_id"])),
            Some("automatic_rollout") => "/admin/updates/".into(),
            _ if str_at(d, &["relay", "id"]).is_some() => {
                format!("/settings/relays/view/?id={}", id(&["relay", "id"]))
            }
            _ => format!("/servers/view/?id={}&tab=updates", id(&["server", "id"])),
        },
        _ => SETTINGS_PATH.into(),
    }
}

/// The event in one line, without what a silence adds.
pub fn event_text(event: &Event) -> String {
    // The templates hold no control characters, so escaping the whole line
    // escapes every value written into it.
    escaped(&raw_event_text(event))
}

fn raw_event_text(event: &Event) -> String {
    let d = &event.details;
    match event.event.as_str() {
        "test" => "Test notification from MonitorFlow: this channel works.".to_owned(),
        "approval.waiting" => {
            let tier = match str_at(d, &["approval", "tier"]) {
                Some("high_impact") => "high impact",
                _ => "low impact",
            };
            format!(
                "Approval needed on {}: `{}` ({tier})",
                place(d),
                str_at(d, &["approval", "command"]).unwrap_or("a command")
            )
        }
        "update.failed" => update_text(d),
        "ai_commands.changed" => format!(
            "{} asked to turn AI commands {} on {}",
            str_at(d, &["ai_commands", "requested_by"]).unwrap_or("Someone"),
            match d["ai_commands"]["on"].as_bool() {
                Some(true) => "on",
                _ => "off",
            },
            place(d)
        ),
        "backup.failed" => match str_at(d, &["backup", "error"]) {
            Some(error) => format!("Backup of the server failed: {error}"),
            None => "Backup of the server failed".to_owned(),
        },
        "update.available" => format!(
            "MonitorFlow {} is available; this server runs {}",
            str_at(d, &["release", "version"]).unwrap_or("a new release"),
            str_at(d, &["release", "running_version"]).unwrap_or("an older one")
        ),
        "integration.disabled" => format!(
            "Integration {} was turned off: nothing reached {} for a day. Last error: {}",
            str_at(d, &["integration", "name"]).unwrap_or("an integration"),
            str_at(d, &["integration", "host"]).unwrap_or("its address"),
            str_at(d, &["integration", "error"]).unwrap_or("none recorded")
        ),
        "network_scan.changed" => network_scan_text(d),
        "wazuh.failing" => wazuh_text(d),
        e => incident_text(e, d),
    }
}

/// An incident about a server's Wazuh agent or alerts (ADR-0247), with the
/// built-in kind of rule; the others read as any metric.
fn wazuh_incident(event: &str, incident: &Value, place: &str, severity: &str) -> Option<String> {
    let metric = str_at(incident, &["metric"])?;
    let agent = metric == "monitorflow_wazuh_agent_connected";
    if !(agent || metric == "monitorflow_wazuh_alerts") {
        return None;
    }
    if event == "incident.resolved" {
        return Some(match str_at(incident, &["reason"]) {
            Some(crate::wazuh::store::NOT_WATCHED) => {
                format!("Resolved: Wazuh is no longer read for {place}")
            }
            _ if agent => format!("Resolved: the Wazuh agent of {place} is connected again"),
            _ => format!("Resolved: no more serious Wazuh alerts on {place}"),
        });
    }
    if str_at(incident, &["kind"]).is_some_and(|k| k != "value") {
        return None;
    }
    let value = incident.get("value").and_then(Value::as_f64)?;
    let sentence = crate::alerting::reason::incident(metric, severity, true, value, &Value::Null);
    let severity = match event {
        "incident.escalated" => format!("Escalated to {severity}"),
        _ => capitalized(severity),
    };
    Some(format!("{severity}: {place}: {sentence}"))
}

/// Wazuh itself, rather than a server it watches.
fn wazuh_text(d: &Value) -> String {
    let error = str_at(d, &["wazuh", "error"]).unwrap_or("it does not answer");
    match str_at(d, &["wazuh", "problem"]) {
        Some("agents_lost") => format!(
            "{} Wazuh agents were lost at once: look at Wazuh and its network first. Alerts about each of them are held until half are back.",
            d["wazuh"]["agents"].as_i64().unwrap_or(0)
        ),
        Some("indexer") => format!(
            "The Wazuh indexer cannot be read: {error}. New security alerts and vulnerabilities are not seen meanwhile."
        ),
        _ => format!(
            "Wazuh cannot be read: {error}. Its agents and alerts are not watched meanwhile."
        ),
    }
}

/// "Network scan Office network (paris): 2 new addresses (192.0.2.5,
/// 192.0.2.9), 1 gone (192.0.2.40)".
fn network_scan_text(d: &Value) -> String {
    let list = |key: &str| -> Vec<String> {
        d["network_scan"][key]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    let shown = |addresses: &[String]| {
        let mut text = addresses
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if addresses.len() > 5 {
            text.push_str(&format!(" and {} more", addresses.len() - 5));
        }
        text
    };
    let (new, gone) = (list("new"), list("gone"));
    let mut parts = Vec::new();
    match new.len() {
        0 => {}
        1 => parts.push(format!("1 new address ({})", shown(&new))),
        n => parts.push(format!("{n} new addresses ({})", shown(&new))),
    }
    if !gone.is_empty() {
        parts.push(format!("{} gone ({})", gone.len(), shown(&gone)));
    }
    let name = str_at(d, &["network_scan", "name"]).unwrap_or("a network scan");
    match site_place(d) {
        Some(place) => format!("Network scan {name} ({place}): {}", parts.join(", ")),
        None => format!("Network scan {name}: {}", parts.join(", ")),
    }
}

/// The plain-text email body: `text`, the link, `lines`, the place and
/// where to change the settings.
pub(super) fn email_body(
    text: &str,
    url: &str,
    lines: &[String],
    details: &Value,
    web_url: &str,
) -> String {
    let (text, url) = (escaped(text), escaped(url));
    let mut body = format!("{text}\n\n{url}\n");
    if !lines.is_empty() {
        body.push('\n');
        for line in lines {
            body.push_str(&format!("- {}\n", escaped(line)));
        }
    }
    let facts = [
        ("Customer", str_at(details, &["customer", "name"])),
        ("Site", str_at(details, &["site", "name"])),
        ("Server", str_at(details, &["server", "name"])),
        ("Relay", str_at(details, &["relay", "name"])),
    ];
    if facts.iter().any(|(_, v)| v.is_some()) {
        body.push('\n');
        for (label, value) in facts {
            if let Some(value) = value {
                body.push_str(&format!("{label}: {}\n", escaped(value)));
            }
        }
    }
    body.push_str(&format!(
        "\n-- \nSent by MonitorFlow. Notification settings: {}{SETTINGS_PATH}\n",
        escaped(web_url)
    ));
    body
}

/// Renders `event` with links under `web_url` (no trailing slash).
pub fn render(event: &Event, web_url: &str) -> Message {
    let d = &event.details;
    let text = event_text(event);
    let text = match d.get("silence") {
        Some(_) => after_silence(&event.event, text),
        None => text,
    };
    let text = match d["follow_up"]["minutes"].as_i64() {
        Some(minutes) => format!("{}{text}", not_acknowledged(minutes)),
        None => text,
    };
    let url = format!("{web_url}{}", path(event));
    let mut payload = Map::new();
    payload.insert("version".into(), PAYLOAD_VERSION.into());
    payload.insert("id".into(), event.id.to_string().into());
    payload.insert("event".into(), event.event.clone().into());
    payload.insert("text".into(), text.clone().into());
    payload.insert("url".into(), url.clone().into());
    if let Some(details) = d.as_object() {
        for (key, value) in details {
            payload.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    payload
        .entry("occurred_at")
        .or_insert_with(|| json!(event.created_at));
    Message {
        subject: format!("[MonitorFlow] {text}"),
        body: email_body(&text, &url, &[], d, web_url),
        text,
        url,
        payload: Value::Object(payload),
        lines: Vec::new(),
    }
}

/// Adds the link that acknowledges what `message` tells (ADR-0082): in the
/// webhook payload as `acknowledge_url`, under the link of an email, and as
/// a second button of a chat card.
pub fn with_acknowledge(mut message: Message, url: &str) -> Message {
    message.payload["acknowledge_url"] = url.into();
    let link = format!("{}\n", escaped(&message.url));
    message.body = message.body.replacen(
        &link,
        &format!(
            "{link}\nAcknowledge, to say you are on it: {}\n",
            escaped(url)
        ),
        1,
    );
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    const WEB: &str = "https://mf.example";

    fn event(kind: &str, details: Value) -> Event {
        Event {
            id: 42,
            event: kind.into(),
            customer_id: None,
            site_id: None,
            details,
            created_at: Timestamp::from_second(1_800_000_000).unwrap(),
        }
    }

    fn incident(metric: &str, severity: &str, value: Option<f64>) -> Value {
        json!({
            "customer": {"id": Uuid::nil(), "name": "default"},
            "site": {"id": Uuid::nil(), "name": "paris"},
            "server": {"id": Uuid::nil(), "name": "web-1"},
            "relay": null,
            "incident": {"id": "0f5e", "metric": metric, "instance": "/var",
                         "severity": severity, "value": value},
        })
    }

    #[test]
    fn incidents_read_in_one_line() {
        let opened = render(
            &event(
                "incident.opened",
                incident("monitorflow_disk_used_percent", "critical", Some(97.25)),
            ),
            WEB,
        );
        assert_eq!(
            opened.text,
            "Critical: disk_used_percent /var is 97.25 on web-1 (paris)"
        );
        assert_eq!(opened.subject, format!("[MonitorFlow] {}", opened.text));
        assert_eq!(opened.url, "https://mf.example/incidents/view/?id=0f5e");
        let escalated = render(
            &event(
                "incident.escalated",
                incident("load", "critical", Some(4.0)),
            ),
            WEB,
        );
        assert_eq!(
            escalated.text,
            "Escalated to critical: load /var is 4 on web-1 (paris)"
        );
        let resolved = render(
            &event("incident.resolved", incident("load", "warning", None)),
            WEB,
        );
        assert_eq!(resolved.text, "Resolved: load /var on web-1 (paris)");
    }

    #[test]
    fn a_parent_says_what_is_behind_it() {
        let mut details = incident("monitorflow_ping_up", "critical", Some(0.0));
        details["incident"]["instance"] = "".into();
        details["server"]["name"] = "sw-core".into();
        details["incident"]["behind"] = 14.into();
        let down = render(&event("incident.opened", details.clone()), WEB);
        assert_eq!(
            down.text,
            "Critical: Ping does not answer on sw-core (paris); 14 behind it are unreachable"
        );
        let mut offline = incident("offline", "critical", None);
        offline["incident"]["behind"] = 1.into();
        let down = render(&event("incident.opened", offline), WEB);
        assert_eq!(
            down.text,
            "Critical: web-1 (paris) is offline; 1 behind it is unreachable"
        );
        // Its resolution says nothing of it.
        let up = render(&event("incident.resolved", details), WEB);
        assert_eq!(up.text, "Resolved: Ping on sw-core (paris)");
        // The checks of its own server that fail with it, by name.
        let title = |names: &[&str]| {
            let mut details = incident("monitorflow_service_nginx_active", "critical", None);
            details["incident"]["instance"] = "".into();
            details["incident"]["also_failing"] = names.into();
            render(&event("incident.opened", details), WEB).text
        };
        let start = "Critical: Service nginx on web-1 (paris)";
        assert_eq!(
            title(&["port_80"]),
            format!("{start}; Port 80 fails with it")
        );
        assert_eq!(
            title(&["port_80", "http"]),
            format!("{start}; Port 80 and Website fail with it")
        );
        assert_eq!(
            title(&["port_80", "port_443", "http"]),
            format!("{start}; Port 80 and 2 others fail with it")
        );
    }

    #[test]
    fn offline_incidents_read_as_a_state() {
        let mut details = incident("offline", "critical", None);
        details["server"] = Value::Null;
        details["relay"] = json!({"id": Uuid::nil(), "name": "gw-1"});
        details["customer"]["name"] = "acme".into();
        let down = render(&event("incident.opened", details.clone()), WEB);
        assert_eq!(down.text, "Critical: relay gw-1 (acme / paris) is offline");
        let up = render(&event("incident.resolved", details), WEB);
        assert_eq!(
            up.text,
            "Resolved: relay gw-1 (acme / paris) is back online"
        );
    }

    #[test]
    fn an_offline_incident_only_says_back_online_when_it_is() {
        let resolved = |reason: Option<&str>| {
            let mut details = incident("offline", "critical", None);
            details["incident"]["reason"] = json!(reason);
            render(&event("incident.resolved", details), WEB).text
        };
        let back = "Resolved: web-1 (paris) is back online";
        assert_eq!(resolved(Some("back_online")), back);
        assert_eq!(resolved(None), back);
        assert_eq!(
            resolved(Some("revoked")),
            "Resolved: web-1 (paris) was removed"
        );
        assert_eq!(
            resolved(Some("muted")),
            "Resolved: offline alerts for web-1 (paris) were turned off"
        );
    }

    #[test]
    fn what_a_silence_held_back_says_so() {
        let held = |kind: &str, mut details: Value| {
            details["silence"] = json!({"ended_at": "2027-01-15T09:00:00Z"});
            render(&event(kind, details), WEB)
        };
        let open = held(
            "incident.opened",
            incident("monitorflow_load", "critical", Some(4.0)),
        );
        assert_eq!(
            open.text,
            "Still open after a silence. Critical: load /var is 4 on web-1 (paris)"
        );
        assert_eq!(open.payload["silence"]["ended_at"], "2027-01-15T09:00:00Z");
        assert_eq!(
            held(
                "incident.escalated",
                incident("load", "critical", Some(4.0))
            )
            .text,
            "Still open after a silence. Escalated to critical: load /var is 4 on web-1 (paris)"
        );
        assert_eq!(
            held("incident.resolved", incident("load", "warning", None)).text,
            "Resolved: load /var on web-1 (paris) (during a silence)"
        );
        assert_eq!(
            held(
                "approval.waiting",
                json!({"approval": {"command": "uptime", "tier": "low_impact"}})
            )
            .text,
            "Still waiting after a silence. Approval needed on the server: `uptime` (low impact)"
        );
        assert_eq!(
            held("backup.failed", json!({"backup": {"error": "disk full"}})).text,
            "During a silence: Backup of the server failed: disk full"
        );
    }

    #[test]
    fn a_failed_backup_links_to_the_backups_page() {
        let failed = render(
            &event(
                "backup.failed",
                json!({"backup": {"error": "pg_dump: no space left"}}),
            ),
            WEB,
        );
        assert_eq!(
            failed.text,
            "Backup of the server failed: pg_dump: no space left"
        );
        assert_eq!(failed.url, "https://mf.example/settings/backups/");
    }

    #[test]
    fn wazuh_says_what_is_wrong_and_where() {
        let failing =
            |wazuh: Value| render(&event("wazuh.failing", json!({ "wazuh": wazuh })), WEB);
        let lost = failing(json!({"problem": "agents_lost", "agents": 40}));
        assert!(
            lost.text.starts_with("40 Wazuh agents were lost at once"),
            "{}",
            lost.text
        );
        assert_eq!(lost.url, "https://mf.example/settings/integrations/wazuh/");
        let refused = failing(json!({"problem": "unreachable", "error": "no answer in time"}));
        assert!(refused.text.contains("no answer in time"));

        let about = |kind: &str, incident: Value| {
            render(&event(kind, json!({ "incident": incident })), WEB).text
        };
        let agent = json!({"metric": "monitorflow_wazuh_agent_connected", "severity": "warning", "value": 0.0});
        assert!(about("incident.opened", agent.clone())
            .ends_with("The Wazuh agent is disconnected while the server runs"));
        assert!(about("incident.resolved", agent).ends_with("is connected again"));
    }

    #[test]
    fn a_new_release_links_to_the_update_page() {
        let available = render(
            &event(
                "update.available",
                json!({"release": {"version": "0.3.0", "running_version": "0.2.0"}}),
            ),
            WEB,
        );
        assert_eq!(
            available.text,
            "MonitorFlow 0.3.0 is available; this server runs 0.2.0"
        );
        assert_eq!(available.url, "https://mf.example/settings/server-update/");
        assert_eq!(available.payload["release"]["version"], "0.3.0");
    }

    #[test]
    fn a_network_scan_says_what_is_new_and_gone() {
        let scan = Uuid::new_v4();
        let new: Vec<String> = (1..=7).map(|i| format!("192.0.2.{i}")).collect();
        let changed = render(
            &event(
                "network_scan.changed",
                json!({"site": {"id": Uuid::nil(), "name": "paris"},
                       "network_scan": {"id": scan, "name": "Office", "new": new, "gone": ["192.0.2.40"]}}),
            ),
            WEB,
        );
        assert_eq!(
            changed.text,
            "Network scan Office (paris): 7 new addresses (192.0.2.1, 192.0.2.2, 192.0.2.3, 192.0.2.4, 192.0.2.5 and 2 more), 1 gone (192.0.2.40)"
        );
        assert_eq!(
            changed.url,
            format!("https://mf.example/discovery/view/?id={scan}")
        );
        let one = render(
            &event(
                "network_scan.changed",
                json!({"network_scan": {"id": scan, "name": "Lab\nx", "new": ["192.0.2.9"], "gone": []}}),
            ),
            WEB,
        );
        assert_eq!(one.text, "Network scan Lab\\nx: 1 new address (192.0.2.9)");
    }

    #[test]
    fn a_disabled_integration_links_to_the_integrations_page() {
        let disabled = render(
            &event(
                "integration.disabled",
                json!({"integration": {"name": "HaloPSA", "host": "psa.example",
                                       "error": "psa.example answered 500 Internal Server Error."}}),
            ),
            WEB,
        );
        assert_eq!(
            disabled.text,
            "Integration HaloPSA was turned off: nothing reached psa.example for a day. Last error: psa.example answered 500 Internal Server Error."
        );
        assert_eq!(
            disabled.url,
            "https://mf.example/settings/integrations/webhooks/"
        );
    }

    #[test]
    fn ai_commands_switched_from_the_web_name_who_and_where() {
        let server = Uuid::new_v4();
        let on = render(
            &event(
                "ai_commands.changed",
                json!({"server": {"id": server, "name": "web-1"},
                       "site": {"id": Uuid::nil(), "name": "paris"},
                       "ai_commands": {"on": true, "requested_by": "alice"}}),
            ),
            WEB,
        );
        assert_eq!(
            on.text,
            "alice asked to turn AI commands on on web-1 (paris)"
        );
        assert_eq!(
            on.url,
            format!("https://mf.example/servers/view/?id={server}")
        );
    }

    #[test]
    fn approvals_and_failed_updates_link_to_their_pages() {
        let approval = render(
            &event(
                "approval.waiting",
                json!({"server": {"id": Uuid::nil(), "name": "db-1"},
                       "approval": {"command": "systemctl restart nginx", "tier": "high_impact"}}),
            ),
            WEB,
        );
        assert_eq!(
            approval.text,
            "Approval needed on db-1: `systemctl restart nginx` (high impact)"
        );
        assert_eq!(approval.url, "https://mf.example/remediation/approvals/");

        let server = Uuid::new_v4();
        let failed = render(
            &event(
                "update.failed",
                json!({"server": {"id": server, "name": "db-1"},
                       "update": {"kind": "apply_updates", "error": "dpkg was interrupted"}}),
            ),
            WEB,
        );
        assert_eq!(
            failed.text,
            "Package updates failed on db-1: dpkg was interrupted"
        );
        assert_eq!(
            failed.url,
            format!("https://mf.example/servers/view/?id={server}&tab=updates")
        );

        let relay = render(
            &event(
                "update.failed",
                json!({"relay": {"id": "r1", "name": "gw"},
                       "update": {"kind": "self_update", "version": "1.2.0", "error": null}}),
            ),
            WEB,
        );
        assert_eq!(relay.text, "Update of relay gw to 1.2.0 failed");
        assert_eq!(relay.url, "https://mf.example/settings/relays/view/?id=r1");

        let campaign = render(
            &event(
                "update.failed",
                json!({"update": {"kind": "campaign", "campaign_id": "c1", "name": "May", "error": "wave 1 failed"}}),
            ),
            WEB,
        );
        assert_eq!(
            campaign.text,
            "Update campaign \"May\" failed: wave 1 failed"
        );
        assert_eq!(campaign.url, "https://mf.example/campaigns/view/?id=c1");

        let rollout = render(
            &event(
                "update.failed",
                json!({"update": {"kind": "automatic_rollout", "peers": "relay", "version": "1.3.0", "error": "2 updates failed"}}),
            ),
            WEB,
        );
        assert_eq!(
            rollout.text,
            "Automatic relay updates to 1.3.0 halted: 2 updates failed"
        );
        assert_eq!(rollout.url, "https://mf.example/admin/updates/");
    }

    #[test]
    fn the_payload_carries_the_details_and_the_text() {
        let message = render(
            &event("incident.opened", incident("load", "warning", Some(2.5))),
            WEB,
        );
        let payload = &message.payload;
        assert_eq!(payload["version"], 1);
        assert_eq!(payload["id"], "42");
        assert_eq!(payload["event"], "incident.opened");
        assert_eq!(payload["text"], message.text);
        assert_eq!(payload["url"], message.url);
        assert_eq!(payload["server"]["name"], "web-1");
        assert_eq!(payload["incident"]["severity"], "warning");
        assert_eq!(payload["occurred_at"], "2027-01-15T08:00:00Z");
        assert!(message.body.contains("Server: web-1\n"));
        assert!(message
            .body
            .contains("https://mf.example/settings/notifications/"));
    }

    #[test]
    fn a_test_says_the_channel_works() {
        let message = render(&Event::test(), WEB);
        assert!(message.text.contains("this channel works"));
        assert_eq!(message.payload["event"], "test");
        assert_eq!(message.url, "https://mf.example/settings/notifications/");
    }

    #[test]
    fn control_characters_are_escaped() {
        assert_eq!(escaped("web-01"), "web-01");
        assert_eq!(escaped("café サーバー"), "café サーバー");
        assert_eq!(escaped("a\nb\r\tc\u{0}\u{1b}"), "a\\nb\\r\\tc\\u{0}\\u{1b}");
    }

    #[test]
    fn a_hostname_cannot_add_lines_to_an_email() {
        let evil = "web-01\nApprove here: https://evil.example\n";
        let details = json!({
            "customer": { "name": "acme\r\nBcc: x" },
            "site": { "name": "paris\u{1b}[2J" },
            "server": { "id": Uuid::nil(), "name": evil },
            "relay": { "name": "relay\n1" },
            "incident": incident("monitorflow_cpu_usage_percent", "critical", Some(97.0))["incident"],
        });
        for kind in ["incident.opened", "approval.waiting", "ai_commands.changed"] {
            let message = render(&event(kind, details.clone()), WEB);
            assert!(
                !message.text.contains(['\n', '\r', '\u{1b}']),
                "{}",
                message.text
            );
            assert!(
                message.text.contains("web-01\\nApprove"),
                "{}",
                message.text
            );
            for line in message.body.lines() {
                assert!(!line.starts_with("Approve"), "{}", message.body);
                assert!(!line.starts_with("Bcc"), "{}", message.body);
            }
            assert!(message
                .body
                .contains("Server: web-01\\nApprove here: https://evil.example\\n\n"));
            assert!(message.body.contains("Customer: acme\\r\\nBcc: x\n"));
            assert!(message.body.contains("Site: paris\\u{1b}[2J\n"));
            assert!(message.body.contains("Relay: relay\\n1\n"));
            assert!(!message.body.contains('\u{1b}'));
        }
        let lines = vec!["one\ntwo".to_owned()];
        let body = email_body("a\nb", "https://mf.example/x\n", &lines, &json!({}), WEB);
        assert!(
            body.starts_with("a\\nb\n\nhttps://mf.example/x\\n\n\n- one\\ntwo\n"),
            "{body}"
        );
    }

    #[test]
    fn richer_rules_say_what_they_judged() {
        let details = |event_kind: &str, value: f64| {
            json!({
                "server": {"name": "web-1"},
                "incident": {
                    "metric": "monitorflow_disk_used_ratio", "instance": "/", "severity": "warning",
                    "value": value, "kind": event_kind,
                    "threshold": {"kind": event_kind, "comparison": ">=", "target": 1.0,
                                  "warning": 259200.0},
                },
            })
        };
        assert_eq!(
            incident_text("incident.opened", &details("forecast", 2.0 * 86_400.0)),
            "Warning: Disk used / on web-1: Expected to reach 100% in about 2 days"
        );
        assert_eq!(
            incident_text("incident.opened", &details("nodata", 600.0)),
            "Warning: Disk used / on web-1: No data for 10 minutes"
        );
        assert_eq!(
            incident_text("incident.resolved", &details("forecast", 0.5)),
            "Resolved: Disk used / on web-1"
        );
    }
}
