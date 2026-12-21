//! systemd's services, as the agent's user sees them: `systemctl
//! list-units --all` for the units systemd loaded, then `list-unit-files`
//! for those that exist but are not loaded (never started, disabled).
//! Templates (`getty@.service`) are left out: only their instances run.

use std::collections::BTreeMap;
use std::process::Stdio;
use std::time::Duration;

use monitorflow_common::proto::v1::ServiceInfo;
use monitorflow_common::remote_tools::service::{start, state};
use tokio::process::Command;

use crate::discovery::valid_unit;

/// Where `systemctl` is: `/usr/bin`, or `/bin` where `/usr` is not merged.
const SYSTEMCTL: [&str; 2] = ["/usr/bin/systemctl", "/bin/systemctl"];
/// Longest one `systemctl` list may take.
const TIMEOUT: Duration = Duration::from_secs(20);

/// One line of `systemctl list-units`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub name: String,
    /// `loaded`, `not-found`, `masked`, `error`...
    pub load: String,
    /// `active`, `inactive`, `failed`, `activating`, `deactivating`...
    pub active: String,
    /// `running`, `exited`, `dead`, `auto-restart`...
    pub sub: String,
    pub description: String,
}

/// `systemctl list-units --type=service --all --plain --no-legend`:
/// `UNIT LOAD ACTIVE SUB DESCRIPTION`, the description holding spaces.
/// Older systemd prints `●` before a failed or missing unit even with
/// `--plain`.
pub fn parse_units(text: &str) -> Vec<Unit> {
    text.lines()
        .filter_map(|line| {
            let line = line
                .trim_start()
                .trim_start_matches(['●', '*'])
                .trim_start();
            let (name, rest) = word(line)?;
            let (load, rest) = word(rest)?;
            let (active, rest) = word(rest)?;
            let (sub, rest) = word(rest).unwrap_or((rest.trim(), ""));
            Some(Unit {
                name: name.to_owned(),
                load: load.to_owned(),
                active: active.to_owned(),
                sub: sub.to_owned(),
                description: rest.trim().to_owned(),
            })
        })
        .filter(|u| valid_unit(&u.name) && !template(&u.name))
        .collect()
}

/// `systemctl list-unit-files --type=service --plain --no-legend`:
/// `UNIT STATE [PRESET]`, by unit.
pub fn parse_unit_files(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let (name, rest) = word(line.trim_start())?;
            let (state, _) = word(rest)?;
            valid_unit(name).then(|| (name.to_owned(), state.to_owned()))
        })
        .collect()
}

/// The first word of `text` and what follows it.
fn word(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    if text.is_empty() {
        return None;
    }
    Some(match text.find(char::is_whitespace) {
        Some(end) => (&text[..end], &text[end..]),
        None => (text, ""),
    })
}

/// A template, `name@.service`, which never runs itself.
pub fn template(unit: &str) -> bool {
    unit.ends_with("@.service")
}

/// The template of an instance: `getty@tty1.service` gives
/// `getty@.service`.
fn template_of(unit: &str) -> Option<String> {
    let (name, _) = unit.split_once('@')?;
    Some(format!("{name}@.service"))
}

/// The tab's state for systemd's `ActiveState`.
pub fn state_of(active: &str) -> &'static str {
    match active {
        "active" | "reloading" | "refreshing" => state::RUNNING,
        "inactive" => state::STOPPED,
        "failed" => state::FAILED,
        "activating" => state::STARTING,
        "deactivating" => state::STOPPING,
        _ => state::OTHER,
    }
}

/// The tab's start at boot for a unit file's state: `enable` and
/// `disable` act on `enabled` and `disabled` units only.
pub fn start_of(file_state: &str) -> &'static str {
    match file_state {
        "enabled" | "enabled-runtime" | "linked" | "linked-runtime" => start::AUTOMATIC,
        "disabled" => start::MANUAL,
        "masked" | "masked-runtime" => start::DISABLED,
        _ => start::STATIC,
    }
}

/// The units systemd loaded, with their unit file's state (or their
/// template's), then the unit files never loaded, stopped. Units systemd
/// only heard of (`not-found`) and that do not run are left out.
pub fn merge(units: Vec<Unit>, files: &BTreeMap<String, String>) -> Vec<ServiceInfo> {
    let file_state = |name: &str| {
        files
            .get(name)
            .or_else(|| template_of(name).and_then(|t| files.get(&t)))
            .cloned()
            .unwrap_or_default()
    };
    let mut services: BTreeMap<String, ServiceInfo> = BTreeMap::new();
    for unit in units {
        if unit.load == "not-found" && state_of(&unit.active) == state::STOPPED {
            continue;
        }
        let file = file_state(&unit.name);
        services.insert(
            unit.name.clone(),
            ServiceInfo {
                start: start_of(&file).to_owned(),
                state: state_of(&unit.active).to_owned(),
                detail: format!("{} ({})", unit.active, unit.sub),
                start_detail: file,
                description: unit.description,
                name: unit.name,
                ..ServiceInfo::default()
            },
        );
    }
    for (name, file) in files {
        if template(name) || services.contains_key(name) {
            continue;
        }
        services.insert(
            name.clone(),
            ServiceInfo {
                name: name.clone(),
                state: state::STOPPED.to_owned(),
                detail: "inactive (dead)".to_owned(),
                start: start_of(file).to_owned(),
                start_detail: file.clone(),
                ..ServiceInfo::default()
            },
        );
    }
    services.into_values().collect()
}

/// `systemctl` by full path, as root runs it for changes.
pub fn systemctl_path() -> &'static str {
    SYSTEMCTL
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
        .unwrap_or(SYSTEMCTL[0])
}

/// `systemctl args…`, its output as text, within [`TIMEOUT`].
async fn systemctl(args: &[&str]) -> std::io::Result<String> {
    let mut command = Command::new(systemctl_path());
    command
        .args(args)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(TIMEOUT, command.output())
        .await
        .map_err(|_| std::io::Error::other("systemctl did not answer in 20 seconds"))??;
    if !output.status.success() {
        let why = String::from_utf8_lossy(&output.stderr);
        return Err(std::io::Error::other(format!(
            "systemctl {} failed: {}",
            args.first().unwrap_or(&""),
            why.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Every service of the machine, by name.
pub async fn list() -> std::io::Result<Vec<ServiceInfo>> {
    let common = [
        "--type=service",
        "--plain",
        "--no-legend",
        "--no-pager",
        "--full",
    ];
    let units = systemctl(&[&["list-units", "--all"][..], &common[..]].concat()).await?;
    let files = systemctl(&[&["list-unit-files"][..], &common[..]].concat()).await?;
    Ok(merge(parse_units(&units), &parse_unit_files(&files)))
}
