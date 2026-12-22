use super::*;

/// The test of one rule file, called by the test `build.rs` makes for it:
/// it is valid, and each example proposes what it says, the rule alone.
pub(crate) fn check_file(file: &str) {
    let (_, text) = FILES
        .iter()
        .find(|(name, _)| *name == file)
        .expect("build.rs lists every file");
    let rule = parse(file, text).unwrap_or_else(|e| panic!("{e}"));
    for (i, example) in rule.examples.iter().enumerate() {
        let facts = Facts {
            system: example.system.unwrap_or(rule.systems[0]),
            units: &example.units,
            windows_services: &example.windows_services,
            ports: &example.ports,
        };
        let proposed: Vec<String> = rule
            .detect_in(&facts, &BTreeSet::new())
            .map(|found| found.proposals().iter().map(Proposal::render).collect())
            .unwrap_or_default();
        assert_eq!(
            proposed,
            example.proposes,
            "rules/{file}, example {}: proposes {proposed:?}, the example says {:?}",
            i + 1,
            example.proposes
        );
    }
}

const MINIMAL: &str = r#"
key = "thing"
name = { en = "Thing", fr = "Truc" }
systems = ["linux"]

[detect]
units = ["thing"]

[[example]]
units = ["thing.service"]
proposes = ["systemd units=thing.service"]
"#;

fn problem(text: &str) -> String {
    parse("thing.toml", text).unwrap_err().to_string()
}

#[test]
fn every_file_is_a_rule_and_keys_are_their_names() {
    assert_eq!(rules().len(), FILES.len());
    // By key, the fallback last.
    let keys: Vec<&str> = rules().iter().map(|r| r.key.as_str()).collect();
    assert_eq!(keys.last(), Some(&"web"));
    assert!(keys[..keys.len() - 1].is_sorted());
}

#[test]
fn a_minimal_rule_parses() {
    let rule = parse("thing.toml", MINIMAL).unwrap();
    assert_eq!(rule.name.fr, "Truc");
    assert!(rule.checks.is_empty() && rule.note.is_none() && !rule.fallback);
}

#[test]
fn errors_name_the_file_and_what_is_wrong() {
    let typo = problem(&MINIMAL.replace("units = [\"thing\"]", "unit = [\"thing\"]"));
    assert!(typo.starts_with("rules/thing.toml: "), "{typo}");
    assert!(typo.contains("unknown field `unit`"), "{typo}");
    assert!(problem(&MINIMAL.replace("\"thing\"\n", "\"other\"\n"))
        .contains("key `other` must be the file's name, `thing`"));
    assert!(
        problem(&MINIMAL.replace("\"thing\"]", "\"thing.service\"]"))
            .contains("`thing.service` is not a unit name without `.service`")
    );
    assert!(problem(&MINIMAL.replace("\"linux\"", "\"windows\"")).contains("add \"linux\""));
    assert!(problem(&MINIMAL.replace("\"linux\"", "\"bsd\"")).contains("unknown variant `bsd`"));
    let port = problem(&MINIMAL.replace("units = [\"thing\"]", "ports = [70000]"));
    assert!(
        port.contains("ports = [70000]") && port.contains("expected u16"),
        "{port}"
    );
    assert!(
        problem(&MINIMAL.replace("units = [\"thing\"]", "port_alone = true"))
            .contains("detect: give units")
    );
    assert!(problem(&MINIMAL.replace(
        "proposes = [\"systemd units=thing.service\"]",
        "proposes = []"
    ))
    .contains("at least one [[example]]"));
}

#[test]
fn checks_are_parsed_with_their_alerts_and_checked() {
    let with_check = format!(
        "{MINIMAL}\n[[check]]\nkind = \"redis\"\nparams = {{ host = \"127.0.0.1\", port = 6379, tls = false }}\n\
         interval_s = 60\n[[check.alert]]\nmetric = \"up\"\ncomparison = \"<\"\ncritical = 1\nduration_s = 120\n"
    );
    let rule = parse("thing.toml", &with_check).unwrap();
    let check = &rule.checks[0];
    assert_eq!(check.params["port"], "6379");
    assert_eq!(check.params["tls"], "false");
    assert_eq!(check.alerts[0].critical, Some(1.0));
    assert!(
        problem(&with_check.replace("interval_s = 60", "interval_s = 5")).contains("interval_s")
    );
    assert!(problem(&with_check.replace("\"<\"", "\"!=\"")).contains("comparison"));
    assert!(problem(&with_check.replace("critical = 1\n", "")).contains("needs warning, critical"));
    assert!(
        problem(&with_check.replace("kind = \"redis\"", "kind = \"Redis\""))
            .contains("kind `Redis`")
    );
}

fn facts<'a>(units: &'a [String], ports: &'a [u16]) -> Facts<'a> {
    Facts {
        system: System::Linux,
        units,
        windows_services: &[],
        ports,
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn units_match_exactly_or_as_templates() {
    let stems = strings(&["postgresql", "ssh"]);
    assert!(unit_matches("postgresql@16-main.service", &stems));
    assert!(unit_matches("ssh.service", &stems));
    assert!(!unit_matches("postgresql-backup.service", &stems));
    assert!(!unit_matches("sshguard.service", &stems));
}

#[test]
fn a_port_goes_to_the_first_rule_and_the_fallback_gets_the_rest() {
    let units = strings(&["apache2.service", "nginx.service"]);
    let found = find(rules(), &facts(&units, &[80, 443, 8443]));
    let keys: Vec<&str> = found.iter().map(|f| f.rule.key.as_str()).collect();
    assert_eq!(keys, ["apache", "nginx"]);
    assert_eq!(found[0].ports, [80, 443]);
    assert!(found[1].ports.is_empty() && found[1].running());
    // Nothing recognises the web server: the fallback, by its port alone.
    let found = find(rules(), &facts(&[], &[443]));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].rule.key, "web");
    assert!(!found[0].running());
}

#[test]
fn rules_apply_to_their_systems_only() {
    let units = strings(&["nginx.service"]);
    let mut on_windows = facts(&units, &[]);
    on_windows.system = System::Windows;
    assert!(find(rules(), &on_windows).is_empty());
}

#[test]
fn windows_services_match_regardless_of_case() {
    let text = MINIMAL
        .replace("[\"linux\"]", "[\"windows\"]")
        .replace("units = [\"thing\"]", "windows_services = [\"Thing\"]")
        .replace(
            "units = [\"thing.service\"]",
            "windows_services = [\"THING\"]",
        )
        .replace(
            "systemd units=thing.service",
            "windows_service services=THING",
        );
    let rule = parse("thing.toml", &text).unwrap();
    let services = strings(&["THING"]);
    let found = rule
        .detect_in(
            &Facts {
                system: System::Windows,
                units: &[],
                windows_services: &services,
                ports: &[],
            },
            &BTreeSet::new(),
        )
        .unwrap();
    assert_eq!(
        found.proposals()[0].render(),
        "windows_service services=THING"
    );
    assert_eq!(found.proposals()[0].alerts, [down_alert("active")]);
}

#[test]
fn a_windows_service_ending_in_a_dollar_matches_its_instances() {
    let pattern = "MSSQL$";
    assert!(windows_service_matches("MSSQL$SQLEXPRESS", pattern));
    assert!(windows_service_matches("mssql$reports", pattern));
    assert!(!windows_service_matches("MSSQL$", pattern));
    assert!(!windows_service_matches("MSSQLSERVER", pattern));
    assert!(!windows_service_matches("SQLAgent$SQLEXPRESS", pattern));
    // Without the `$`, the name alone.
    assert!(windows_service_matches("w3svc", "W3SVC"));
    assert!(!windows_service_matches("W3SVC2", "W3SVC"));
}
