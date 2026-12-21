use super::*;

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
