use monitorflow_common::proto::v1::ServiceInfo;
use monitorflow_common::remote_tools::MAX_SERVICES;

use super::finish;

fn named(name: &str) -> ServiceInfo {
    ServiceInfo {
        name: name.to_owned(),
        ..ServiceInfo::default()
    }
}

#[test]
fn the_list_is_by_name_without_case_and_capped() {
    let list = finish(
        vec![
            named("sshd.service"),
            named("Apache2.service"),
            named("cron.service"),
        ],
        "monitorflow".into(),
    );
    let names: Vec<_> = list.services.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Apache2.service", "cron.service", "sshd.service"]);
    assert!(!list.truncated);
    assert_eq!(list.account, "monitorflow");

    let many = (0..MAX_SERVICES + 3)
        .map(|i| named(&format!("u{i:05}.service")))
        .collect();
    let list = finish(many, String::new());
    assert_eq!(list.services.len(), MAX_SERVICES);
    assert!(list.truncated);
}

#[cfg(target_os = "linux")]
mod linux {
    use monitorflow_common::remote_tools::service::{start, state};

    use super::super::linux::{merge, parse_unit_files, parse_units, start_of, state_of, template};

    const UNITS: &str = "\
alsa-restore.service                     loaded    active   exited  Save/Restore Sound Card State
● apache2.service                        loaded    failed   failed  The Apache HTTP Server
getty@tty1.service                       loaded    active   running Getty on tty1
nginx.service                            loaded    active   running A high performance web server and a reverse proxy server
plymouth-quit-wait.service               not-found inactive dead    plymouth-quit-wait.service
postgresql@16-main.service               loaded    activating start  PostgreSQL Cluster 16-main
";

    const FILES: &str = "\
accounts-daemon.service                      disabled        disabled
alsa-restore.service                         static          -
apache2.service                              enabled         enabled
getty@.service                               enabled         enabled
nginx.service                                enabled         enabled
postgresql@.service                          indirect        enabled
redis-server.service                         disabled
";

    #[test]
    fn units_keep_their_description_whole() {
        let units = parse_units(UNITS);
        assert_eq!(units.len(), 6);
        let apache = &units[1];
        assert_eq!(
            (apache.name.as_str(), apache.active.as_str()),
            ("apache2.service", "failed")
        );
        assert_eq!(apache.description, "The Apache HTTP Server");
        assert_eq!(
            units[3].description,
            "A high performance web server and a reverse proxy server"
        );
        // Lines that are not units are skipped.
        assert!(parse_units("\n  \nnot a unit line\n").is_empty());
    }

    #[test]
    fn unit_files_give_their_state_with_or_without_a_preset() {
        let files = parse_unit_files(FILES);
        assert_eq!(files["accounts-daemon.service"], "disabled");
        assert_eq!(files["redis-server.service"], "disabled");
        assert_eq!(files["getty@.service"], "enabled");
        assert!(template("getty@.service"));
        assert!(!template("getty@tty1.service"));
    }

    #[test]
    fn states_and_starts_become_the_tabs_words() {
        assert_eq!(state_of("active"), state::RUNNING);
        assert_eq!(state_of("inactive"), state::STOPPED);
        assert_eq!(state_of("failed"), state::FAILED);
        assert_eq!(state_of("activating"), state::STARTING);
        assert_eq!(state_of("deactivating"), state::STOPPING);
        assert_eq!(state_of("maintenance"), state::OTHER);
        assert_eq!(start_of("enabled"), start::AUTOMATIC);
        assert_eq!(start_of("disabled"), start::MANUAL);
        assert_eq!(start_of("masked"), start::DISABLED);
        // What `enable` and `disable` cannot change.
        for word in ["static", "indirect", "generated", "transient", "alias", ""] {
            assert_eq!(start_of(word), start::STATIC, "{word}");
        }
    }

    #[test]
    fn loaded_units_and_unit_files_merge_by_name() {
        let services = merge(parse_units(UNITS), &parse_unit_files(FILES));
        let names: Vec<_> = services.iter().map(|s| s.name.as_str()).collect();
        // A unit systemd only heard of is left out, templates too; unit
        // files never loaded are there, stopped.
        assert_eq!(
            names,
            [
                "accounts-daemon.service",
                "alsa-restore.service",
                "apache2.service",
                "getty@tty1.service",
                "nginx.service",
                "postgresql@16-main.service",
                "redis-server.service",
            ]
        );
        let by = |name: &str| services.iter().find(|s| s.name == name).unwrap();
        let nginx = by("nginx.service");
        assert_eq!(
            (nginx.state.as_str(), nginx.detail.as_str()),
            (state::RUNNING, "active (running)")
        );
        assert_eq!(
            (nginx.start.as_str(), nginx.start_detail.as_str()),
            (start::AUTOMATIC, "enabled")
        );
        // An instance has its template's start.
        assert_eq!(by("getty@tty1.service").start, start::AUTOMATIC);
        assert_eq!(by("postgresql@16-main.service").start, start::STATIC);
        assert_eq!(by("postgresql@16-main.service").state, state::STARTING);
        let redis = by("redis-server.service");
        assert_eq!(
            (redis.state.as_str(), redis.start.as_str()),
            (state::STOPPED, start::MANUAL)
        );
        assert!(redis.description.is_empty());
        assert_eq!(by("apache2.service").state, state::FAILED);
    }

    /// The real list, where the machine runs systemd.
    #[tokio::test]
    async fn this_machine_lists_its_services() {
        if !std::path::Path::new("/run/systemd/system").exists() {
            return;
        }
        let services = super::super::linux::list().await.expect("systemctl lists");
        assert!(!services.is_empty());
        assert!(services
            .iter()
            .all(|s| s.name.ends_with(".service") && !template(&s.name)));
    }
}

#[cfg(windows)]
mod nt {
    use monitorflow_common::remote_tools::service::{start, state};
    use windows_sys::Win32::System::Services::{
        SERVICE_AUTO_START, SERVICE_BOOT_START, SERVICE_DEMAND_START, SERVICE_DISABLED,
        SERVICE_PAUSED, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STOPPED,
        SERVICE_STOP_PENDING,
    };

    use super::super::windows::{list, start_of, state_of};

    #[test]
    fn states_and_start_types_become_the_tabs_words() {
        assert_eq!(state_of(SERVICE_RUNNING), state::RUNNING);
        assert_eq!(state_of(SERVICE_STOPPED), state::STOPPED);
        assert_eq!(state_of(SERVICE_START_PENDING), state::STARTING);
        assert_eq!(state_of(SERVICE_STOP_PENDING), state::STOPPING);
        assert_eq!(state_of(SERVICE_PAUSED), state::PAUSED);
        assert_eq!(state_of(99), state::OTHER);
        assert_eq!(start_of(SERVICE_AUTO_START, false), start::AUTOMATIC);
        assert_eq!(start_of(SERVICE_AUTO_START, true), start::DELAYED);
        assert_eq!(start_of(SERVICE_DEMAND_START, false), start::MANUAL);
        assert_eq!(start_of(SERVICE_DISABLED, false), start::DISABLED);
        assert_eq!(start_of(SERVICE_BOOT_START, false), start::STATIC);
    }

    /// The event log service runs on every Windows, started at boot, as
    /// LocalService, in a process of its own or a shared `svchost`.
    #[test]
    fn this_machine_lists_its_services_with_their_start_and_account() {
        let services = list().expect("the SCM lists");
        assert!(services.len() > 50, "{}", services.len());
        let eventlog = services
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case("EventLog"))
            .expect("EventLog is listed");
        assert_eq!(eventlog.state, state::RUNNING);
        assert_eq!(eventlog.start, start::AUTOMATIC);
        assert!(eventlog.pid > 0);
        assert!(!eventlog.description.is_empty());
        assert!(
            eventlog.account.to_lowercase().contains("localservice"),
            "{}",
            eventlog.account
        );
        // Drivers are not services of the tab.
        assert!(!services
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case("Tcpip")));
    }
}
