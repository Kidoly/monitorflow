//! Check recommendations (ADR-0134): what a server's agent saw running,
//! turned into checks that the server does not have yet by the discovery
//! rules (ADR-0229, `monitorflow-discovery-rules`). Computed when asked,
//! from the latest discovery report and the server's effective checks;
//! nothing here adds a check.

use std::collections::{BTreeMap, BTreeSet};

use monitorflow_discovery_rules::{self as rules, Facts, Proposal};
use serde::Serialize;

use crate::discovery::Discovered;

pub use monitorflow_discovery_rules::System;

/// A check a recommendation proposes, as the API takes it, with the
/// alerts that come with it.
#[derive(Debug, Clone, PartialEq, Serialize, utoipa::ToSchema)]
#[schema(as = RecommendedCheck)]
pub struct Proposed {
    /// The kind of check: `systemd`, `port`.
    pub kind: String,
    /// Its parameters, as the API takes them: `{"units":
    /// "nginx.service"}`, `{"port": "5432", "host": "127.0.0.1"}`.
    pub params: BTreeMap<String, String>,
    /// How often it runs, in milliseconds; null for the site's interval.
    pub interval_ms: Option<u64>,
    /// The alerts that come with it.
    pub alerts: Vec<ProposedAlert>,
    /// Parameters a person gives before it works, like `password` or the
    /// `token` of a Proxmox VE check; empty when it works as proposed.
    pub asks: Vec<String>,
}

/// An alert a proposed check comes with: a threshold on one of its
/// metrics, named after the check once added.
#[derive(Debug, Clone, PartialEq, Serialize, utoipa::ToSchema)]
#[schema(as = RecommendedAlert)]
pub struct ProposedAlert {
    /// The check's metric, by its suffix: `active` for a service, `up`
    /// for a port.
    pub metric: String,
    /// `<`, `<=`, `>` or `>=`.
    pub comparison: String,
    pub warning: Option<f64>,
    pub critical: Option<f64>,
    /// How long it must hold before it alerts, in seconds.
    pub duration_s: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, utoipa::ToSchema)]
pub struct Recommendation {
    /// Stable for what it is about, for dismissals: `postgresql`,
    /// `share:/mnt/backup`.
    pub key: String,
    /// "PostgreSQL is running".
    pub title: String,
    /// The software as `title` names it, in each language of the interface;
    /// null for a share.
    pub name: Option<RecommendationNote>,
    /// What the agent saw: "postgresql@16-main.service is running".
    pub evidence: Vec<String>,
    pub checks: Vec<Proposed>,
    /// A step a person takes by hand, from the rule: making the token a
    /// Proxmox VE check asks for, letting the agent use Docker's socket.
    /// Null when there is none.
    pub note: Option<RecommendationNote>,
}

/// A rule's note or name in each language of the interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct RecommendationNote {
    pub en: String,
    pub fr: String,
}

/// What the server checks already, from its effective configuration.
#[derive(Debug, Default)]
pub struct Covered {
    /// Unit names with their suffix, like `nginx.service`.
    pub units: BTreeSet<String>,
    /// `(host, port)` of port checks.
    pub ports: BTreeSet<(String, u16)>,
    /// Windows service names, in lowercase, as Windows compares them.
    pub windows_services: BTreeSet<String>,
    /// Checks of other kinds, by kind and what they watch ([`identity`]).
    pub others: BTreeSet<(String, Vec<String>)>,
}

const LOCAL_HOSTS: &[&str] = &["127.0.0.1", "localhost", "::1", "[::1]"];

/// `host`, with every name of this machine as `127.0.0.1`.
pub(crate) fn local(host: String) -> String {
    if host.is_empty() || LOCAL_HOSTS.contains(&host.as_str()) {
        "127.0.0.1".into()
    } else {
        host
    }
}

/// The parameters that say what a check of another kind watches.
const IDENTITY: &[&str] = &["host", "port", "instance", "engine", "url"];

/// What a check of `kind` watches: its [`IDENTITY`] parameters, with the
/// defaults of the kind's template (ADR-0183) when absent, so a
/// `postgresql` check on `localhost` covers one proposed on `127.0.0.1`
/// and port 5432.
fn identity(kind: &str, param: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let template = monitorflow_apps::templates::of(kind);
    IDENTITY
        .iter()
        .map(|key| {
            let given = param(key)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty());
            let value = given
                .or_else(|| {
                    let param = template?.params.iter().find(|p| p.name == *key)?;
                    param.default.map(str::to_owned)
                })
                .unwrap_or_default();
            if *key == "host" {
                local(value)
            } else {
                value
            }
        })
        .collect()
}

impl Covered {
    /// Adds an enabled check of `kind` with `params` (string values).
    pub fn add(&mut self, kind: &str, param: impl Fn(&str) -> Option<String>) {
        match kind {
            "systemd" => {
                for unit in param("units").unwrap_or_default().split(',') {
                    let unit = unit.trim();
                    if unit.is_empty() {
                        continue;
                    }
                    let unit = if unit.contains('.') {
                        unit.to_owned()
                    } else {
                        format!("{unit}.service")
                    };
                    self.units.insert(unit);
                }
            }
            "port" => {
                let host = local(param("host").unwrap_or_default());
                if let Some(port) = param("port").and_then(|p| p.parse().ok()) {
                    self.ports.insert((host, port));
                }
            }
            "windows_service" => {
                for name in param("services").unwrap_or_default().split(',') {
                    let name = name.trim();
                    if !name.is_empty() {
                        self.windows_services.insert(name.to_ascii_lowercase());
                    }
                }
            }
            _ => {
                self.others
                    .insert((kind.to_owned(), identity(kind, &param)));
            }
        }
    }

    fn has(&self, check: &Proposed) -> bool {
        let param = |key: &str| check.params.get(key);
        match check.kind.as_str() {
            "systemd" => param("units").is_some_and(|unit| self.units.contains(unit)),
            "port" => match (param("host"), param("port").and_then(|p| p.parse().ok())) {
                (Some(host), Some(port)) => self.ports.contains(&(host.clone(), port)),
                _ => false,
            },
            "windows_service" => param("services")
                .is_some_and(|name| self.windows_services.contains(&name.to_ascii_lowercase())),
            // A check of the same kind that watches the same thing, its
            // host and port possibly left to the kind's defaults.
            kind => self
                .others
                .contains(&(kind.to_owned(), identity(kind, |key| param(key).cloned()))),
        }
    }
}

/// `proposal` as the API shows it, with the kind's recommended alerts
/// when its rule names none.
fn proposed(proposal: Proposal) -> Proposed {
    let alerts = if proposal.alerts.is_empty() {
        monitorflow_apps::templates::of(&proposal.kind)
            .map(|t| t.alerts)
            .unwrap_or_default()
            .iter()
            // A proposed alert is on the metric's value: a backup job's
            // no-data rule (ADR-0242) is not one.
            .filter(|a| a.kind == "value")
            .map(|a| ProposedAlert {
                metric: a.suffix.to_owned(),
                comparison: a.comparison.to_owned(),
                warning: a.warning,
                critical: a.critical,
                duration_s: u32::try_from(a.minutes.max(0)).unwrap_or(0) * 60,
            })
            .collect()
    } else {
        proposal
            .alerts
            .into_iter()
            .map(|a| ProposedAlert {
                metric: a.metric,
                comparison: a.comparison,
                warning: a.warning,
                critical: a.critical,
                duration_s: a.duration_s,
            })
            .collect()
    };
    Proposed {
        kind: proposal.kind,
        params: proposal.params,
        interval_ms: proposal.interval_s.map(|s| u64::from(s) * 1000),
        alerts,
        asks: proposal.asks,
    }
}

/// A port check of `host`, with its alert.
fn port(port: u16, host: &str) -> Proposed {
    proposed(Proposal {
        kind: "port".into(),
        params: BTreeMap::from([
            ("host".to_owned(), host.to_owned()),
            ("port".to_owned(), port.to_string()),
        ]),
        interval_s: None,
        alerts: vec![rules::down_alert("up")],
        asks: Vec::new(),
    })
}

/// The recommendations for `found` on a machine of `system`, without the
/// checks `covered` has, and without a recommendation that has none left.
pub fn recommend(found: &Discovered, system: System, covered: &Covered) -> Vec<Recommendation> {
    let ports: Vec<u16> = found
        .ports
        .iter()
        .filter(|p| p.local)
        .map(|p| p.port)
        .collect();
    // Only a Windows machine's: a rule for both systems would otherwise
    // read them on a Linux machine whose report has some.
    let windows_services: Vec<String> = match system {
        System::Windows => found
            .windows_services
            .iter()
            .map(|s| s.name.clone())
            .collect(),
        System::Linux => Vec::new(),
    };
    let (sockets, usable_sockets) = (found.probes.socket_paths(), found.probes.usable_sockets());
    let facts = Facts {
        windows_services: &windows_services,
        files: &found.probes.files,
        sockets: &sockets,
        usable_sockets: &usable_sockets,
        commands: &found.probes.commands,
        ..Facts::new(system, &found.services, &ports)
    };
    let mut out = Vec::new();
    // What earlier recommendations propose: nginx and Apache on one
    // machine propose the same website check once.
    let mut proposed_before = Covered::default();
    for finding in rules::find(rules::rules(), &facts) {
        let checks: Vec<Proposed> = finding
            .proposals()
            .into_iter()
            .map(proposed)
            .filter(|c| !covered.has(c) && !proposed_before.has(c))
            .collect();
        if checks.is_empty() {
            continue;
        }
        for check in &checks {
            proposed_before.add(&check.kind, |k| check.params.get(k).cloned());
        }
        let mut evidence: Vec<String> = finding
            .units
            .iter()
            .chain(&finding.windows_services)
            .map(|u| format!("{u} is running"))
            .collect();
        evidence.extend(
            finding
                .ports
                .iter()
                .map(|p| format!("port {p} is listening")),
        );
        evidence.extend(finding.files.iter().map(|path| format!("{path} exists")));
        evidence.extend(finding.sockets.iter().map(|path| {
            if finding.unusable_sockets.contains(path) {
                format!("{path} exists but the agent may not use it")
            } else {
                format!("{path} exists")
            }
        }));
        evidence.extend(finding.commands.iter().map(|c| format!("{c} succeeded")));
        let state = if finding.running() {
            "running"
        } else if finding.installed() {
            "installed"
        } else {
            "listening"
        };
        out.push(Recommendation {
            key: finding.rule.key.clone(),
            title: format!("{} is {state}", finding.rule.name.en),
            name: Some(RecommendationNote {
                en: finding.rule.name.en.clone(),
                fr: finding.rule.name.fr.clone(),
            }),
            evidence,
            checks,
            note: finding.note().map(|note| RecommendationNote {
                en: note.en.clone(),
                fr: note.fr.clone(),
            }),
        });
    }
    for mount in &found.mounts {
        let port_number = match mount.fs_type.as_str() {
            "nfs" | "nfs4" => 2049,
            // `smb`: a network drive of a Windows agent (ADR-0231).
            "cifs" | "smb3" | "smb" => 445,
            _ => continue,
        };
        if mount.source_host.is_empty() {
            continue;
        }
        let check = port(port_number, &mount.source_host);
        if covered.has(&check) {
            continue;
        }
        out.push(Recommendation {
            key: format!("share:{}", mount.path),
            title: format!("{} is a share on {}", mount.path, mount.source_host),
            name: None,
            evidence: vec![format!(
                "{} is mounted from {} ({})",
                mount.path, mount.source_host, mount.fs_type
            )],
            checks: vec![check],
            note: None,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::{Mount, Port, Probed, WindowsService};

    fn found(services: &[&str], ports: &[(u16, bool)]) -> Discovered {
        Discovered {
            services: services.iter().map(|s| (*s).to_owned()).collect(),
            ports: ports
                .iter()
                .map(|&(port, local)| Port {
                    port,
                    loopback_only: false,
                    local,
                })
                .collect(),
            mounts: Vec::new(),
            windows_services: Vec::new(),
            probes: Probed::default(),
        }
    }

    fn keys(recommendations: &[Recommendation]) -> Vec<&str> {
        recommendations.iter().map(|r| r.key.as_str()).collect()
    }

    fn linux(found: &Discovered, covered: &Covered) -> Vec<Recommendation> {
        recommend(found, System::Linux, covered)
    }

    fn service(unit: &str) -> Proposed {
        proposed(Proposal {
            kind: "systemd".into(),
            params: BTreeMap::from([("units".to_owned(), unit.to_owned())]),
            interval_s: None,
            alerts: vec![rules::down_alert("active")],
            asks: Vec::new(),
        })
    }

    #[test]
    fn a_running_service_and_its_port_make_one_recommendation() {
        let r = linux(
            &found(
                &["memcached.service", "cron.service"],
                &[(11211, true), (22, true)],
            ),
            &Covered::default(),
        );
        assert_eq!(keys(&r), ["memcached", "ssh"]);
        assert_eq!(r[0].title, "Memcached is running");
        assert_eq!(r[0].name.as_ref().unwrap().fr, "Memcached");
        assert_eq!(
            r[0].evidence,
            ["memcached.service is running", "port 11211 is listening"]
        );
        assert_eq!(
            r[0].checks,
            [service("memcached.service"), port(11211, "127.0.0.1")]
        );
        // Each with its alert: critical once down for a minute.
        let alert = &r[0].checks[0].alerts[0];
        assert_eq!(
            (
                alert.metric.as_str(),
                alert.comparison.as_str(),
                alert.critical,
                alert.duration_s
            ),
            ("active", "<", Some(1.0), 60)
        );
        assert_eq!(r[0].checks[1].alerts[0].metric, "up");
        // SSH by its port alone, as on a socket-activated host.
        assert_eq!(r[1].title, "SSH is listening");
        assert_eq!(r[1].checks, [port(22, "127.0.0.1")]);
        // A Windows machine has none of these rules.
        let found = found(&["nginx.service"], &[]);
        assert!(recommend(&found, System::Windows, &Covered::default()).is_empty());
    }

    #[test]
    fn the_docker_note_shows_when_the_agent_may_not_use_its_socket() {
        let mut found = found(&["docker.service"], &[]);
        found.probes.sockets.push(crate::discovery::Socket {
            path: "/var/run/docker.sock".into(),
            usable: false,
        });
        let r = linux(&found, &Covered::default());
        assert_eq!(keys(&r), ["docker"]);
        assert_eq!(
            r[0].evidence,
            [
                "docker.service is running",
                "/var/run/docker.sock exists but the agent may not use it"
            ]
        );
        assert_eq!(r[0].checks[1].kind, "docker");
        let note = r[0].note.as_ref().unwrap();
        assert!(note.en.contains("sudo usermod -aG docker monitorflow"));
        assert!(note.en.contains("is root on this machine") && note.fr.contains("est root"));
        // Once the agent may use it, no note.
        found.probes.sockets[0].usable = true;
        let r = linux(&found, &Covered::default());
        assert_eq!(r[0].evidence[1], "/var/run/docker.sock exists");
        assert!(r[0].note.is_none());
    }

    #[test]
    fn ports_go_to_the_first_rule_and_only_when_a_local_check_reaches_them() {
        let r = linux(
            &found(
                &["nginx.service", "apache2.service"],
                &[(80, true), (443, false)],
            ),
            &Covered::default(),
        );
        assert_eq!(keys(&r), ["apache", "nginx"]);
        assert_eq!(
            r[0].checks[..2],
            [service("apache2.service"), port(80, "127.0.0.1")]
        );
        // The website check, proposed once.
        assert_eq!(r[0].checks[2].params["url"], "http://127.0.0.1/");
        assert_eq!(r[1].checks, [service("nginx.service")]);
        // Port 53 of a local resolver, with no DNS server: nothing.
        assert!(linux(&found(&[], &[(53, true)]), &Covered::default()).is_empty());
        // An unknown web server, by its port.
        let r = linux(&found(&[], &[(443, true)]), &Covered::default());
        assert_eq!(
            (r[0].key.as_str(), r[0].title.as_str()),
            ("web", "A web server is listening")
        );
    }

    #[test]
    fn checks_the_server_has_are_left_out() {
        let mut covered = Covered::default();
        covered.add("systemd", |k| {
            (k == "units").then(|| "nginx, redis-server".to_owned())
        });
        covered.add("port", |k| match k {
            "port" => Some("80".into()),
            "host" => Some("localhost".into()),
            _ => None,
        });
        let found = found(
            &["nginx.service", "redis-server.service"],
            &[(6379, true), (80, true)],
        );
        // nginx keeps its website check; Redis its own check.
        let r = linux(&found, &covered);
        assert_eq!(keys(&r), ["nginx", "redis"]);
        assert_eq!(r[0].checks.len(), 1);
        assert_eq!(r[0].checks[0].kind, "http");
        assert_eq!(r[1].checks.len(), 1);
        assert_eq!(r[1].checks[0].kind, "redis");
        // A Redis check on localhost and its default port covers that.
        covered.add("redis", |k| (k == "host").then(|| "localhost".into()));
        assert_eq!(keys(&linux(&found, &covered)), ["nginx"]);
    }

    #[test]
    fn databases_get_their_own_check_with_the_password_to_give() {
        let r = linux(
            &found(&["postgresql@16-main.service"], &[(5432, true)]),
            &Covered::default(),
        );
        // The port is evidence: the PostgreSQL check connects to it.
        assert_eq!(r[0].evidence[1], "port 5432 is listening");
        assert_eq!(r[0].checks.len(), 2);
        let check = &r[0].checks[1];
        assert_eq!(check.kind, "postgresql");
        assert_eq!(check.params["user"], "monitorflow");
        assert_eq!(check.asks, ["password"]);
        let template = monitorflow_apps::templates::of("postgresql").unwrap();
        assert_eq!(check.alerts.len(), template.alerts.len());
        let note = r[0].note.as_ref().unwrap();
        assert!(note.en.contains("pg_monitor") && note.fr.contains("pg_monitor"));
        // Redis needs no account by default: nothing to ask.
        let r = linux(&found(&[], &[(6379, true)]), &Covered::default());
        assert_eq!(r[0].checks[0].kind, "redis");
        assert!(r[0].checks[0].asks.is_empty());
    }

    #[test]
    fn checks_of_other_kinds_cover_what_they_watch() {
        let proposal = |kind: &str, params: &[(&str, &str)]| {
            proposed(Proposal {
                kind: kind.into(),
                params: params
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                    .collect(),
                interval_s: None,
                alerts: Vec::new(),
                asks: Vec::new(),
            })
        };
        let mut covered = Covered::default();
        // A PostgreSQL check on localhost and the default port, a Docker
        // check with the default engine, a Windows service.
        covered.add("postgresql", |k| (k == "host").then(|| "localhost".into()));
        covered.add("docker", |_| None);
        covered.add("windows_service", |k| {
            (k == "services").then(|| "W3SVC, MSSQL$SQLEXPRESS".into())
        });
        let postgresql = proposal("postgresql", &[("host", "127.0.0.1"), ("port", "5432")]);
        assert!(covered.has(&postgresql));
        assert!(!covered.has(&proposal("postgresql", &[("port", "5433")])));
        assert!(!covered.has(&proposal("mysql", &[("host", "127.0.0.1")])));
        assert!(covered.has(&proposal("docker", &[])));
        assert!(!covered.has(&proposal("docker", &[("engine", "podman")])));
        assert!(covered.has(&proposal("windows_service", &[("services", "w3svc")])));
        assert!(covered.has(&proposal(
            "windows_service",
            &[("services", "MSSQL$SQLEXPRESS")]
        )));
        assert!(!covered.has(&proposal("windows_service", &[("services", "Spooler")])));
    }

    #[test]
    fn a_proxmox_node_gets_its_check_with_the_token_left_to_paste() {
        let node = found(
            &["pveproxy.service", "pve-cluster.service"],
            &[(8006, true)],
        );
        let r = linux(&node, &Covered::default());
        assert_eq!(keys(&r), ["proxmox", "proxmox-cluster"]);
        let check = &r[0].checks[2];
        assert_eq!(check.kind, "proxmox");
        assert_eq!(
            check.params,
            BTreeMap::from([
                ("host".to_owned(), "127.0.0.1".to_owned()),
                ("port".to_owned(), "8006".to_owned()),
                (
                    "token_id".to_owned(),
                    "monitorflow@pve!monitorflow".to_owned()
                ),
            ])
        );
        // The token is the person's to give, never prefilled.
        assert_eq!(check.asks, ["token"]);
        assert!(r[0].checks[..2].iter().all(|c| c.asks.is_empty()));
        let template = monitorflow_apps::templates::of("proxmox").unwrap();
        assert_eq!(check.alerts.len(), template.alerts.len());
        // The note says how to make the token; only that rule has one.
        let note = r[0].note.as_ref().unwrap();
        assert!(note.en.contains("PVEAuditor") && note.fr.contains("PVEAuditor"));
        assert_eq!(r[1].note, None);

        // A Proxmox check the server has, here left to its defaults,
        // covers it; the service and port are proposed still.
        let mut covered = Covered::default();
        covered.add("proxmox", |_| None);
        let r = linux(&node, &covered);
        assert_eq!(r[0].checks.len(), 2);
        assert!(r[0].checks.iter().all(|c| c.kind != "proxmox"));
        // So does one on localhost; one of another node does not, nor a
        // check of another kind.
        let mut covered = Covered::default();
        covered.add("proxmox", |k| (k == "host").then(|| "localhost".into()));
        assert_eq!(linux(&node, &covered)[0].checks.len(), 2);
        let mut covered = Covered::default();
        covered.add("proxmox", |k| (k == "host").then(|| "192.0.2.10".into()));
        covered.add("http", |_| None);
        assert_eq!(linux(&node, &covered)[0].checks.len(), 3);
    }

    #[test]
    fn network_shares_recommend_their_file_server() {
        let mut discovered = found(&[], &[]);
        discovered.mounts = vec![
            Mount {
                path: "/".into(),
                fs_type: "ext4".into(),
                source_host: String::new(),
            },
            Mount {
                path: "/mnt/backup".into(),
                fs_type: "nfs4".into(),
                source_host: "nas.example.com".into(),
            },
            Mount {
                path: "/mnt/files".into(),
                fs_type: "cifs".into(),
                source_host: "files.example.com".into(),
            },
        ];
        let r = linux(&discovered, &Covered::default());
        assert_eq!(keys(&r), ["share:/mnt/backup", "share:/mnt/files"]);
        assert_eq!(r[0].title, "/mnt/backup is a share on nas.example.com");
        assert_eq!(r[0].checks, [port(2049, "nas.example.com")]);
        assert_eq!(r[1].checks, [port(445, "files.example.com")]);
    }

    /// What a Windows agent reports on a server running IIS, the default
    /// instance of SQL Server and a named one, and Active Directory.
    fn windows_server() -> Discovered {
        let mut discovered = found(&[], &[(80, true), (1433, true), (389, true), (53, true)]);
        discovered.windows_services = [
            "W3SVC",
            "MSSQLSERVER",
            "MSSQL$SQLEXPRESS",
            "NTDS",
            "DNS",
            "Dnscache",
        ]
        .iter()
        .map(|name| WindowsService {
            name: (*name).to_owned(),
            display_name: String::new(),
        })
        .collect();
        discovered.mounts = vec![Mount {
            path: "Z:\\".into(),
            fs_type: "smb".into(),
            source_host: "nas.example.com".into(),
        }];
        discovered
    }

    fn windows_service(name: &str) -> Proposed {
        proposed(Proposal {
            kind: "windows_service".into(),
            params: BTreeMap::from([("services".to_owned(), name.to_owned())]),
            interval_s: None,
            alerts: vec![rules::down_alert("active")],
            asks: Vec::new(),
        })
    }

    #[test]
    fn windows_services_recommend_their_checks() {
        let r = recommend(&windows_server(), System::Windows, &Covered::default());
        assert_eq!(
            keys(&r),
            [
                "active-directory",
                "dns",
                "iis",
                "mssql-instances",
                "mssql-windows",
                "share:Z:\\"
            ]
        );
        let iis = &r[2];
        assert_eq!(iis.title, "IIS is running");
        assert_eq!(iis.evidence, ["W3SVC is running", "port 80 is listening"]);
        assert_eq!(iis.checks[0], windows_service("W3SVC"));
        assert_eq!(iis.checks[1], port(80, "127.0.0.1"));
        assert_eq!(iis.checks[2].kind, "http");
        assert_eq!(r[3].checks, [windows_service("MSSQL$SQLEXPRESS")]);
        assert_eq!(r[4].checks[2].params["auth"], "windows");
        // SQL Server's own check comes with its kind's alerts.
        assert!(!r[4].checks[2].alerts.is_empty());
        assert_eq!(r[5].checks, [port(445, "nas.example.com")]);
        // Linux rules do not read Windows services: only ports and the
        // share make recommendations there.
        assert!(
            recommend(&windows_server(), System::Linux, &Covered::default())
                .iter()
                .all(|r| !r.title.ends_with("is running"))
        );
    }

    #[test]
    fn windows_services_the_server_checks_are_left_out() {
        let mut covered = Covered::default();
        covered.add("windows_service", |k| {
            (k == "services").then(|| "w3svc, Dns".to_owned())
        });
        let r = recommend(&windows_server(), System::Windows, &covered);
        let iis = r.iter().find(|r| r.key == "iis").unwrap();
        assert!(!iis.checks.contains(&windows_service("W3SVC")));
        let dns = r.iter().find(|r| r.key == "dns").unwrap();
        assert_eq!(dns.checks, [port(53, "127.0.0.1")]);
    }

    #[test]
    fn checks_without_alerts_of_their_own_get_their_kinds() {
        let p = proposed(Proposal {
            kind: "redis".into(),
            params: BTreeMap::new(),
            interval_s: Some(60),
            alerts: Vec::new(),
            asks: vec!["password".into()],
        });
        assert_eq!(p.asks, ["password"]);
        assert_eq!(p.interval_ms, Some(60_000));
        let template = monitorflow_apps::templates::of("redis").unwrap();
        assert_eq!(p.alerts.len(), template.alerts.len());
        assert_eq!(p.alerts[0].metric, template.alerts[0].suffix);
    }

    /// Every check a rule proposes in its examples is one the API takes.
    #[test]
    fn every_proposed_check_is_valid() {
        for rule in rules::rules() {
            for example in &rule.examples {
                let Some(finding) = rule.detect_in(&example.facts(rule), &BTreeSet::new()) else {
                    continue;
                };
                for mut check in finding.proposals().into_iter().map(proposed) {
                    // What it asks, as a person gives it.
                    for asked in &check.asks {
                        check.params.insert(asked.clone(), "example-secret".into());
                    }
                    let request = crate::api::sensors::EntryRequest {
                        kind: check.kind.clone(),
                        name: None,
                        instance: String::new(),
                        interval_ms: check.interval_ms.unwrap_or(60_000),
                        timeout_ms: None,
                        params: check
                            .params
                            .iter()
                            .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                            .collect(),
                        enabled: true,
                        probe: None,
                        default_alerts: false,
                    };
                    if let Err(error) = crate::api::sensors::validate_entry(request) {
                        panic!("rules/{}.toml proposes {check:?}: {error}", rule.key);
                    }
                }
            }
        }
    }
}
