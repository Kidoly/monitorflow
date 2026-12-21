use monitorflow_common::proto::v1::{tool_answer, RegistryValue, ToolAnswer};
use monitorflow_common::remote_tools::code;
use monitorflow_common::remote_tools::registry::{KeyPath, MAX_ENTRIES};

use super::*;

fn code_of(answer: &ToolAnswer) -> &str {
    match &answer.body {
        Some(tool_answer::Body::Error(error)) => &error.code,
        Some(tool_answer::Body::Key(_)) => "key",
        _ => "other",
    }
}

fn value(name: &str, data: &str) -> RegistryValue {
    RegistryValue {
        name: name.into(),
        kind: "REG_SZ".into(),
        data: data.into(),
        size: (data.len() * 2 + 2) as u32,
    }
}

fn path() -> KeyPath {
    KeyPath::parse(r"HKLM\SOFTWARE\Example").unwrap()
}

#[test]
fn the_request_names_the_roots_or_a_readable_key() {
    assert_eq!(requested("").unwrap(), None);
    assert_eq!(requested("  ").unwrap(), None);
    assert_eq!(
        requested(r"hklm\Software\").unwrap(),
        Some(KeyPath::parse(r"HKLM\Software").unwrap())
    );
    let refused = |key: &str| code_of(&requested(key).unwrap_err()).to_owned();
    assert_eq!(refused(r"HKCU\Software"), code::INVALID);
    assert_eq!(refused(r"HKLM\\SOFTWARE"), code::INVALID);
    assert_eq!(refused(r"HKLM\SAM"), code::PROTECTED);
    assert_eq!(
        refused(r"HKEY_LOCAL_MACHINE\Security\Policy"),
        code::PROTECTED
    );
}

#[test]
fn a_key_lists_subkeys_then_values_by_name() {
    let key = finish(
        &path(),
        vec!["beta".into(), "Alpha".into()],
        vec![value("b", "2"), value("", "default"), value("A", "1")],
        "account".into(),
    );
    assert_eq!(key.path, r"HKLM\SOFTWARE\Example");
    assert_eq!(key.subkeys, ["Alpha", "beta"]);
    assert_eq!(
        key.values
            .iter()
            .map(|v| v.name.as_str())
            .collect::<Vec<_>>(),
        ["", "A", "b"]
    );
    assert!(!key.truncated);
    assert_eq!(key.account, "account");
}

#[test]
fn a_key_too_large_leaves_values_out_first() {
    let subkeys: Vec<String> = (0..MAX_ENTRIES - 1).map(|i| format!("k{i:05}")).collect();
    let key = finish(
        &path(),
        subkeys,
        vec![value("a", "1"), value("b", "2")],
        String::new(),
    );
    assert!(key.truncated);
    assert_eq!(key.subkeys.len(), MAX_ENTRIES - 1);
    assert_eq!(key.values.len(), 1);
    assert_eq!(key.values[0].name, "a");
    // Long data fills the answer before the count does.
    let long = "x".repeat(MAX_ANSWER_BYTES / 4);
    let values = (0..8).map(|i| value(&format!("v{i}"), &long)).collect();
    let key = finish(&path(), Vec::new(), values, String::new());
    assert!(key.truncated);
    assert_eq!(key.values.len(), 3);
}

#[test]
fn read_errors_become_the_tabs_codes() {
    assert_eq!(
        code_of(&answer(Err(ReadError::NotFound("k".into())))),
        code::NOT_FOUND
    );
    assert_eq!(
        code_of(&answer(Err(ReadError::Denied("k".into())))),
        code::PERMISSION_DENIED
    );
    let io = ReadError::Io("k".into(), std::io::Error::other("broken"));
    assert_eq!(code_of(&answer(Err(io))), code::FAILED);
    let key = finish(&path(), Vec::new(), Vec::new(), String::new());
    assert_eq!(code_of(&answer(Ok(key))), "key");
}

#[cfg(not(windows))]
#[test]
fn other_systems_have_no_registry() {
    use monitorflow_common::proto::v1::ListKey;
    let ask = |key: &str| list(&ListKey { key: key.into() });
    assert_eq!(code_of(&ask(r"HKLM\SOFTWARE")), code::UNSUPPORTED);
    assert_eq!(code_of(&ask("")), code::UNSUPPORTED);
    // A path refused is refused first, on every system.
    assert_eq!(code_of(&ask(r"HKLM\SAM")), code::PROTECTED);
}

#[cfg(windows)]
mod windows {
    use monitorflow_common::proto::v1::ListKey;

    use super::*;

    fn read(key: &str) -> ToolAnswer {
        list(&ListKey { key: key.into() })
    }

    fn key(key: &str) -> monitorflow_common::proto::v1::RegistryKey {
        match read(key).body {
            Some(tool_answer::Body::Key(key)) => key,
            other => panic!("{key}: {other:?}"),
        }
    }

    #[test]
    fn the_roots_and_their_first_keys_are_listed() {
        let roots = key("");
        assert_eq!(roots.subkeys, ["HKLM", "HKU"]);
        assert_eq!(roots.account, r"NT SERVICE\MonitorFlowAgent");
        let machine = key("HKLM");
        for name in ["SOFTWARE", "SYSTEM"] {
            assert!(
                machine.subkeys.iter().any(|k| k.eq_ignore_ascii_case(name)),
                "{machine:?}"
            );
        }
        assert!(key("HKU").subkeys.iter().any(|k| k == "S-1-5-18"));
    }

    #[test]
    fn values_show_their_type_and_data() {
        let version = key(r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion");
        let named = |name: &str| version.values.iter().find(|v| v.name == name).unwrap();
        let product = named("ProductName");
        assert_eq!(product.kind, "REG_SZ");
        assert!(product.data.starts_with("Windows"), "{product:?}");
        let major = named("CurrentMajorVersionNumber");
        assert_eq!(major.kind, "REG_DWORD");
        assert!(major.data.parse::<u32>().unwrap() >= 10);
        assert_eq!(major.size, 4);
    }

    #[test]
    fn a_missing_key_is_not_found() {
        assert_eq!(
            code_of(&read(r"HKLM\SOFTWARE\MonitorFlow Test\Missing 7f3e")),
            code::NOT_FOUND
        );
    }
}
