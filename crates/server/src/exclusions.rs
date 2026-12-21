//! Package exclusions (ADR-0237): the rules of sites and servers, kept in
//! `package_exclusions`, and which of them apply to a server's packages. A
//! campaign keeps its own in `campaigns.exclude`. The grammar and the
//! matching are `monitorflow_common::exclusion`'s.

use monitorflow_common::exclusion::{self, Kind, Platform};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

/// One rule, as the API takes and gives it.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    sqlx::FromRow,
    utoipa::ToSchema,
)]
#[schema(as = PackageExclusion)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// `os`: a package of the distribution (apt, dnf), by name or with
    /// `*` for any run of characters, or a Windows update by its KB number
    /// or update ID, exact; `winget`: a winget package ID, exact;
    /// `flatpak`: an application ID or ref, `*` allowed; `snap`: a snap
    /// name, `*` allowed.
    pub manager: String,
    /// The name or pattern, like `linux-image-*`, `postgresql-16`,
    /// `KB5034441`, `Mozilla.Firefox` or `org.mozilla.firefox`.
    pub pattern: String,
}

impl Rule {
    pub fn new(manager: &str, pattern: &str) -> Self {
        Self {
            manager: manager.to_owned(),
            pattern: pattern.to_owned(),
        }
    }

    pub fn kind(&self) -> Option<Kind> {
        Kind::parse(&self.manager)
    }

    /// The platform the rule reaches; `None` when it is not valid.
    pub fn platform(&self) -> Option<Platform> {
        exclusion::check_rule(self.kind()?, &self.pattern).ok()
    }

    /// Whether the rule matches `name`, of its own manager.
    pub fn matches(&self, name: &str) -> bool {
        self.kind()
            .is_some_and(|kind| exclusion::matches(kind, &self.pattern, name))
    }
}

/// Checks the rules of one site, server or campaign: at most
/// [`exclusion::MAX_RULES`], each valid, none twice.
pub fn check(rules: &[Rule]) -> Result<(), String> {
    let mut kinds = Vec::with_capacity(rules.len());
    for rule in rules {
        let kind = rule.kind().ok_or_else(|| {
            exclusion::RuleError::UnknownManager(rule.manager.escape_debug().to_string())
                .to_string()
        })?;
        kinds.push((kind, rule.pattern.as_str()));
    }
    exclusion::check_rules(kinds).map_err(|e| e.to_string())
}

/// The platform of a server of `os_family`; `None` for the families that
/// take no updates.
fn platform_of(os_family: &str) -> Option<Platform> {
    match os_family {
        "windows" => Some(Platform::Windows),
        "debian" | "rhel" => Some(Platform::Linux),
        _ => None,
    }
}

/// Whether a rule of `rules` leaves alone the OS package `name` of a
/// server of `os_family`: a package name, or a Windows update's KB number
/// or ID.
pub fn excludes_package(rules: &[Rule], os_family: &str, name: &str) -> bool {
    let Some(platform) = platform_of(os_family) else {
        return false;
    };
    rules.iter().any(|rule| {
        rule.kind() == Some(Kind::Os) && rule.platform() == Some(platform) && rule.matches(name)
    })
}

/// Whether a rule of `rules` leaves alone the app `id` of the third-party
/// manager `manager` (`winget`, `flatpak` or `snap`).
pub fn excludes_app(rules: &[Rule], manager: &str, id: &str) -> bool {
    rules
        .iter()
        .any(|rule| rule.manager == manager && rule.platform().is_some() && rule.matches(id))
}

/// Who a list of rules belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Site(Uuid),
    Server(Uuid),
}

impl Owner {
    fn columns(self) -> (Option<Uuid>, Option<Uuid>) {
        match self {
            Self::Site(id) => (Some(id), None),
            Self::Server(id) => (None, Some(id)),
        }
    }
}

/// The rules of `owner`, by manager and pattern.
pub async fn of(db: impl PgExecutor<'_>, owner: Owner) -> Result<Vec<Rule>, sqlx::Error> {
    let (site, server) = owner.columns();
    sqlx::query_as(
        "SELECT manager, pattern FROM package_exclusions
         WHERE site_id = $1 OR server_id = $2
         ORDER BY manager, pattern",
    )
    .bind(site)
    .bind(server)
    .fetch_all(db)
    .await
}

/// The rules of the server `server` and of its site, which both apply to
/// it.
pub async fn for_server(db: impl PgExecutor<'_>, server: Uuid) -> Result<Vec<Rule>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT e.manager, e.pattern
         FROM servers s JOIN package_exclusions e
             ON e.site_id = s.site_id OR e.server_id = s.id
         WHERE s.id = $1
         ORDER BY e.manager, e.pattern",
    )
    .bind(server)
    .fetch_all(db)
    .await
}

/// What a change of a list of rules added and removed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub added: Vec<Rule>,
    pub removed: Vec<Rule>,
}

impl Change {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty()
    }
}

/// What turning `before` into `after` adds and removes, in the order of
/// `after` and `before`.
pub fn change(before: &[Rule], after: &[Rule]) -> Change {
    Change {
        added: after
            .iter()
            .filter(|r| !before.contains(r))
            .cloned()
            .collect(),
        removed: before
            .iter()
            .filter(|r| !after.contains(r))
            .cloned()
            .collect(),
    }
}

/// Replaces the rules of `owner` with `rules`, already checked, in the
/// caller's transaction, which locked the owner's row. Returns what
/// changed.
pub async fn replace(
    tx: &mut PgConnection,
    owner: Owner,
    rules: &[Rule],
) -> Result<Change, sqlx::Error> {
    let before = of(&mut *tx, owner).await?;
    let change = change(&before, rules);
    let (site, server) = owner.columns();
    for rule in &change.removed {
        sqlx::query(
            "DELETE FROM package_exclusions
             WHERE (site_id = $1 OR server_id = $2) AND manager = $3 AND pattern = $4",
        )
        .bind(site)
        .bind(server)
        .bind(&rule.manager)
        .bind(&rule.pattern)
        .execute(&mut *tx)
        .await?;
    }
    let (managers, patterns): (Vec<&str>, Vec<&str>) = change
        .added
        .iter()
        .map(|r| (r.manager.as_str(), r.pattern.as_str()))
        .unzip();
    sqlx::query(
        "INSERT INTO package_exclusions (site_id, server_id, manager, pattern)
         SELECT $1, $2, manager, pattern FROM UNNEST($3::text[], $4::text[]) AS r (manager, pattern)",
    )
    .bind(site)
    .bind(server)
    .bind(managers)
    .bind(patterns)
    .execute(&mut *tx)
    .await?;
    Ok(change)
}

/// Stores whether the agent `peer_id` applies `ApplyUpdates.exclude`, from
/// its `Hello` (ADR-0237). Replaced at each `Hello`, so an agent that went
/// back to an older version, or now comes through an older relay, stops
/// counting as one that applies them.
pub async fn store_hello(
    db: impl PgExecutor<'_>,
    peer_id: &str,
    applies: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE servers SET applies_exclusions = $2
         WHERE peer_id = $1 AND applies_exclusions <> $2",
    )
    .bind(peer_id)
    .bind(applies)
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(list: &[(&str, &str)]) -> Vec<Rule> {
        list.iter().map(|(m, p)| Rule::new(m, p)).collect()
    }

    #[test]
    fn lists_are_checked() {
        assert_eq!(
            check(&rules(&[
                ("os", "linux-image-*"),
                ("os", "KB5034441"),
                ("snap", "core*")
            ])),
            Ok(())
        );
        assert_eq!(
            check(&rules(&[("apt", "bash")])),
            Err("unknown manager `apt`: os, winget, flatpak or snap".into())
        );
        assert!(check(&rules(&[("os", "-o")])).is_err());
        assert!(check(&rules(&[("os", "bash"), ("os", "bash")])).is_err());
    }

    #[test]
    fn os_rules_reach_their_own_platform() {
        let list = rules(&[
            ("os", "linux-image-*"),
            ("os", "KB5034441"),
            ("winget", "Mozilla.Firefox"),
            ("flatpak", "org.mozilla.firefox"),
            ("snap", "core*"),
        ]);
        assert!(excludes_package(&list, "debian", "linux-image-amd64"));
        assert!(excludes_package(&list, "rhel", "linux-image-x"));
        assert!(!excludes_package(&list, "windows", "linux-image-amd64"));
        assert!(excludes_package(&list, "windows", "kb5034441"));
        assert!(!excludes_package(&list, "debian", "KB5034441"));
        assert!(!excludes_package(&list, "linux", "linux-image-amd64"));
        assert!(excludes_app(&list, "winget", "mozilla.firefox"));
        assert!(excludes_app(
            &list,
            "flatpak",
            "app/org.mozilla.firefox/x86_64/stable"
        ));
        assert!(excludes_app(&list, "snap", "core22"));
        assert!(!excludes_app(&list, "snap", "firefox"));
        assert!(!excludes_app(&list, "flatpak", "core22"));
    }

    #[test]
    fn changes_list_what_was_added_and_removed() {
        let before = rules(&[("os", "a"), ("os", "b")]);
        let after = rules(&[("os", "b"), ("snap", "c")]);
        assert_eq!(
            change(&before, &after),
            Change {
                added: rules(&[("snap", "c")]),
                removed: rules(&[("os", "a")]),
            }
        );
        assert!(change(&before, &before).is_empty());
    }
}
