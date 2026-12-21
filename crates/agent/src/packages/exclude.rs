//! Package exclusions in the `packages update` helper (ADR-0237): the
//! packages and apps an update leaves alone, as the signed command lists
//! them. Nothing is written on the host for them: apt names what it
//! upgrades and keeps each excluded package at its installed version
//! ([`apt`]), dnf takes `--exclude`, Flatpak and snap name what they
//! update.

pub mod apt;

use monitorflow_common::exclusion::{self, excluded_by};
use monitorflow_common::proto::v1::{PackageExclusion, PackageManager};
use monitorflow_common::third_party::key;

use super::update::{Outcome, UpdateSpec};
use super::PackageError;
use crate::os::OsFamily;

/// The distribution's own manager on a host of `family`.
pub fn os_manager(family: OsFamily) -> Option<PackageManager> {
    match family {
        OsFamily::Debian => Some(PackageManager::Apt),
        OsFamily::Rhel => Some(PackageManager::Dnf),
        _ => None,
    }
}

/// Checks `exclude` for a host of `family`: the rules of its own manager,
/// Flatpak or snap, each valid.
pub fn check(exclude: &[PackageExclusion], family: OsFamily) -> Result<(), PackageError> {
    if exclude.is_empty() {
        return Ok(());
    }
    let os = os_manager(family).ok_or(PackageError::Unavailable)?;
    exclusion::check_exclude(exclude, os)
        .map_err(|e| PackageError::Helper(format!("refused exclusion: {e}")))
}

/// Whether a rule of `exclude` for `manager` matches `name`; an apt
/// package's `:arch` is left out.
pub fn excluded(exclude: &[PackageExclusion], manager: PackageManager, name: &str) -> bool {
    let name = match manager {
        PackageManager::Apt => name.split_once(':').map_or(name, |(base, _)| base),
        _ => name,
    };
    excluded_by(exclude, manager, name).is_some()
}

/// The line the helper prints first: `exclusions: linux-image-* (apt),
/// core* (snap)`.
pub fn describe(exclude: &[PackageExclusion]) -> String {
    let rules: Vec<String> = exclude
        .iter()
        .map(|e| format!("{} ({})", e.pattern, key(e.manager()).unwrap_or("unknown")))
        .collect();
    format!("exclusions: {}", rules.join(", "))
}

/// `spec` without the OS packages it names that a rule excludes, each
/// noted; `None` when it named some and none is left.
pub fn leave_out_named(
    spec: &UpdateSpec,
    os: PackageManager,
    outcome: &mut Outcome,
) -> Option<UpdateSpec> {
    let (left, gone): (Vec<String>, Vec<String>) = spec
        .packages
        .iter()
        .cloned()
        .partition(|name| !excluded(&spec.exclude, os, name));
    if !gone.is_empty() {
        outcome.note(format!("not upgraded, excluded: {}", gone.join(" ")));
    }
    if !spec.packages.is_empty() && left.is_empty() {
        return None;
    }
    Some(UpdateSpec {
        packages: left,
        ..spec.clone()
    })
}

/// The `dnf` options of the rules of `exclude` for dnf, before the
/// command: dnf then leaves out an upgrade that needs an excluded package
/// rather than fail (`best=False`).
pub fn dnf_options(exclude: &[PackageExclusion]) -> Vec<String> {
    let patterns: Vec<&str> = exclude
        .iter()
        .filter(|e| e.manager() == PackageManager::Dnf)
        .map(|e| e.pattern.as_str())
        .collect();
    if patterns.is_empty() {
        return Vec::new();
    }
    let mut options = vec!["--setopt=best=False".to_owned()];
    options.extend(patterns.iter().map(|p| format!("--exclude={p}")));
    options
}

/// The IDs of `installed` to update for `manager` when an update asks
/// for all of them (`ids` empty) or for `ids`: those no rule excludes,
/// sorted, and those left out. `None` in the first place means every
/// pending one, as without exclusions.
pub fn apps(
    manager: PackageManager,
    ids: &[String],
    installed: &[String],
    exclude: &[PackageExclusion],
) -> (Option<Vec<String>>, Vec<String>) {
    let from = if ids.is_empty() { installed } else { ids };
    let (mut kept, mut gone): (Vec<String>, Vec<String>) = from
        .iter()
        .cloned()
        .partition(|id| !excluded(exclude, manager, id));
    kept.sort();
    gone.sort();
    if ids.is_empty() && gone.is_empty() {
        return (None, gone);
    }
    (Some(kept), gone)
}

#[cfg(test)]
mod tests;
