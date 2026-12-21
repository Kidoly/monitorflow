//! Exclusions in the update helper: the rules it takes, and what dnf,
//! Flatpak and snap are asked. apt's are in `apt/tests.rs`.

use tempfile::TempDir;

use super::*;
use crate::packages::exec::Tools;
use crate::packages::update::{self, SpecError, UpdateKind};

fn rule(manager: PackageManager, pattern: &str) -> PackageExclusion {
    PackageExclusion {
        manager: manager.into(),
        pattern: pattern.into(),
    }
}

fn spec(kind: UpdateKind, packages: &[&str], exclude: Vec<PackageExclusion>) -> UpdateSpec {
    UpdateSpec {
        kind,
        packages: packages.iter().map(|p| p.to_string()).collect(),
        skip_os: false,
        third_party: Vec::new(),
        approvals: false,
        exclude,
    }
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|n| n.to_string()).collect()
}

#[test]
fn rules_are_checked_against_the_host() {
    let apt = vec![rule(PackageManager::Apt, "linux-image-*")];
    assert!(check(&apt, OsFamily::Debian).is_ok());
    assert!(check(&apt, OsFamily::Rhel).is_err());
    assert!(check(&apt, OsFamily::Linux).is_err());
    let mixed = vec![
        rule(PackageManager::Apt, "a"),
        rule(PackageManager::Dnf, "b"),
    ];
    assert!(matches!(
        spec(UpdateKind::All, &[], mixed).validate(),
        Err(SpecError::Exclusion(_))
    ));
    for bad in [
        rule(PackageManager::Winget, "Mozilla.Firefox"),
        rule(PackageManager::Apt, "*"),
        rule(PackageManager::Apt, "KB5034441"),
        rule(PackageManager::Snap, "-x"),
    ] {
        let spec = spec(UpdateKind::All, &[], vec![bad.clone()]);
        assert!(
            matches!(spec.validate(), Err(SpecError::Exclusion(_))),
            "{bad:?}"
        );
    }
    assert_eq!(
        describe(&[
            rule(PackageManager::Apt, "linux-image-*"),
            rule(PackageManager::Snap, "core*")
        ]),
        "exclusions: linux-image-* (apt), core* (snap)"
    );
    // A foreign architecture's package matches by its name.
    assert!(excluded(&apt, PackageManager::Apt, "linux-image-x:i386"));
    assert!(!excluded(&apt, PackageManager::Dnf, "linux-image-x"));
}

#[test]
fn apps_left_out_by_rules() {
    let installed = names(&[
        "app/org.mozilla.firefox/x86_64/stable",
        "app/org.example.App/x86_64/stable",
        "runtime/org.example.Platform/x86_64/24.08",
    ]);
    let firefox = vec![rule(PackageManager::Flatpak, "org.mozilla.firefox")];
    assert_eq!(
        apps(PackageManager::Flatpak, &[], &installed, &firefox),
        (
            Some(names(&[
                "app/org.example.App/x86_64/stable",
                "runtime/org.example.Platform/x86_64/24.08"
            ])),
            names(&["app/org.mozilla.firefox/x86_64/stable"])
        )
    );
    // Nothing installed matches: every pending app, as without rules.
    let other = vec![rule(PackageManager::Flatpak, "org.gnome.*")];
    assert_eq!(
        apps(PackageManager::Flatpak, &[], &installed, &other),
        (None, Vec::new())
    );
    let asked = names(&["app/org.mozilla.firefox/x86_64/stable"]);
    assert_eq!(
        apps(PackageManager::Flatpak, &asked, &installed, &firefox),
        (Some(Vec::new()), asked.clone())
    );
}

#[tokio::test]
async fn dnf_excludes_and_says_what_it_skipped() {
    let exclude = vec![
        rule(PackageManager::Dnf, "kernel*"),
        rule(PackageManager::Dnf, "postgresql16*"),
    ];
    let security = spec(UpdateKind::Security, &["openssl"], exclude.clone());
    assert_eq!(
        update::dnf_upgrade(&security).join(" "),
        "-y --setopt=best=False --exclude=kernel* --exclude=postgresql16* upgrade --security openssl"
    );
    assert_eq!(
        update::dnf_upgrade(&spec(UpdateKind::All, &[], Vec::new())).join(" "),
        "-q -y upgrade"
    );
    // Every name excluded: dnf would upgrade everything with none. It is
    // absent here, so running it would fail.
    let dir = TempDir::new().unwrap();
    let tools = Tools {
        dnf: dir.path().join("dnf"),
        ..Tools::default()
    };
    let kernel = spec(UpdateKind::Named, &["kernel-core"], exclude);
    let outcome = update::run(&kernel, OsFamily::Rhel, &tools).await;
    assert!(!outcome.upgraded && outcome.error.is_none(), "{outcome:?}");
    assert!(outcome.runs.is_empty());
    assert_eq!(
        outcome.notes[1],
        (0, "not upgraded, excluded: kernel-core".to_owned())
    );
    // Rules of the other distribution are refused before anything runs.
    let wrong = spec(
        UpdateKind::All,
        &[],
        vec![rule(PackageManager::Apt, "linux-image-*")],
    );
    let outcome = update::run(&wrong, OsFamily::Rhel, &tools).await;
    assert!(outcome.error.is_some() && outcome.runs.is_empty());
}
