use super::*;
use crate::proto::v1::RegistryChange;

fn key(text: &str) -> KeyPath {
    KeyPath::parse(text).unwrap()
}

#[test]
fn paths_are_read_in_every_spelling() {
    let k = key("HKEY_LOCAL_MACHINE\\SOFTWARE\\Example\\");
    assert_eq!(k.root, Root::LocalMachine);
    assert_eq!(k.to_string(), "HKLM\\SOFTWARE\\Example");
    assert_eq!(k.under_root(), "SOFTWARE\\Example");
    assert_eq!(k.name(), "Example");
    assert_eq!(k.parent().unwrap().to_string(), "HKLM\\SOFTWARE");
    assert_eq!(key("hku").to_string(), "HKU");
    assert_eq!(key("hku").name(), "HKU");
    assert!(key("HKU").parent().is_none());
    // What regedit's address bar copies.
    assert_eq!(
        key("Computer\\HKEY_USERS\\S-1-5-18").to_string(),
        "HKU\\S-1-5-18"
    );
    // A key's name may hold a slash.
    assert_eq!(key("HKLM\\SOFTWARE\\a/b").names, ["SOFTWARE", "a/b"]);
}

#[test]
fn paths_outside_the_two_roots_or_malformed_are_refused() {
    for (text, why) in [
        ("", Invalid::Root),
        ("HKCU\\Software", Invalid::Root),
        ("HKEY_CLASSES_ROOT", Invalid::Root),
        ("SOFTWARE\\Example", Invalid::Root),
        ("HKLM\\\\SOFTWARE", Invalid::EmptyPart),
        ("HKLM\\SOFTWARE\0", Invalid::Nul),
    ] {
        assert_eq!(KeyPath::parse(text), Err(why), "{text:?}");
    }
    let long = format!("HKLM\\{}", "a".repeat(256));
    assert_eq!(KeyPath::parse(&long), Err(Invalid::LongName));
    let deep = format!("HKLM{}", "\\abc".repeat(600));
    assert_eq!(KeyPath::parse(&deep), Err(Invalid::LongPath));
    assert!(value_name("").is_ok());
    assert_eq!(value_name("a\0b"), Err(Invalid::Nul));
    assert_eq!(value_name(&"v".repeat(16_384)), Err(Invalid::LongValueName));
}

#[test]
fn sam_and_security_are_never_read() {
    assert!(unreadable(&key("HKLM\\SAM")));
    assert!(unreadable(&key("hklm\\security\\Policy")));
    assert!(!unreadable(&key("HKLM\\SOFTWARE")));
    assert!(!unreadable(&key("HKLM")));
    // Only the machine's own.
    assert!(!unreadable(&key("HKU\\SAM")));
}

#[test]
fn defender_the_firewall_and_protected_services_are_never_changed() {
    for text in [
        "HKLM\\SAM\\Domains",
        "HKLM\\SOFTWARE\\Microsoft\\Windows Defender",
        "HKLM\\SOFTWARE\\Microsoft\\Windows Defender\\Exclusions\\Paths",
        "hklm\\software\\policies\\microsoft\\windows defender",
        "HKLM\\SOFTWARE\\Wow6432Node\\Microsoft\\Windows Defender",
        "HKLM\\SOFTWARE\\Policies\\Microsoft\\WindowsFirewall\\DomainProfile",
        "HKLM\\SYSTEM\\ControlSet001\\Services\\SharedAccess\\Parameters\\FirewallPolicy\\StandardProfile",
        "HKLM\\SYSTEM\\CurrentControlSet\\Services\\MonitorFlowAgent",
        "HKLM\\SYSTEM\\ControlSet002\\Services\\windefend\\Parameters",
        "HKLM\\SYSTEM\\CurrentControlSet\\Services\\MpsSvc",
    ] {
        assert!(protected_change(&key(text), false), "{text}");
        assert!(protected_change(&key(text), true), "{text}");
    }
    for text in [
        "HKLM\\SOFTWARE\\Example",
        "HKLM\\SYSTEM\\CurrentControlSet\\Services\\Spooler",
        "HKLM\\SYSTEM\\CurrentControlSet\\Services\\SharedAccess\\Parameters",
        "HKLM\\SYSTEM\\ControlSet1\\Services\\WinDefend",
        "HKU\\S-1-5-18\\Software\\Microsoft\\Windows Defender",
    ] {
        assert!(!protected_change(&key(text), false), "{text}");
    }
}

#[test]
fn a_key_holding_a_protected_one_or_a_first_level_key_is_never_deleted() {
    for text in [
        "HKLM",
        "HKLM\\SOFTWARE",
        "HKLM\\SOFTWARE\\Wow6432Node",
        "HKU\\S-1-5-18",
        "HKLM\\SOFTWARE\\Microsoft",
        "HKLM\\SYSTEM\\CurrentControlSet\\Services",
        "HKLM\\SOFTWARE\\Policies\\Microsoft",
    ] {
        assert!(protected_change(&key(text), true), "{text}");
    }
    // Writing a value there stays possible.
    assert!(!protected_change(&key("HKLM\\SOFTWARE\\Microsoft"), false));
    assert!(!protected_change(&key("HKLM\\SOFTWARE"), false));
    assert!(!protected_change(
        &key("HKU\\S-1-5-18\\Software\\Example"),
        true
    ));
    assert!(!protected_change(&key("HKLM\\SOFTWARE\\Example"), true));
}

#[test]
fn types_have_windows_names_and_numbers() {
    assert_eq!(kind::name(1), "REG_SZ");
    assert_eq!(kind::name(11), "REG_QWORD");
    assert_eq!(kind::name(42), "REG_42");
    assert_eq!(kind::number("REG_DWORD"), Some(4));
    assert_eq!(kind::number("REG_BINARY"), Some(3));
    // Read, never written.
    assert_eq!(kind::number("REG_LINK"), None);
    assert_eq!(kind::number("REG_NONE"), None);
}

#[test]
fn other_types_and_odd_sizes_show_as_bytes() {
    assert_eq!(data_text(4, &[1, 2]), "01 02");
    assert_eq!(data_text(5, &[0, 0, 1, 0]), "256");
    assert_eq!(data_text(8, &[0xde, 0xad]), "de ad");
    assert_eq!(data_text(42, &[7]), "07");
    // A string without its ending NUL, or with garbage after it.
    assert_eq!(data_text(1, &[0x41, 0, 0x42, 0]), "AB");
    assert_eq!(data_text(1, &[0x41, 0, 0, 0, 0x42, 0]), "A");
}

#[test]
fn data_shows_as_regedit_does() {
    let wide = |s: &str| {
        let mut out: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
        out.extend([0, 0]);
        out
    };
    assert_eq!(
        data_text(1, &wide("C:\\Program Files")),
        "C:\\Program Files"
    );
    assert_eq!(data_text(2, &wide("%SystemRoot%")), "%SystemRoot%");
    let mut multi = wide("first");
    multi.extend(wide("second é"));
    multi.extend([0, 0]);
    assert_eq!(data_text(7, &multi), "first\nsecond é");
    assert_eq!(data_text(7, &[0, 0]), "");
    assert_eq!(data_text(4, &u32::MAX.to_le_bytes()), "4294967295");
    assert_eq!(
        data_text(11, &u64::MAX.to_le_bytes()),
        "18446744073709551615"
    );
    assert_eq!(data_text(3, &[1, 10, 255]), "01 0a ff");
    assert_eq!(data_text(3, &[]), "");
}

#[test]
fn data_reads_back_as_written() {
    for (name, text) in [
        (kind::SZ, "C:\\Program Files\\Example"),
        (kind::SZ, ""),
        (kind::EXPAND_SZ, "%SystemRoot%\\system32"),
        (kind::MULTI_SZ, "first\nsecond, with a comma\nthird é"),
        (kind::MULTI_SZ, ""),
        (kind::DWORD, "4294967295"),
        (kind::DWORD, "0"),
        (kind::QWORD, "18446744073709551615"),
        (kind::BINARY, "01 0a ff"),
        (kind::BINARY, ""),
    ] {
        let (number, bytes) = data_bytes(name, text).unwrap();
        assert_eq!(kind::name(number), name);
        assert_eq!(data_text(number, &bytes), text, "{name} {text:?}");
    }
}

#[test]
fn data_is_stored_as_windows_does() {
    assert_eq!(data_bytes(kind::SZ, "A").unwrap().1, [0x41, 0, 0, 0]);
    assert_eq!(
        data_bytes(kind::MULTI_SZ, "A\r\nB\n").unwrap().1,
        [0x41, 0, 0, 0, 0x42, 0, 0, 0, 0, 0]
    );
    assert_eq!(data_bytes(kind::MULTI_SZ, "").unwrap().1, [0, 0]);
    assert_eq!(data_bytes(kind::DWORD, "0x10").unwrap().1, [16, 0, 0, 0]);
    assert_eq!(
        data_bytes(kind::QWORD, " 1 ").unwrap().1,
        [1, 0, 0, 0, 0, 0, 0, 0]
    );
    assert_eq!(
        data_bytes(kind::BINARY, "01,0A,ff").unwrap().1,
        [1, 10, 255]
    );
    assert_eq!(data_bytes(kind::BINARY, "010aff").unwrap().1, [1, 10, 255]);
}

#[test]
fn data_that_does_not_fit_its_type_is_refused() {
    assert_eq!(data_bytes("REG_LINK", "x"), Err(Invalid::Type));
    assert_eq!(data_bytes(kind::SZ, "a\0b"), Err(Invalid::Nul));
    assert!(matches!(
        data_bytes(kind::MULTI_SZ, "a\n\nb"),
        Err(Invalid::Data(_))
    ));
    assert!(matches!(
        data_bytes(kind::DWORD, "4294967296"),
        Err(Invalid::Data(_))
    ));
    assert!(matches!(
        data_bytes(kind::DWORD, "-1"),
        Err(Invalid::Data(_))
    ));
    assert!(matches!(
        data_bytes(kind::QWORD, "many"),
        Err(Invalid::Data(_))
    ));
    assert!(matches!(
        data_bytes(kind::BINARY, "0a f"),
        Err(Invalid::Data(_))
    ));
    assert!(matches!(
        data_bytes(kind::BINARY, "zz"),
        Err(Invalid::Data(_))
    ));
    assert_eq!(
        data_bytes(kind::BINARY, &"00".repeat(MAX_DATA + 1)),
        Err(Invalid::LongData)
    );
    assert!(data_bytes(kind::BINARY, &"00".repeat(MAX_DATA)).is_ok());
}

fn change(op: &str, key: &str) -> RegistryChange {
    RegistryChange {
        op: op.into(),
        key: key.into(),
        ..RegistryChange::default()
    }
}

#[test]
fn a_change_is_checked_before_it_runs() {
    let set = RegistryChange {
        name: "Level".into(),
        kind: kind::DWORD.into(),
        data: "3".into(),
        ..change(op::SET_VALUE, "HKLM\\SOFTWARE\\Example")
    };
    let checked = checked(&set).unwrap();
    assert_eq!(checked.op, op::SET_VALUE);
    assert_eq!(checked.key.to_string(), "HKLM\\SOFTWARE\\Example");
    assert_eq!(checked.name, "Level");
    assert_eq!(checked.data, Some((4, vec![3, 0, 0, 0])));
    assert!(!checked.recursive);
    // A key's change names no value; recursive is for deleting a key.
    let create = RegistryChange {
        name: "ignored".into(),
        recursive: true,
        ..change(op::CREATE_KEY, "HKLM\\SOFTWARE\\Example\\New")
    };
    let created = super::checked(&create).unwrap();
    assert_eq!(
        (created.name.as_str(), created.data, created.recursive),
        ("", None, false)
    );
    let delete = RegistryChange {
        recursive: true,
        ..change(op::DELETE_KEY, "HKLM\\SOFTWARE\\Example")
    };
    assert!(super::checked(&delete).unwrap().recursive);
    // The default value is named by the empty name.
    assert!(super::checked(&change(
        op::DELETE_VALUE,
        "HKU\\S-1-5-18\\Software\\Example"
    ))
    .is_ok());
}

#[test]
fn a_change_refused_says_why_with_the_tabs_code() {
    let refused = |request: RegistryChange| super::checked(&request).unwrap_err();
    let unknown = refused(change("rename_key", "HKLM\\SOFTWARE\\Example"));
    assert_eq!(
        (unknown.code(), unknown.to_string().as_str()),
        (
            "invalid",
            "`rename_key` is not a change of the Registry tab"
        )
    );
    assert_eq!(
        refused(change(op::CREATE_KEY, "HKCU\\Software")).code(),
        "invalid"
    );
    assert_eq!(
        refused(change(op::CREATE_KEY, "HKLM")),
        Refused::Invalid(Invalid::RootKey)
    );
    let wrong_type = RegistryChange {
        kind: "REG_LINK".into(),
        ..change(op::SET_VALUE, "HKLM\\SOFTWARE\\Example")
    };
    assert_eq!(refused(wrong_type), Refused::Invalid(Invalid::Type));
    let nul_name = RegistryChange {
        name: "a\0b".into(),
        ..change(op::DELETE_VALUE, "HKLM\\SOFTWARE\\Example")
    };
    assert_eq!(refused(nul_name), Refused::Invalid(Invalid::Nul));
    let defender = refused(change(
        op::DELETE_VALUE,
        "HKLM\\SOFTWARE\\Microsoft\\Windows Defender\\Exclusions\\Paths",
    ));
    assert_eq!(defender.code(), "protected");
    assert!(defender.to_string().starts_with(
        "HKLM\\SOFTWARE\\Microsoft\\Windows Defender\\Exclusions\\Paths cannot be changed"
    ));
    assert_eq!(
        refused(change(op::DELETE_KEY, "HKLM\\SOFTWARE")).code(),
        "protected"
    );
}
