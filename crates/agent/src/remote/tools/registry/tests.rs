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

#[cfg(windows)]
mod change_windows {
    use monitorflow_common::proto::v1::{ListKey, RegistryChange, RegistryKey, ToolChanged};
    use monitorflow_common::remote_tools::registry::{kind, op};

    use super::super::change_windows::change;
    use super::*;

    /// A key of its own under `HKLM\SOFTWARE`, deleted at the end.
    struct Scratch(String);

    impl Scratch {
        fn new(test: &str) -> Self {
            let key = format!(
                r"HKLM\SOFTWARE\MonitorFlow Test {test} {}",
                std::process::id()
            );
            let made = change(&ask(op::CREATE_KEY, &key));
            assert!(changed(made).message.starts_with("Created"));
            Self(key)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = change(&RegistryChange {
                recursive: true,
                ..ask(op::DELETE_KEY, &self.0)
            });
        }
    }

    fn ask(op: &str, key: &str) -> RegistryChange {
        RegistryChange {
            op: op.into(),
            key: key.into(),
            ..RegistryChange::default()
        }
    }

    fn set(key: &str, name: &str, kind: &str, data: &str) -> RegistryChange {
        RegistryChange {
            name: name.into(),
            kind: kind.into(),
            data: data.into(),
            ..ask(op::SET_VALUE, key)
        }
    }

    fn changed(answer: ToolAnswer) -> ToolChanged {
        match answer.body {
            Some(tool_answer::Body::Changed(changed)) => *changed,
            other => panic!("{other:?}"),
        }
    }

    fn read(key: &str) -> RegistryKey {
        match list(&ListKey { key: key.into() }).body {
            Some(tool_answer::Body::Key(key)) => key,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn values_are_set_read_back_and_deleted_with_before_and_after() {
        let scratch = Scratch::new("values");
        let key = scratch.0.as_str();
        for (name, kind, data) in [
            ("Path", kind::EXPAND_SZ, r"%ProgramFiles%\Example"),
            ("Names", kind::MULTI_SZ, "one\ntwo"),
            ("Level", kind::DWORD, "3"),
            ("Big", kind::QWORD, "18446744073709551615"),
            ("Blob", kind::BINARY, "01 0a ff"),
            ("", kind::SZ, "the default value"),
        ] {
            let done = changed(change(&set(key, name, kind, data)));
            assert_eq!(
                (done.before_kind.as_str(), done.before.as_str()),
                ("", ""),
                "{name}"
            );
            assert_eq!(
                (done.after_kind.as_str(), done.after.as_str()),
                (kind, data),
                "{name}"
            );
        }
        let listed = read(key);
        let shown: Vec<(&str, &str, &str)> = listed
            .values
            .iter()
            .map(|v| (v.name.as_str(), v.kind.as_str(), v.data.as_str()))
            .collect();
        assert_eq!(shown[0], ("", kind::SZ, "the default value"));
        assert!(shown.contains(&("Level", kind::DWORD, "3")), "{shown:?}");
        assert!(
            shown.contains(&("Names", kind::MULTI_SZ, "one\ntwo")),
            "{shown:?}"
        );
        // Replacing says what was there.
        let replaced = changed(change(&set(key, "Level", kind::SZ, "high")));
        assert_eq!(
            (replaced.before_kind.as_str(), replaced.before.as_str()),
            (kind::DWORD, "3")
        );
        let deleted = changed(change(&RegistryChange {
            name: "Level".into(),
            ..ask(op::DELETE_VALUE, key)
        }));
        assert_eq!(
            (deleted.before_kind.as_str(), deleted.after_kind.as_str()),
            (kind::SZ, "")
        );
        let again = change(&RegistryChange {
            name: "Level".into(),
            ..ask(op::DELETE_VALUE, key)
        });
        assert_eq!(code_of(&again), code::NOT_FOUND);
    }

    #[test]
    fn a_key_holding_anything_is_deleted_only_when_asked() {
        let scratch = Scratch::new("keys");
        let child = format!(r"{}\Child", scratch.0);
        changed(change(&ask(op::CREATE_KEY, &child)));
        assert_eq!(
            code_of(&change(&ask(op::CREATE_KEY, &child))),
            code::INVALID
        );
        changed(change(&set(&child, "Value", kind::SZ, "x")));
        // Its parent must exist.
        let orphan = format!(r"{}\Missing\Grandchild", scratch.0);
        assert_eq!(
            code_of(&change(&ask(op::CREATE_KEY, &orphan))),
            code::NOT_FOUND
        );
        let refused = change(&ask(op::DELETE_KEY, &scratch.0));
        assert_eq!(code_of(&refused), code::INVALID);
        let gone = changed(change(&RegistryChange {
            recursive: true,
            ..ask(op::DELETE_KEY, &scratch.0)
        }));
        assert_eq!(gone.count, 2);
        assert_eq!(gone.before, "1 subkeys, 1 values");
        assert_eq!(
            code_of(&list(&ListKey {
                key: scratch.0.clone()
            })),
            code::NOT_FOUND
        );
    }

    #[test]
    fn protected_keys_are_refused_before_windows_is_asked() {
        let defender = set(
            r"HKLM\SOFTWARE\Microsoft\Windows Defender\Exclusions\Paths",
            r"C:\",
            kind::DWORD,
            "0",
        );
        assert_eq!(code_of(&change(&defender)), code::PROTECTED);
        let agent = ask(
            op::DELETE_KEY,
            r"HKLM\SYSTEM\ControlSet001\Services\MonitorFlowAgent",
        );
        assert_eq!(code_of(&change(&agent)), code::PROTECTED);
        assert_eq!(
            code_of(&change(&ask(op::DELETE_KEY, r"HKLM\SOFTWARE"))),
            code::PROTECTED
        );
    }
}
