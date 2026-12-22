//! Package exclusions (ADR-0237): the rules of sites and servers, kept in
//! `package_exclusions`, and which of them apply to a server's packages. A
//! campaign keeps its own in `campaigns.exclude`. The grammar and the
//! matching are `monitorflow_common::exclusion`'s.

use monitorflow_common::exclusion::{self, Kind, Platform};
use monitorflow_common::proto::v1::{ApplyUpdates, PackageExclusion, PackageManager};
use monitorflow_common::{software, third_party};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use crate::campaign::{UpdateSpec, NO_APPROVALS};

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

/// Why a Linux server whose agent predates ADR-0237 gets no update that
/// one of its exclusions concerns: it would install what is excluded.
pub const TOO_OLD: &str = "agent does not know package exclusions yet; update the agent first";

/// Why a server gets no update when the rules leave out all it names.
pub const ALL_EXCLUDED: &str = "every package named is excluded on this server";

/// What the agent of a server applies, from its `Hello`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Agent {
    /// Held updates and apps (ADR-0188): `command_kinds` has `software`.
    pub holds: bool,
    /// `ApplyUpdates.exclude` (ADR-0237).
    pub excludes: bool,
}

/// The kind of rules for the third-party manager `manager`.
fn kind_of(manager: PackageManager) -> Option<Kind> {
    match manager {
        PackageManager::Winget => Some(Kind::Winget),
        PackageManager::Flatpak => Some(Kind::Flatpak),
        PackageManager::Snap => Some(Kind::Snap),
        PackageManager::Apt | PackageManager::Dnf | PackageManager::Unspecified => None,
    }
}

/// `apply`, the update of a server of `os_family` as
/// `UpdateSpec::for_server` made it, with `rules` applied (ADR-0237): what
/// it names that a rule matches is left out; on Windows the rules join the
/// held updates and apps, on Linux they go in `exclude`, only for the parts
/// the update includes. Refused when nothing it names is left, or when
/// the agent would not apply the rules.
pub fn apply(
    mut apply: ApplyUpdates,
    os_family: &str,
    rules: &[Rule],
    agent: Agent,
) -> Result<ApplyUpdates, String> {
    let Some(platform) = platform_of(os_family) else {
        return Ok(apply);
    };
    let rules: Vec<(Kind, &Rule)> = rules
        .iter()
        .filter_map(|rule| Some((rule.kind()?, rule)))
        .filter(|(_, rule)| rule.platform() == Some(platform))
        .collect();
    if rules.is_empty() {
        return Ok(apply);
    }
    let excluded =
        |kind: Kind, name: &str| rules.iter().any(|(k, r)| *k == kind && r.matches(name));
    leave_out_named(&mut apply, excluded)?;
    match platform {
        Platform::Windows => {
            if !apply.skip_os {
                for (_, rule) in rules.iter().filter(|(k, _)| *k == Kind::Os) {
                    add_hold(&mut apply.hold, &rule.pattern);
                }
            }
            let winget = apply
                .third_party
                .iter_mut()
                .filter(|s| s.manager() == PackageManager::Winget);
            for selection in winget {
                for (_, rule) in rules.iter().filter(|(k, _)| *k == Kind::Winget) {
                    add_hold(&mut selection.hold, &rule.pattern);
                }
            }
            if software::has_approvals(&apply) && !agent.holds {
                return Err(NO_APPROVALS.into());
            }
            software::check_approvals(&apply).map_err(|e| e.to_string())?;
            third_party::check(&apply, Some(os_family)).map_err(|e| e.to_string())?;
        }
        Platform::Linux => {
            let os = if os_family == "rhel" {
                PackageManager::Dnf
            } else {
                PackageManager::Apt
            };
            for (kind, rule) in &rules {
                let manager = match kind {
                    Kind::Os if !apply.skip_os => os,
                    Kind::Flatpak => PackageManager::Flatpak,
                    Kind::Snap => PackageManager::Snap,
                    _ => continue,
                };
                if manager != os && !apply.third_party.iter().any(|s| s.manager() == manager) {
                    continue;
                }
                let entry = PackageExclusion {
                    manager: manager.into(),
                    pattern: rule.pattern.clone(),
                };
                if !apply.exclude.contains(&entry) {
                    apply.exclude.push(entry);
                }
            }
            if !apply.exclude.is_empty() && !agent.excludes {
                return Err(TOO_OLD.into());
            }
            exclusion::check_exclude(&apply.exclude, os).map_err(|e| e.to_string())?;
        }
    }
    Ok(apply)
}

/// Leaves out of `apply` the OS packages and apps it names that
/// `excluded` matches: a part whose names all go is dropped, as naming none
/// would update it all.
fn leave_out_named(
    apply: &mut ApplyUpdates,
    excluded: impl Fn(Kind, &str) -> bool,
) -> Result<(), String> {
    if !apply.skip_os && !apply.packages.is_empty() {
        apply.packages.retain(|name| !excluded(Kind::Os, name));
        if apply.packages.is_empty() {
            apply.skip_os = true;
            apply.classifications.clear();
            apply.hold.clear();
        }
    }
    apply.third_party.retain_mut(|selection| {
        let Some(kind) = kind_of(selection.manager()) else {
            return true;
        };
        if selection.packages.is_empty() {
            return true;
        }
        selection.packages.retain(|id| !excluded(kind, id));
        !selection.packages.is_empty()
    });
    if apply.skip_os && apply.third_party.is_empty() {
        return Err(ALL_EXCLUDED.into());
    }
    Ok(())
}

/// Adds `name` to the Windows `hold` list unless there, without case.
fn add_hold(hold: &mut Vec<String>, name: &str) {
    if !hold.iter().any(|h| h.eq_ignore_ascii_case(name)) {
        hold.push(name.to_owned());
    }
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

/// The update `spec` asks of the server `server`, of `os_family`, with
/// the rules of the server, its site and `spec` applied; `reports` and
/// `holds` as `UpdateSpec::for_server` takes them. The inner error says
/// why the server gets no update.
pub async fn command_for(
    conn: &mut PgConnection,
    server: Uuid,
    os_family: &str,
    spec: &UpdateSpec,
    reports: bool,
    holds: bool,
) -> Result<Result<ApplyUpdates, String>, sqlx::Error> {
    let excludes = sqlx::query_scalar("SELECT applies_exclusions FROM servers WHERE id = $1")
        .bind(server)
        .fetch_one(&mut *conn)
        .await?;
    let mut rules = for_server(&mut *conn, server).await?;
    rules.extend(spec.exclude.iter().cloned());
    let agent = Agent { holds, excludes };
    Ok(spec
        .for_server(os_family, reports, holds)
        .and_then(|update| apply(update, os_family, &rules, agent)))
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
    use serde_json::json;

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

    fn update(spec: serde_json::Value, os_family: &str) -> ApplyUpdates {
        let spec: UpdateSpec = serde_json::from_value(spec).unwrap();
        spec.validate().unwrap();
        spec.for_server(os_family, true, true).unwrap()
    }

    const NEW: Agent = Agent {
        holds: true,
        excludes: true,
    };

    fn sent(apply: &ApplyUpdates) -> Vec<(PackageManager, &str)> {
        apply
            .exclude
            .iter()
            .map(|e| (e.manager(), e.pattern.as_str()))
            .collect()
    }

    fn all_kinds() -> Vec<Rule> {
        rules(&[
            ("flatpak", "org.mozilla.firefox"),
            ("os", "KB5034441"),
            ("os", "linux-image-*"),
            ("snap", "core*"),
            ("winget", "Mozilla.Firefox"),
        ])
    }

    #[test]
    fn linux_servers_get_the_rules_of_what_they_update() {
        let os_and_flatpak = json!({"third_party": [{"manager": "flatpak"}]});
        let debian = apply(
            update(os_and_flatpak.clone(), "debian"),
            "debian",
            &all_kinds(),
            NEW,
        );
        assert_eq!(
            sent(&debian.unwrap()),
            [
                (PackageManager::Flatpak, "org.mozilla.firefox"),
                (PackageManager::Apt, "linux-image-*"),
            ]
        );
        let rhel = apply(update(os_and_flatpak, "rhel"), "rhel", &all_kinds(), NEW).unwrap();
        assert!(sent(&rhel).contains(&(PackageManager::Dnf, "linux-image-*")));
        // Without the OS, its rules are not sent; the same rule twice is
        // sent once.
        let snap_only = update(
            json!({"include_os": false, "third_party": [{"manager": "snap"}]}),
            "debian",
        );
        let mut twice = all_kinds();
        twice.push(Rule::new("snap", "core*"));
        let snap = apply(snap_only, "debian", &twice, NEW).unwrap();
        assert_eq!(sent(&snap), [(PackageManager::Snap, "core*")]);
        // Other families take no update rules.
        let other = update(json!({}), "debian");
        assert_eq!(apply(other.clone(), "linux", &all_kinds(), NEW), Ok(other));
    }

    #[test]
    fn older_linux_agents_get_no_update_a_rule_concerns() {
        let old = Agent {
            holds: true,
            excludes: false,
        };
        let os_only = update(json!({}), "debian");
        assert_eq!(
            apply(os_only.clone(), "debian", &all_kinds(), old),
            Err(TOO_OLD.into())
        );
        // A rule for what the update leaves out does not concern it.
        let snap_rule = rules(&[("snap", "core*"), ("winget", "Mozilla.Firefox")]);
        assert_eq!(
            apply(os_only.clone(), "debian", &snap_rule, old),
            Ok(os_only)
        );
    }

    #[test]
    fn named_packages_a_rule_matches_are_left_out() {
        let list = all_kinds();
        let two = update(
            json!({"packages": ["nginx", "linux-image-amd64"]}),
            "debian",
        );
        let left = apply(two, "debian", &list, NEW).unwrap();
        assert_eq!(left.packages, ["nginx"]);
        let kernel = update(json!({"packages": ["linux-image-amd64"]}), "debian");
        assert_eq!(
            apply(kernel, "debian", &list, NEW),
            Err(ALL_EXCLUDED.into())
        );
        // The apps it selects are still updated.
        let with_snap = update(
            json!({"packages": ["linux-image-amd64"], "third_party": [{"manager": "snap"}]}),
            "debian",
        );
        let snap = apply(with_snap, "debian", &list, NEW).unwrap();
        assert!(snap.skip_os && snap.packages.is_empty());
        assert_eq!(sent(&snap), [(PackageManager::Snap, "core*")]);
        let firefox = update(
            json!({"include_os": false,
                   "third_party": [{"manager": "winget", "packages": ["mozilla.firefox"]}]}),
            "windows",
        );
        assert_eq!(
            apply(firefox, "windows", &list, NEW),
            Err(ALL_EXCLUDED.into())
        );
    }

    #[test]
    fn windows_servers_hold_what_rules_exclude() {
        let spec = json!({"hold": ["kb5034441"],
                          "third_party": [{"manager": "winget", "packages": ["7zip.7zip"]}]});
        let mut list = all_kinds();
        list.push(Rule::new("os", "KB5000001"));
        let windows = apply(update(spec.clone(), "windows"), "windows", &list, NEW).unwrap();
        assert_eq!(windows.hold, ["kb5034441", "KB5000001"]);
        assert_eq!(windows.third_party[0].hold, ["Mozilla.Firefox"]);
        assert_eq!(windows.third_party[0].packages, ["7zip.7zip"]);
        assert!(windows.exclude.is_empty());
        // An agent that predates holds would install them.
        let old = Agent {
            holds: false,
            excludes: false,
        };
        let plain = update(json!({}), "windows");
        assert_eq!(
            apply(plain.clone(), "windows", &list, old),
            Err(NO_APPROVALS.into())
        );
        let linux_only = rules(&[("os", "linux-image-*"), ("snap", "core*")]);
        assert_eq!(apply(plain.clone(), "windows", &linux_only, old), Ok(plain));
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
