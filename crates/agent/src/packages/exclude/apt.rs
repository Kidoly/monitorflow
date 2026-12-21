//! apt with exclusions (ADR-0237): every upgrade named, each excluded
//! package with an upgrade pending named at its installed version, and
//! the line simulated until apt can satisfy it.

use monitorflow_common::proto::v1::PackageManager;

use super::excluded;
use crate::packages::apt::{Apt, Candidate};
use crate::packages::exec::Tools;
use crate::packages::update::{
    apt_refresh, apt_upgrade, Outcome, UpdateKind, UpdateSpec, NONINTERACTIVE,
};
use crate::packages::{valid_name, PackageError};

/// Most simulations of the apt line before giving up.
pub const MAX_ROUNDS: usize = 10;

/// What an apt update with exclusions names.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct AptPlan {
    /// Upgraded by name.
    pub names: Vec<String>,
    /// Excluded packages with an upgrade pending, as `name=version` at
    /// their installed version.
    pub pins: Vec<String>,
    /// Their names, for the output.
    pub excluded: Vec<String>,
}

/// Whether `version` is a Debian version apt can take after `=`.
fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version.as_bytes()[0].is_ascii_alphanumeric()
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+~:-".contains(&b))
}

/// The plan of `spec` from what `apt-get -s dist-upgrade` would upgrade:
/// what the update asks less what is excluded, and every excluded package
/// with an upgrade pending kept at its installed version.
pub fn apt_plan(spec: &UpdateSpec, candidates: &[Candidate]) -> Result<AptPlan, PackageError> {
    let mut plan = AptPlan::default();
    let upgrades = candidates.iter().filter(|c| valid_name(&c.name));
    for candidate in upgrades {
        let Some(installed) = &candidate.installed else {
            continue;
        };
        if excluded(&spec.exclude, PackageManager::Apt, &candidate.name) {
            if !valid_version(installed) {
                return Err(PackageError::Helper(format!(
                    "cannot keep {} at version {}",
                    candidate.name,
                    installed.escape_debug()
                )));
            }
            plan.pins.push(format!("{}={installed}", candidate.name));
            plan.excluded.push(candidate.name.clone());
            continue;
        }
        let wanted = match spec.kind {
            UpdateKind::All => true,
            UpdateKind::Security => {
                candidate.security
                    && (spec.packages.is_empty() || spec.packages.contains(&candidate.name))
            }
            UpdateKind::Named => false,
        };
        if wanted {
            plan.names.push(candidate.name.clone());
        }
    }
    // A named update names what it was given, pending or not, as without
    // exclusions; the excluded ones were left out before.
    if spec.kind == UpdateKind::Named {
        plan.names = spec.packages.clone();
    }
    Ok(plan)
}

/// The `apt-get` line upgrading `names` and holding `pins` where they are.
pub fn apt_line(names: &[String], pins: &[String]) -> Vec<String> {
    let mut packages = names.to_vec();
    packages.extend(pins.iter().cloned());
    apt_upgrade(&packages)
}

/// The packages apt names under "The following packages have unmet
/// dependencies:", each with why, in its first relation that is not met:
/// `libncurses6` and `needs libtinfo6 (= 6.3-2ubuntu0.4)`.
pub fn parse_unmet(text: &str) -> Vec<(String, String)> {
    let mut broken: Vec<(String, String)> = Vec::new();
    let mut current: Option<String> = None;
    let mut inside = false;
    for line in text.lines() {
        if line.starts_with("The following packages have unmet dependencies") {
            inside = true;
            continue;
        }
        if !inside {
            continue;
        }
        if !line.starts_with(' ') {
            break;
        }
        let relation = match line.split_once(" : ") {
            Some((name, rest)) => {
                current = Some(name.trim().to_owned());
                rest
            }
            None => line,
        };
        let Some(name) = &current else {
            continue;
        };
        if broken.iter().any(|(n, _)| n == name) {
            continue;
        }
        let (kind, what) = match relation.trim().split_once(": ") {
            Some(pair) => pair,
            None => continue,
        };
        let what = what.split(" but ").next().unwrap_or(what).trim();
        let why = match kind {
            "Depends" | "PreDepends" => format!("needs {what}"),
            "Breaks" => format!("breaks {what}"),
            "Conflicts" => format!("conflicts with {what}"),
            _ => continue,
        };
        broken.push((name.clone(), why));
    }
    broken
}

/// An apt update with exclusions: refresh, plan from the simulation of
/// `dist-upgrade`, then simulate the line until it holds, leaving out
/// each upgrade that needs an excluded package, and run it.
pub async fn run(spec: &UpdateSpec, tools: &Tools, outcome: &mut Outcome) {
    if !outcome.step(tools.direct(&[], &tools.apt_get, &apt_refresh()).await) {
        return;
    }
    let plan = match Apt::new(tools.clone()).simulate().await {
        Ok(candidates) => apt_plan(spec, &candidates),
        Err(error) => Err(error),
    };
    let plan = match plan {
        Ok(plan) => plan,
        Err(error) => {
            outcome.error = Some(error);
            return;
        }
    };
    if !plan.excluded.is_empty() {
        outcome.note(format!(
            "kept at the installed version, excluded: {}",
            plan.excluded.join(" ")
        ));
    }
    let mut names = plan.names;
    for _ in 0..MAX_ROUNDS {
        if names.is_empty() {
            return;
        }
        let line = apt_line(&names, &plan.pins);
        let mut simulation = vec!["-s".to_owned()];
        simulation.extend(line.iter().cloned());
        let run = match tools
            .direct(&[("LC_ALL", "C")], &tools.apt_get, &simulation)
            .await
        {
            Ok(run) => run,
            Err(error) => {
                outcome.error = Some(error);
                return;
            }
        };
        if run.success() {
            outcome.upgraded = true;
            outcome.step(tools.direct(&NONINTERACTIVE, &tools.apt_get, &line).await);
            return;
        }
        let broken: Vec<(String, String)> = parse_unmet(&String::from_utf8_lossy(&run.stdout))
            .into_iter()
            .filter(|(name, _)| names.contains(name))
            .collect();
        if broken.is_empty() {
            outcome.step(Ok(run));
            return;
        }
        for (name, why) in &broken {
            outcome.note(format!("{name} not upgraded: {why}"));
        }
        names.retain(|name| !broken.iter().any(|(b, _)| b == name));
    }
    outcome.error = Some(PackageError::Helper(format!(
        "apt still finds unmet dependencies after {MAX_ROUNDS} tries"
    )));
}

#[cfg(test)]
mod tests;
