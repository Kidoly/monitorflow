//! Package exclusions (ADR-0237): the grammar of a rule of a site, a
//! server or a campaign, the platform it reaches, and whether it matches a
//! package. The API, the server building commands, the agent and its
//! update helper all check and match with these.

use std::collections::HashSet;

use crate::command::valid_windows_update_name;
use crate::proto::v1::{PackageExclusion, PackageManager};
use crate::third_party::{valid_flatpak_id, valid_id};

/// Most rules a site, a server or a campaign holds.
pub const MAX_RULES: usize = 200;
/// Most exclusions one command carries: a site's, a server's and a
/// campaign's rules together.
pub const MAX_EXCLUDE: usize = 3 * MAX_RULES;
/// Longest pattern of a distribution package, as a package name.
pub const MAX_PACKAGE_PATTERN: usize = 128;
/// Longest Flatpak pattern, as a ref.
pub const MAX_FLATPAK_PATTERN: usize = 400;
/// Longest snap pattern, a name with its instance key.
pub const MAX_SNAP_PATTERN: usize = 51;

/// What a rule names, as the API writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A package of the OS's own manager: apt or dnf by name or pattern,
    /// or a Windows update by KB number or update ID.
    Os,
    Winget,
    Flatpak,
    Snap,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Os, Kind::Winget, Kind::Flatpak, Kind::Snap];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Os => "os",
            Self::Winget => "winget",
            Self::Flatpak => "flatpak",
            Self::Snap => "snap",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == name)
    }
}

/// The platform a valid rule reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Windows,
}

/// Why a rule, a list of rules or an exclusion of a command is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RuleError {
    #[error("unknown manager `{0}`: os, winget, flatpak or snap")]
    UnknownManager(String),
    #[error("`{0}` is neither a package name or pattern nor a KB number or update ID")]
    InvalidOs(String),
    #[error("`{0}` is not a winget package ID")]
    InvalidWinget(String),
    #[error("`{0}` is not a Flatpak application ID, ref or pattern")]
    InvalidFlatpak(String),
    #[error("`{0}` is not a snap name or pattern")]
    InvalidSnap(String),
    #[error("`{0}` matches every package")]
    Everything(String),
    #[error("`{0}`: Windows updates are excluded by exact KB number or update ID, without `*`")]
    WindowsPattern(String),
    #[error("more than {0} exclusions")]
    TooMany(usize),
    #[error("{0} `{1}` is excluded twice")]
    Duplicate(&'static str, String),
    #[error("an exclusion names a manager this host does not use")]
    WrongManager,
}

/// Whether `pattern`, with every `*` taken out, still says something.
fn not_only_stars(pattern: &str) -> bool {
    pattern.bytes().any(|b| b != b'*')
}

/// A distribution package name or pattern: the bytes of a package name
/// and `*`, starting with a letter, a digit or `*`. dnf takes it in
/// `--exclude=`, attached, so it can never read as an option.
pub fn valid_package_pattern(pattern: &str) -> bool {
    (1..=MAX_PACKAGE_PATTERN).contains(&pattern.len())
        && pattern
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'*')
        && pattern
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+:-*".contains(&b))
}

/// A Flatpak application ID or ref, or a pattern of the same bytes.
fn valid_flatpak_pattern(pattern: &str) -> bool {
    if !pattern.contains('*') {
        return valid_flatpak_id(pattern) || valid_id(PackageManager::Flatpak, pattern);
    }
    pattern.len() <= MAX_FLATPAK_PATTERN
        && pattern
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic() || b"_*".contains(b))
        && pattern
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/*".contains(&b))
}

/// A snap name, or a pattern of the same bytes.
fn valid_snap_pattern(pattern: &str) -> bool {
    if !pattern.contains('*') {
        return valid_id(PackageManager::Snap, pattern);
    }
    pattern.len() <= MAX_SNAP_PATTERN
        && !pattern.starts_with('-')
        && pattern
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_*".contains(&b))
}

/// `KB50*`: someone wanted a pattern of Windows updates, which holds do
/// not take. Read as a package pattern, it would silently match nothing.
fn looks_like_kb_pattern(pattern: &str) -> bool {
    pattern.contains('*')
        && pattern
            .get(..2)
            .is_some_and(|p| p.eq_ignore_ascii_case("kb"))
        && pattern
            .bytes()
            .skip(2)
            .all(|b| b.is_ascii_digit() || b == b'*')
}

/// The platform the rule `kind` `pattern` reaches, or why it is refused.
/// A KB number or update ID is a Windows `os` rule; any other `os` rule is
/// for the distributions' managers (ADR-0049's split of named packages).
pub fn check_rule(kind: Kind, pattern: &str) -> Result<Platform, RuleError> {
    let bad = || pattern.escape_debug().to_string();
    let platform = match kind {
        Kind::Os if valid_windows_update_name(pattern) => return Ok(Platform::Windows),
        Kind::Os if looks_like_kb_pattern(pattern) => return Err(RuleError::WindowsPattern(bad())),
        Kind::Os if valid_package_pattern(pattern) => Platform::Linux,
        Kind::Os => return Err(RuleError::InvalidOs(bad())),
        Kind::Winget if valid_id(PackageManager::Winget, pattern) => return Ok(Platform::Windows),
        Kind::Winget => return Err(RuleError::InvalidWinget(bad())),
        Kind::Flatpak if valid_flatpak_pattern(pattern) => Platform::Linux,
        Kind::Flatpak => return Err(RuleError::InvalidFlatpak(bad())),
        Kind::Snap if valid_snap_pattern(pattern) => Platform::Linux,
        Kind::Snap => return Err(RuleError::InvalidSnap(bad())),
    };
    if !not_only_stars(pattern) {
        return Err(RuleError::Everything(bad()));
    }
    Ok(platform)
}

/// Checks a list of rules: at most [`MAX_RULES`], each valid, none twice.
/// Windows names and winget IDs compare without case, as their tools do.
pub fn check_rules<'a>(rules: impl IntoIterator<Item = (Kind, &'a str)>) -> Result<(), RuleError> {
    let mut seen = HashSet::new();
    for (count, (kind, pattern)) in rules.into_iter().enumerate() {
        if count >= MAX_RULES {
            return Err(RuleError::TooMany(MAX_RULES));
        }
        let platform = check_rule(kind, pattern)?;
        let folded = match platform {
            Platform::Windows => pattern.to_ascii_lowercase(),
            Platform::Linux => pattern.to_owned(),
        };
        if !seen.insert((kind, folded)) {
            return Err(RuleError::Duplicate(kind.as_str(), pattern.to_owned()));
        }
    }
    Ok(())
}

/// Whether `text` matches `pattern`, where `*` stands for any run of
/// characters, possibly empty, and every other byte for itself.
pub fn glob(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0, 0);
    // The last `*` seen and the text position it was tried from.
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            // Let the last `*` take one more byte.
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|b| *b == b'*')
}

/// The application ID of a Flatpak ref `kind/id/arch/branch`.
fn flatpak_app_id(reference: &str) -> Option<&str> {
    reference.split('/').nth(1)
}

/// Whether the valid rule `kind` `pattern` matches `name`: an OS package
/// name, a KB number or update ID, a winget package ID, a Flatpak ref or a
/// snap name. A Flatpak rule matches a ref or its application ID.
pub fn matches(kind: Kind, pattern: &str, name: &str) -> bool {
    match kind {
        Kind::Os if valid_windows_update_name(pattern) => pattern.eq_ignore_ascii_case(name),
        Kind::Winget => pattern.eq_ignore_ascii_case(name),
        Kind::Os | Kind::Snap => glob(pattern, name),
        Kind::Flatpak => {
            glob(pattern, name) || flatpak_app_id(name).is_some_and(|id| glob(pattern, id))
        }
    }
}

/// The kind of rules an exclusion of a command for `manager` comes from.
fn kind_of(manager: PackageManager) -> Option<Kind> {
    match manager {
        PackageManager::Apt | PackageManager::Dnf => Some(Kind::Os),
        PackageManager::Flatpak => Some(Kind::Flatpak),
        PackageManager::Snap => Some(Kind::Snap),
        PackageManager::Winget | PackageManager::Unspecified => None,
    }
}

/// Checks the `exclude` of an `ApplyUpdates` for a Linux host whose own
/// manager is `os` (apt or dnf): at most [`MAX_EXCLUDE`], each for `os`,
/// Flatpak or snap, with a Linux pattern.
pub fn check_exclude(exclude: &[PackageExclusion], os: PackageManager) -> Result<(), RuleError> {
    if exclude.len() > MAX_EXCLUDE {
        return Err(RuleError::TooMany(MAX_EXCLUDE));
    }
    for exclusion in exclude {
        let manager =
            PackageManager::try_from(exclusion.manager).map_err(|_| RuleError::WrongManager)?;
        let fits = match manager {
            PackageManager::Apt | PackageManager::Dnf => manager == os,
            PackageManager::Flatpak | PackageManager::Snap => true,
            _ => false,
        };
        let kind = kind_of(manager)
            .filter(|_| fits)
            .ok_or(RuleError::WrongManager)?;
        if check_rule(kind, &exclusion.pattern)? != Platform::Linux {
            return Err(RuleError::InvalidOs(
                exclusion.pattern.escape_debug().to_string(),
            ));
        }
    }
    Ok(())
}

/// The first pattern of `exclude` for `manager` that matches `name`.
pub fn excluded_by<'a>(
    exclude: &'a [PackageExclusion],
    manager: PackageManager,
    name: &str,
) -> Option<&'a str> {
    let kind = kind_of(manager)?;
    exclude
        .iter()
        .filter(|e| e.manager == i32::from(manager))
        .find(|e| matches(kind, &e.pattern, name))
        .map(|e| e.pattern.as_str())
}

#[cfg(test)]
mod tests;
