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
    /// What the agent saw: "postgresql@16-main.service is running".
    pub evidence: Vec<String>,
    pub checks: Vec<Proposed>,
    /// A step a person takes by hand, from the rule: making the token a
    /// Proxmox VE check needs. Null when there is none.
    pub note: Option<RecommendationNote>,
}

/// A rule's note in each language of the interface.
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
    /// Kinds of the other checks, like `proxmox`.
    pub kinds: BTreeSet<String>,
}

const LOCAL_HOSTS: &[&str] = &["127.0.0.1", "localhost", "::1", "[::1]"];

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
                let host = param("host").unwrap_or_else(|| "127.0.0.1".into());
                let host = if LOCAL_HOSTS.contains(&host.as_str()) {
                    "127.0.0.1".into()
                } else {
                    host
                };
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
            other => {
                self.kinds.insert(other.to_owned());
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
            // An application check of the same kind, wherever it runs:
            // its host and port may be left to their defaults, and one
            // check per server is what a rule proposes.
            kind => monitorflow_apps::templates::of(kind).is_some() && self.kinds.contains(kind),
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
    let facts = Facts {
        system,
        units: &found.services,
        windows_services: &windows_services,
        ports: &ports,
    };
    let mut out = Vec::new();
    for finding in rules::find(rules::rules(), &facts) {
        let checks: Vec<Proposed> = finding
            .proposals()
            .into_iter()
            .map(proposed)
            .filter(|c| !covered.has(c))
            .collect();
        if checks.is_empty() {
            continue;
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
        let state = if finding.running() {
            "running"
        } else {
            "listening"
        };
        out.push(Recommendation {
            key: finding.rule.key.clone(),
            title: format!("{} is {state}", finding.rule.name.en),
            evidence,
            checks,
            note: finding.rule.note.as_ref().map(|n| RecommendationNote {
                en: n.en.clone(),
                fr: n.fr.clone(),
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
    use crate::discovery::{Mount, Port, WindowsService};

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
        })
    }

    #[test]
    fn a_running_service_and_its_port_make_one_recommendation() {
        let r = linux(
            &found(
                &["postgresql@16-main.service", "cron.service"],
                &[(5432, true), (22, true)],
            ),
            &Covered::default(),
        );
        assert_eq!(keys(&r), ["postgresql", "ssh"]);
        assert_eq!(r[0].title, "PostgreSQL is running");
        assert_eq!(
            r[0].evidence,
            [
                "postgresql@16-main.service is running",
                "port 5432 is listening"
            ]
        );
        assert_eq!(
            r[0].checks,
            [
                service("postgresql@16-main.service"),
                port(5432, "127.0.0.1")
            ]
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
            r[0].checks,
            [service("apache2.service"), port(80, "127.0.0.1")]
        );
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
            "port" => Some("6379".into()),
            "host" => Some("localhost".into()),
            _ => None,
        });
        let r = linux(
            &found(
                &["nginx.service", "redis-server.service"],
                &[(6379, true), (80, true)],
            ),
            &covered,
        );
        // nginx keeps its port; Redis has nothing left.
        assert_eq!(keys(&r), ["nginx"]);
        assert_eq!(r[0].checks, [port(80, "127.0.0.1")]);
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
        // Another kind without a template covers nothing.
        let mut covered = Covered::default();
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
        });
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
                let facts = Facts {
                    system: example.system.unwrap_or(rule.systems[0]),
                    units: &example.units,
                    windows_services: &example.windows_services,
                    ports: &example.ports,
                };
                let Some(finding) = rule.detect_in(&facts, &BTreeSet::new()) else {
                    continue;
                };
                for check in finding.proposals().into_iter().map(proposed) {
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
