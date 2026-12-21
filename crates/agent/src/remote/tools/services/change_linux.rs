//! Changing a systemd service as root (ADR-0241): the `remote-change`
//! helper's side of `service_change` on Linux.
//!
//! The unit must be a service of systemd's grammar, never a template; the
//! agent and the firewall are never stopped, restarted or disabled
//! ([`protected`]). The helper runs `systemctl <action> -- <unit>` by
//! full path and waits for its job at most 90 seconds, then answers what
//! the unit was before and is after, for the audit log.

use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use monitorflow_common::proto::v1::{tool_answer, ServiceChange, ToolAnswer, ToolChanged};
use monitorflow_common::remote_tools::service::action;
use monitorflow_common::remote_tools::{code, error, protected};

use super::linux::{systemctl_path, template};
use crate::discovery::valid_unit;

/// Longest a change may take, its job included.
const CHANGE_TIMEOUT: Duration = Duration::from_secs(90);
/// Longest reading a unit's state may take.
const SHOW_TIMEOUT: Duration = Duration::from_secs(20);
/// Bytes of `systemctl`'s error kept for the answer.
const ERROR_TAIL: usize = 1024;

/// What `systemctl show` says of a unit, the parts the tab names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shown {
    pub load: String,
    pub active: String,
    pub sub: String,
    pub file: String,
}

impl Shown {
    /// `active (running), enabled`, for the audit log.
    pub fn words(&self) -> String {
        let file = if self.file.is_empty() {
            "no unit file"
        } else {
            &self.file
        };
        format!("{} ({}), {file}", self.active, self.sub)
    }
}

/// `systemctl show -p LoadState,ActiveState,SubState,UnitFileState`:
/// `Key=value` lines.
pub fn parse_show(text: &str) -> Shown {
    let mut shown = Shown::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().to_owned();
        match key {
            "LoadState" => shown.load = value,
            "ActiveState" => shown.active = value,
            "SubState" => shown.sub = value,
            "UnitFileState" => shown.file = value,
            _ => {}
        }
    }
    shown
}

/// Why a request is refused before anything runs, or `None`.
pub fn refusal(request: &ServiceChange) -> Option<ToolAnswer> {
    let (unit, act) = (request.name.as_str(), request.action.as_str());
    if !action::ALL.contains(&act) {
        return Some(error(
            code::INVALID,
            format!(
                "`{}` is not an action of the Services tab",
                act.escape_debug()
            ),
        ));
    }
    if !valid_unit(unit) || template(unit) {
        return Some(error(
            code::INVALID,
            format!(
                "`{}` is not the name of a systemd service",
                unit.escape_debug()
            ),
        ));
    }
    if protected::service_action(unit, act, false) {
        return Some(error(
            code::PROTECTED,
            format!(
                "{unit} cannot be {} from the Services tab",
                action::done(act)
            ),
        ));
    }
    None
}

/// `systemctl args…` within `timeout`: whether it succeeded, and the end
/// of what it wrote on stderr.
fn systemctl(args: &[&str], timeout: Duration) -> Result<(bool, String), String> {
    let mut child = Command::new(systemctl_path())
        .args(args)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run systemctl: {e}"))?;
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        thread::spawn(move || {
            let mut text = String::new();
            if let Some(pipe) = pipe {
                let _ = pipe.take(64 * 1024).read_to_string(&mut text);
            }
            text
        })
    };
    let stdout = read(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let stderr = read(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "systemctl {} did not finish in {} seconds",
                    args.first().unwrap_or(&""),
                    timeout.as_secs()
                ));
            }
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("cannot wait for systemctl: {e}")),
        }
    };
    let out = stdout.join().unwrap_or_default();
    let err = stderr.join().unwrap_or_default();
    if status.success() {
        return Ok((true, out));
    }
    let err = err.trim();
    let tail = &err[err.floor_char_boundary(err.len().saturating_sub(ERROR_TAIL))..];
    Ok((false, tail.to_owned()))
}

/// What the unit is now.
fn show(unit: &str) -> Result<Shown, String> {
    match systemctl(
        &[
            "show",
            "-p",
            "LoadState,ActiveState,SubState,UnitFileState",
            "--",
            unit,
        ],
        SHOW_TIMEOUT,
    )? {
        (true, out) => Ok(parse_show(&out)),
        (false, why) => Err(format!("cannot read {unit}: {why}")),
    }
}

/// Runs the change `request` asks for, once [`refusal`] found nothing.
pub fn change(request: &ServiceChange) -> ToolAnswer {
    if let Some(refused) = refusal(request) {
        return refused;
    }
    let (unit, act) = (request.name.as_str(), request.action.as_str());
    let before = match show(unit) {
        Ok(shown) if shown.load == "not-found" => {
            return error(
                code::NOT_FOUND,
                format!("{unit} does not exist on this server"),
            );
        }
        Ok(shown) => shown,
        Err(why) => return error(code::FAILED, why),
    };
    let ran = systemctl(&[act, "--", unit], CHANGE_TIMEOUT);
    let after = show(unit).map(|s| s.words()).unwrap_or_default();
    match ran {
        Ok((true, _)) => ToolAnswer {
            body: Some(tool_answer::Body::Changed(Box::new(ToolChanged {
                message: format!("{unit} {}", action::done(act)),
                name: unit.to_owned(),
                before: before.words(),
                after,
                ..ToolChanged::default()
            }))),
        },
        Ok((false, why)) => error(
            code::FAILED,
            format!("systemctl {act} {unit} failed: {why}"),
        ),
        Err(why) => error(code::FAILED, why),
    }
}
