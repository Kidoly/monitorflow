use super::*;

#[test]
fn kinds_round_trip() {
    for kind in Kind::ALL {
        assert_eq!(Kind::parse(kind.as_str()), Some(kind));
    }
    assert_eq!(Kind::parse("apt"), None);
    assert_eq!(Kind::parse("OS"), None);
}

#[test]
fn os_rules_reach_the_platform_their_pattern_names() {
    for pattern in [
        "postgresql-16",
        "linux-image-*",
        "kernel*",
        "*-dev",
        "libstdc++6",
        "g++",
    ] {
        assert_eq!(
            check_rule(Kind::Os, pattern),
            Ok(Platform::Linux),
            "{pattern}"
        );
    }
    for pattern in [
        "KB5034441",
        "kb5034441",
        "3f2504e0-4f89-41d3-9a0c-0305e82c3301",
    ] {
        assert_eq!(
            check_rule(Kind::Os, pattern),
            Ok(Platform::Windows),
            "{pattern}"
        );
    }
    assert_eq!(
        check_rule(Kind::Winget, "Mozilla.Firefox"),
        Ok(Platform::Windows)
    );
    for pattern in [
        "org.mozilla.firefox",
        "app/org.mozilla.firefox/x86_64/stable",
        "app/org.example.*",
        "org.gnome.*",
    ] {
        assert_eq!(
            check_rule(Kind::Flatpak, pattern),
            Ok(Platform::Linux),
            "{pattern}"
        );
    }
    for pattern in ["firefox", "core*", "lxd_dev"] {
        assert_eq!(
            check_rule(Kind::Snap, pattern),
            Ok(Platform::Linux),
            "{pattern}"
        );
    }
}

#[test]
fn bad_rules_are_refused() {
    for pattern in [
        "",
        "-o",
        "--exclude",
        "a b",
        "x;reboot",
        "$(id)",
        "/etc/passwd",
        "a=1",
        "a\n",
    ] {
        assert!(check_rule(Kind::Os, pattern).is_err(), "{pattern:?}");
    }
    assert_eq!(
        check_rule(Kind::Os, &"a".repeat(129)),
        Err(RuleError::InvalidOs("a".repeat(129)))
    );
    assert_eq!(
        check_rule(Kind::Os, "*"),
        Err(RuleError::Everything("*".into()))
    );
    assert_eq!(
        check_rule(Kind::Snap, "**"),
        Err(RuleError::Everything("**".into()))
    );
    assert_eq!(
        check_rule(Kind::Os, "KB50*"),
        Err(RuleError::WindowsPattern("KB50*".into()))
    );
    for pattern in ["Mozilla.*", "firefox", "-x.y"] {
        assert!(
            matches!(
                check_rule(Kind::Winget, pattern),
                Err(RuleError::InvalidWinget(_))
            ),
            "{pattern}"
        );
    }
    for pattern in ["--user", "org/../x", "x y", "firefox"] {
        assert!(
            matches!(
                check_rule(Kind::Flatpak, pattern),
                Err(RuleError::InvalidFlatpak(_))
            ),
            "{pattern}"
        );
    }
    for pattern in ["--devmode", "Firefox", "/tmp/x.snap", "-*"] {
        assert!(
            matches!(
                check_rule(Kind::Snap, pattern),
                Err(RuleError::InvalidSnap(_))
            ),
            "{pattern}"
        );
    }
}

#[test]
fn lists_are_bounded_and_without_twins() {
    let many: Vec<String> = (0..=MAX_RULES).map(|i| format!("p{i}")).collect();
    assert_eq!(
        check_rules(many.iter().map(|p| (Kind::Os, p.as_str()))),
        Err(RuleError::TooMany(MAX_RULES))
    );
    assert_eq!(
        check_rules(many[..MAX_RULES].iter().map(|p| (Kind::Os, p.as_str()))),
        Ok(())
    );
    assert_eq!(
        check_rules([(Kind::Os, "KB1"), (Kind::Os, "kb1")]),
        Err(RuleError::Duplicate("os", "kb1".into()))
    );
    assert_eq!(
        check_rules([
            (Kind::Winget, "Mozilla.Firefox"),
            (Kind::Winget, "mozilla.firefox")
        ]),
        Err(RuleError::Duplicate("winget", "mozilla.firefox".into()))
    );
    // Linux names are case-sensitive, and the same pattern may be for two
    // managers.
    assert_eq!(
        check_rules([(Kind::Os, "Foo"), (Kind::Os, "foo"), (Kind::Snap, "foo")]),
        Ok(())
    );
}

#[test]
fn globs() {
    assert!(glob("linux-image-*", "linux-image-amd64"));
    assert!(glob("linux-image-*", "linux-image-"));
    assert!(!glob("linux-image-*", "linux-headers-amd64"));
    assert!(glob("kernel*", "kernel"));
    assert!(glob("kernel*", "kernel-core"));
    assert!(glob("*-dev", "libssl-dev"));
    assert!(!glob("*-dev", "libssl-dev1"));
    assert!(glob("lib*ssl*", "libssl3"));
    assert!(glob("a*b*c", "aXbYbZc"));
    assert!(!glob("a*b*c", "aXbYbZ"));
    assert!(glob("postgresql-16", "postgresql-16"));
    assert!(!glob("postgresql-16", "postgresql-16-postgis"));
    assert!(!glob("postgresql-16", "postgresql-1"));
    assert!(glob("**x", "x"));
}

#[test]
fn rules_match_by_kind() {
    assert!(matches(Kind::Os, "KB5034441", "kb5034441"));
    assert!(!matches(Kind::Os, "KB5034441", "KB50344410"));
    assert!(matches(Kind::Winget, "mozilla.firefox", "Mozilla.Firefox"));
    assert!(matches(Kind::Os, "kernel*", "kernel-core"));
    assert!(!matches(Kind::Os, "Kernel*", "kernel-core"));
    assert!(matches(
        Kind::Flatpak,
        "org.mozilla.firefox",
        "app/org.mozilla.firefox/x86_64/stable"
    ));
    assert!(matches(
        Kind::Flatpak,
        "app/org.mozilla.*",
        "app/org.mozilla.firefox/x86_64/stable"
    ));
    assert!(matches(
        Kind::Flatpak,
        "org.gnome.*",
        "runtime/org.gnome.Platform/x86_64/46"
    ));
    assert!(!matches(
        Kind::Flatpak,
        "org.mozilla.firefox",
        "app/org.mozilla.thunderbird/x86_64/stable"
    ));
    assert!(matches(Kind::Snap, "core*", "core22"));
    assert!(!matches(Kind::Snap, "core*", "lxd"));
}

fn exclusion(manager: PackageManager, pattern: &str) -> PackageExclusion {
    PackageExclusion {
        manager: manager.into(),
        pattern: pattern.into(),
    }
}

#[test]
fn command_exclusions_fit_the_host() {
    let apt = [
        exclusion(PackageManager::Apt, "linux-image-*"),
        exclusion(PackageManager::Flatpak, "org.mozilla.firefox"),
        exclusion(PackageManager::Snap, "core*"),
    ];
    assert_eq!(check_exclude(&apt, PackageManager::Apt), Ok(()));
    assert_eq!(
        check_exclude(&apt, PackageManager::Dnf),
        Err(RuleError::WrongManager)
    );
    for bad in [
        exclusion(PackageManager::Winget, "Mozilla.Firefox"),
        exclusion(PackageManager::Unspecified, "x"),
        PackageExclusion {
            manager: 99,
            pattern: "x".into(),
        },
    ] {
        assert_eq!(
            check_exclude(&[bad], PackageManager::Apt),
            Err(RuleError::WrongManager)
        );
    }
    assert!(check_exclude(&[exclusion(PackageManager::Apt, "-o")], PackageManager::Apt).is_err());
    assert_eq!(
        check_exclude(
            &[exclusion(PackageManager::Apt, "KB1")],
            PackageManager::Apt
        ),
        Err(RuleError::InvalidOs("KB1".into()))
    );
    let many = vec![exclusion(PackageManager::Apt, "a"); MAX_EXCLUDE + 1];
    assert_eq!(
        check_exclude(&many, PackageManager::Apt),
        Err(RuleError::TooMany(MAX_EXCLUDE))
    );
}

#[test]
fn the_first_matching_exclusion_of_the_manager_is_named() {
    let exclude = [
        exclusion(PackageManager::Apt, "linux-image-*"),
        exclusion(PackageManager::Apt, "linux-*"),
        exclusion(PackageManager::Snap, "firefox"),
    ];
    assert_eq!(
        excluded_by(&exclude, PackageManager::Apt, "linux-image-amd64"),
        Some("linux-image-*")
    );
    assert_eq!(
        excluded_by(&exclude, PackageManager::Apt, "linux-base"),
        Some("linux-*")
    );
    assert_eq!(excluded_by(&exclude, PackageManager::Apt, "firefox"), None);
    assert_eq!(
        excluded_by(&exclude, PackageManager::Snap, "firefox"),
        Some("firefox")
    );
    assert_eq!(
        excluded_by(&exclude, PackageManager::Dnf, "linux-base"),
        None
    );
}
