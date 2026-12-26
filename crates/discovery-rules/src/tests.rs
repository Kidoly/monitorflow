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
        let facts = example.facts(&rule);
        let found = rule.detect_in(&facts, &BTreeSet::new());
        let proposed: Vec<String> = found
            .as_ref()
            .map(|found| found.proposals().iter().map(Proposal::render).collect())
            .unwrap_or_default();
        assert_eq!(
            proposed,
            example.proposes,
            "rules/{file}, example {}: proposes {proposed:?}, the example says {:?}",
            i + 1,
            example.proposes
        );
        if let Some(note) = example.note {
            let shown = found.as_ref().and_then(|f| f.note()).is_some();
            assert_eq!(
                shown,
                note,
                "rules/{file}, example {}: the note {}, the example says note = {note}",
                i + 1,
                if shown { "shows" } else { "does not show" }
            );
        }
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
    let asking = with_check.replace("interval_s = 60", "interval_s = 60\nasks = [\"password\"]");
    assert_eq!(
        parse("thing.toml", &asking).unwrap().checks[0].asks,
        ["password"]
    );
    assert!(problem(&asking.replace("[\"password\"]", "[\"port\"]")).contains("asks `port`"));
}

#[test]
fn ports_can_be_evidence_only() {
    let text = MINIMAL
        .replace("units = [\"thing\"]", "units = [\"thing\"]\nports = [7000]")
        .replace(
            "systems = [\"linux\"]",
            "systems = [\"linux\"]\nport_checks = false",
        );
    let rule = parse("thing.toml", &text).unwrap();
    let units = strings(&["thing.service"]);
    let found = rule
        .detect_in(&facts(&units, &[7000]), &BTreeSet::new())
        .unwrap();
    assert_eq!(found.ports, [7000]);
    let proposed: Vec<String> = found.proposals().iter().map(Proposal::render).collect();
    assert_eq!(proposed, ["systemd units=thing.service"]);
}

fn facts<'a>(units: &'a [String], ports: &'a [u16]) -> Facts<'a> {
    Facts::new(System::Linux, units, ports)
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
    let mut facts = Facts::new(System::Windows, &[], &[]);
    facts.windows_services = &services;
    let found = rule.detect_in(&facts, &BTreeSet::new()).unwrap();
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

#[test]
fn files_sockets_and_commands_are_found_when_the_agent_saw_them() {
    let text = MINIMAL
        .replace(
            "units = [\"thing\"]",
            "files = [\"/etc/thing\"]\nsockets = [\"/run/thing.sock\"]\ncommands = [[\"docker\", \"ps\", \"--quiet\"]]",
        )
        .replace("units = [\"thing.service\"]", "files = [\"/etc/thing\"]")
        .replace("proposes = [\"systemd units=thing.service\"]", "proposes = []");
    // An example proposes nothing here: the rule has no check of its own.
    let text = format!("{text}\n[[check]]\nkind = \"thing\"\n");
    let text = text.replace("proposes = []", "proposes = [\"thing\"]");
    let rule = parse("thing.toml", &text).unwrap();
    let linux = probes(std::slice::from_ref(&rule), Some(System::Linux));
    assert_eq!(linux.files, BTreeSet::from(["/etc/thing".to_owned()]));
    assert_eq!(
        linux.sockets,
        BTreeSet::from(["/run/thing.sock".to_owned()])
    );
    assert!(linux
        .commands
        .contains(&strings(&["docker", "ps", "--quiet"])));
    assert_eq!(
        probes(std::slice::from_ref(&rule), Some(System::Windows)),
        Probes::default()
    );

    let nothing = Facts::new(System::Linux, &[], &[]);
    assert!(rule.detect_in(&nothing, &BTreeSet::new()).is_none());
    let sockets = strings(&["/run/thing.sock"]);
    let mut seen = nothing;
    seen.sockets = &sockets;
    let found = rule.detect_in(&seen, &BTreeSet::new()).unwrap();
    assert!(found.installed() && !found.running());
    assert_eq!(found.sockets, sockets);
    let commands = strings(&["docker ps --quiet"]);
    let mut seen = nothing;
    seen.commands = &commands;
    assert_eq!(
        rule.detect_in(&seen, &BTreeSet::new()).unwrap().commands,
        commands
    );
}

#[test]
fn a_note_can_be_for_sockets_the_agent_may_not_use() {
    let text = MINIMAL.replace(
        "units = [\"thing\"]",
        "units = [\"thing\"]\nsockets = [\"/run/thing.sock\"]",
    );
    let note = "[note]\nen = \"Let the agent in.\"\nfr = \"Laissez entrer l’agent.\"\n";
    let always = parse("thing.toml", &format!("{text}\n{note}")).unwrap();
    let rule = parse(
        "thing.toml",
        &format!("{text}\n{note}if_unusable = [\"/run/thing.sock\"]\n"),
    )
    .unwrap();
    let units = strings(&["thing.service"]);
    let sockets = strings(&["/run/thing.sock"]);
    let mut facts = Facts::new(System::Linux, &units, &[]);
    // Without the socket, or with one the agent may use: no note.
    let shown = |rule: &Rule, facts: &Facts| {
        let found = rule.detect_in(facts, &BTreeSet::new()).unwrap();
        found.note().map(|n| n.en.clone())
    };
    assert_eq!(shown(&rule, &facts), None);
    assert_eq!(shown(&always, &facts).as_deref(), Some("Let the agent in."));
    facts.sockets = &sockets;
    facts.usable_sockets = &sockets;
    assert_eq!(shown(&rule, &facts), None);
    facts.usable_sockets = &[];
    assert_eq!(shown(&rule, &facts).as_deref(), Some("Let the agent in."));
    let found = rule.detect_in(&facts, &BTreeSet::new()).unwrap();
    assert_eq!(found.unusable_sockets, sockets);

    // A socket the rule does not look for cannot be the note's.
    let other = format!("{text}\n{note}if_unusable = [\"/run/other.sock\"]\n");
    assert!(problem(&other)
        .contains("note.if_unusable: `/run/other.sock` must be one of detect.sockets"));
}

#[test]
fn only_the_listed_commands_and_clean_paths_are_allowed() {
    let with = |detect: &str| {
        MINIMAL.replace(
            "units = [\"thing\"]",
            &format!("units = [\"thing\"]\n{detect}"),
        )
    };
    assert!(
        problem(&with("commands = [[\"docker\", \"rm\", \"-f\", \"web\"]]"))
            .contains("`docker rm -f web` is not one of the commands a rule may run")
    );
    assert!(problem(&with("commands = [[\"docker\", \"ps\"]]")).contains("`docker ps` is not one"));
    for bad in ["etc/thing", "/etc/../shadow", "/etc/thing/", "/etc//thing"] {
        assert!(
            problem(&with(&format!("files = [\"{bad}\"]"))).contains("is not an absolute path"),
            "{bad}"
        );
    }
    assert!(problem(&with("sockets = [\"/run/./x.sock\"]")).contains("detect.sockets"));
    assert!(valid_path("/run/docker.sock") && valid_path("/etc/pve/.version"));
}

/// No rule runs a command outside [`COMMANDS`], and each listed command is
/// read-only by its words: no subcommand that changes anything.
#[test]
fn every_rule_runs_listed_commands_only() {
    for rule in rules() {
        for words in &rule.detect.commands {
            assert!(
                COMMANDS.iter().any(|c| c == words),
                "rules/{}.toml runs {words:?}",
                rule.key
            );
        }
    }
    for command in COMMANDS {
        assert!(
            matches!(
                command,
                ["docker" | "podman", "ps" | "version" | "info", ..]
                    | [
                        "systemctl",
                        "is-active" | "is-enabled" | "show" | "list-units",
                        ..
                    ]
            ),
            "{command:?} is not a read-only command"
        );
    }
}

#[test]
fn a_service_may_listen_on_the_ports_its_rule_names() {
    let on = |service: &str, port| may_listen(rules(), System::Linux, service, port);
    assert!(on("nginx.service", 443));
    assert!(on("nginx", 80));
    assert!(on("postgresql@16-main.service", 5432));
    assert!(!on("nginx.service", 5432));
    // `web` names port 80 for servers it does not recognise.
    assert!(!on("custom.service", 80));
    assert!(may_listen(rules(), System::Windows, "w3svc", 80));
    assert!(!may_listen(rules(), System::Linux, "w3svc", 80));
}
