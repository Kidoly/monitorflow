//! Links between the checks of a server that fail for the same cause
//! (ADR-0249): which ones are sure, from its checks and what its agent last
//! saw running, and keeping `dependencies` up to date with them.
//!
//! [`links`] decides without a database; [`refresh`] runs it for a server
//! after each discovery report and when recommendations are accepted.

use std::collections::{BTreeMap, HashSet};

use monitorflow_discovery_rules::{self as rules, System};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::{graph, store, CheckRef, LinkReason, Node};
use crate::api::audit;
use crate::discovery::{self, Discovered, MAX_PORTS, MAX_SERVICES};
use crate::notify::silence::check_covers;
use crate::recommend::local;
use crate::sensor_config::{SensorConfigStore, Spec};

/// Services that listen in front of others, on ports their rules may not
/// name: while one runs, who listens on such a port is not sure.
const FRONTS: &[&str] = &[
    "haproxy",
    "varnish",
    "traefik",
    "envoy",
    "hitch",
    "pound",
    "lighttpd",
    "stunnel4",
    "stunnel",
    "squid",
    "pgbouncer",
    "pgpool2",
    "pgpool",
    "proxysql",
    "mysqlrouter",
    "mysql-router",
    "maxscale",
];

/// A link that may be, `child` behind `parent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// The child check, every instance of it.
    pub child: String,
    pub parent: CheckRef,
    pub reason: LinkReason,
    pub proof: Proof,
}

/// What is known of a [`Candidate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proof {
    /// Set it.
    Sure,
    /// Keep it when it is set, as when the service is stopped.
    Unknown,
    /// Remove it.
    Wrong,
}

/// The TCP port of this machine `spec` connects to, if it does.
fn local_port(spec: &Spec) -> Option<u16> {
    let param = |name: &str| {
        spec.params
            .get(name)
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
    };
    let loopback = |host: &str| local(host.to_owned()) == "127.0.0.1";
    match spec.kind.as_str() {
        "port" => (param("protocol") != Some("udp") && loopback(param("host").unwrap_or("")))
            .then(|| param("port")?.parse().ok())?,
        "http" => {
            let url = reqwest::Url::parse(param("url")?).ok()?;
            loopback(url.host_str()?).then(|| url.port_or_known_default())?
        }
        kind => {
            let template = monitorflow_apps::templates::of(kind)?;
            let known = |name: &str| template.params.iter().find(|p| p.name == name);
            // A named instance listens where its browser says.
            if param("instance").is_some() {
                return None;
            }
            let value = |name: &str| param(name).or(known(name)?.default);
            let host = value("host")?;
            (loopback(host)).then(|| value("port")?.parse().ok())?
        }
    }
}

/// The services `spec` watches, with the system they are of.
fn services(spec: &Spec) -> Option<(System, Vec<&str>)> {
    let (system, param) = match spec.kind.as_str() {
        "systemd" => (System::Linux, "units"),
        "windows_service" => (System::Windows, "services"),
        _ => return None,
    };
    let names = spec
        .params
        .get(param)?
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    Some((system, names))
}

fn same_service(system: System, a: &str, b: &str) -> bool {
    match system {
        System::Linux => {
            let stem = |s| str::strip_suffix(s, ".service").unwrap_or(s);
            stem(a) == stem(b)
        }
        System::Windows => a.eq_ignore_ascii_case(b),
    }
}

/// Whether `service` listens on `port`, from what its agent last saw.
fn listens(system: System, service: &str, port: u16, seen: Option<&Discovered>) -> Proof {
    let Some(seen) = seen else {
        return Proof::Unknown;
    };
    // A closed port contradicts nothing: the service may be stopped.
    if !seen.ports.iter().any(|p| p.port == port && p.local) {
        return Proof::Unknown;
    }
    let running: Vec<&str> = match system {
        System::Linux => seen.services.iter().map(String::as_str).collect(),
        System::Windows => seen
            .windows_services
            .iter()
            .map(|s| s.name.as_str())
            .collect(),
    };
    // Cut short: what it leaves out may matter.
    if running.len() >= MAX_SERVICES || seen.ports.len() >= MAX_PORTS {
        return Proof::Unknown;
    }
    let rival = |other: &&&str| {
        let front = FRONTS.iter().any(|f| same_service(system, other, f));
        front || rules::may_listen(rules::rules(), system, other, port)
    };
    let mut others = running
        .iter()
        .filter(|other| !same_service(system, other, service));
    if running.iter().any(|s| same_service(system, s, service)) && !others.any(|o| rival(&o)) {
        Proof::Sure
    } else {
        Proof::Wrong
    }
}

/// The links between `specs`, the checks a server's agent runs, with what
/// it last saw running.
pub fn links(specs: &[Spec], seen: Option<&Discovered>) -> Vec<Candidate> {
    // A check is named by its name alone: one name, one check.
    let mut named: BTreeMap<&str, Vec<&Spec>> = BTreeMap::new();
    for spec in specs {
        named.entry(&spec.name).or_default().push(spec);
    }
    let specs: Vec<&Spec> = named
        .into_values()
        .filter_map(|same| <[&Spec; 1]>::try_from(same).ok())
        .map(|[spec]| spec)
        .collect();
    // The first by name of each port.
    let mut ports: BTreeMap<u16, &str> = BTreeMap::new();
    for spec in specs.iter().filter(|s| s.kind == "port") {
        if let Some(port) = local_port(spec) {
            ports.entry(port).or_insert(&spec.name);
        }
    }
    let mut out = Vec::new();
    for child in &specs {
        let Some(port) = local_port(child) else {
            continue;
        };
        if let Some(name) = ports.get(&port).filter(|_| child.kind != "port") {
            out.push(Candidate {
                child: child.name.clone(),
                parent: CheckRef {
                    name: (*name).to_owned(),
                    instance: String::new(),
                },
                reason: LinkReason::SameAddress,
                proof: Proof::Sure,
            });
            continue;
        }
        for parent in &specs {
            let Some((system, watched)) = services(parent) else {
                continue;
            };
            for service in &watched {
                if !rules::may_listen(rules::rules(), system, service, port) {
                    continue;
                }
                out.push(Candidate {
                    child: child.name.clone(),
                    parent: CheckRef {
                        name: parent.name.clone(),
                        // As the check writes its samples.
                        instance: match watched[..] {
                            [_] => String::new(),
                            _ => (*service).to_owned(),
                        },
                    },
                    reason: LinkReason::SameService,
                    proof: listens(system, service, port, seen),
                });
            }
        }
    }
    out
}

/// A stored link: its row, child and parent.
type Row = (Uuid, String, String, String, String, String);

/// Sets the links of `server` that are sure and removes those that no
/// longer are, each audited. Never one that a person removed, that is a
/// dependency already, or that would close a loop.
pub async fn refresh(pool: &PgPool, server: Uuid) -> Result<(), sqlx::Error> {
    let peer: Option<String> = sqlx::query_scalar("SELECT peer_id FROM servers WHERE id = $1")
        .bind(server)
        .fetch_optional(pool)
        .await?;
    match peer {
        Some(peer) => refresh_peer(pool, &peer).await,
        None => Ok(()),
    }
}

/// [`refresh`] for the server of the agent `peer`.
pub async fn refresh_peer(pool: &PgPool, peer: &str) -> Result<(), sqlx::Error> {
    let server: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM servers WHERE peer_id = $1 AND kind <> 'device' AND revoked_at IS NULL",
    )
    .bind(peer)
    .fetch_optional(pool)
    .await?;
    let Some(server) = server else {
        return Ok(());
    };
    let specs = SensorConfigStore::new(pool.clone())
        .load(peer)
        .await?
        .map(|resolved| resolved.sensors)
        .unwrap_or_default();
    let seen = discovery::load(pool, server).await?.map(|(seen, _)| seen);
    let mut wanted = links(&specs, seen.as_ref());

    // A rule waits for the incident of that very check (ADR-0189).
    let awaited: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT r.metric FROM automation_rules r
         JOIN servers s ON s.id = $1
         JOIN sites st ON st.id = s.site_id
         WHERE r.enabled AND r.metric IS NOT NULL
           AND r.event IN ('incident_opened', 'check_failed')
           AND ((r.customer_id IS NULL AND r.site_id IS NULL)
                OR r.customer_id = st.customer_id OR r.site_id = s.site_id)
           AND (r.tag_id IS NULL
                OR EXISTS (SELECT 1 FROM server_tags g
                           WHERE g.tag_id = r.tag_id AND g.server_id = s.id))",
    )
    .bind(server)
    .fetch_all(pool)
    .await?;
    let names: Vec<String> = specs.iter().map(|s| s.name.clone()).collect();
    wanted.retain(|link| {
        let child = CheckRef {
            name: link.child.clone(),
            instance: String::new(),
        };
        !awaited.iter().any(|m| check_covers(&child, &names, m, ""))
    });

    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, check_name, check_instance, parent_check_name, parent_check_instance, reason
         FROM dependencies WHERE server_id = $1 AND reason IS NOT NULL",
    )
    .bind(server)
    .fetch_all(pool)
    .await?;
    let is = |link: &Candidate, (_, child, instance, parent, parent_instance, reason): &Row| {
        link.child == *child
            && instance.is_empty()
            && link.parent.name == *parent
            && link.parent.instance == *parent_instance
            && link.reason.as_str() == reason
    };
    let gone: Vec<&Row> = rows
        .iter()
        .filter(|row| {
            !wanted
                .iter()
                .any(|link| link.proof != Proof::Wrong && is(link, row))
        })
        .collect();
    let mut new: Vec<&Candidate> = wanted
        .iter()
        .filter(|link| link.proof == Proof::Sure && !rows.iter().any(|row| is(link, row)))
        .collect();
    if !new.is_empty() {
        let refused: HashSet<(String, String, String)> = sqlx::query_as(
            "SELECT check_name, parent_check_name, parent_check_instance
             FROM dependency_refusals WHERE server_id = $1 AND check_instance = ''",
        )
        .bind(server)
        .fetch_all(pool)
        .await?
        .into_iter()
        .collect();
        new.retain(|link| {
            let CheckRef { name, instance } = link.parent.clone();
            !refused.contains(&(link.child.clone(), name, instance))
        });
    }
    if gone.is_empty() && new.is_empty() {
        return Ok(());
    }

    let mut tx = pool.begin().await?;
    let mut changes = Vec::new();
    for (id, child, _, parent, instance, reason) in gone {
        let removed = sqlx::query("DELETE FROM dependencies WHERE id = $1 AND reason IS NOT NULL")
            .bind(id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if removed > 0 {
            changes.push((
                "dependency.remove",
                *id,
                details(server, child, parent, instance, reason),
            ));
        }
    }
    let mut edges = match new[..] {
        [] => Vec::new(),
        _ => store::edges(&mut tx).await?,
    };
    for link in new {
        let child = CheckRef {
            name: link.child.clone(),
            instance: String::new(),
        };
        let ends = (
            Node::check(server, &child),
            Node::check(server, &link.parent),
        );
        if graph::cycle(&edges, std::slice::from_ref(&ends)).is_some() {
            continue;
        }
        // A person may have set the same meanwhile: theirs stays.
        let id: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO dependencies (server_id, check_name, parent_server_id,
                                       parent_check_name, parent_check_instance, reason)
             VALUES ($1, $2, $1, $3, $4, $5) ON CONFLICT DO NOTHING RETURNING id",
        )
        .bind(server)
        .bind(&link.child)
        .bind(&link.parent.name)
        .bind(&link.parent.instance)
        .bind(link.reason.as_str())
        .fetch_optional(&mut *tx)
        .await?;
        let Some(id) = id else {
            continue;
        };
        changes.push((
            "dependency.create",
            id,
            details(
                server,
                &link.child,
                &link.parent.name,
                &link.parent.instance,
                link.reason.as_str(),
            ),
        ));
        edges.push(super::Edge {
            id: Some(id),
            child: ends.0,
            parent: ends.1,
            link: None,
        });
    }
    // The audit log last: writing it holds a lock others wait for.
    for (action, id, details) in changes {
        audit::record(
            &mut *tx,
            audit::Event {
                actor_kind: "system",
                actor_id: "discovery",
                action,
                target: Some(("dependency", &id.to_string())),
                details,
            },
        )
        .await?;
    }
    tx.commit().await
}

/// What the audit log keeps of a link, as of any dependency.
fn details(
    server: Uuid,
    child: &str,
    parent: &str,
    instance: &str,
    reason: &str,
) -> serde_json::Value {
    json!({
        "child": { "server_id": server, "check": { "name": child, "instance": "" } },
        "parent": { "server_id": server, "check": { "name": parent, "instance": instance } },
        "reason": reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::{Port, WindowsService};

    fn spec(kind: &str, name: &str, params: &[(&str, &str)]) -> Spec {
        Spec {
            name: name.into(),
            params: params
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            ..Spec::new(kind, 60_000)
        }
    }

    fn seen(services: &[&str], ports: &[u16]) -> Discovered {
        Discovered {
            services: services.iter().map(|s| (*s).to_owned()).collect(),
            ports: ports
                .iter()
                .map(|port| Port {
                    port: *port,
                    loopback_only: false,
                    local: true,
                })
                .collect(),
            ..Discovered::default()
        }
    }

    fn nginx() -> Vec<Spec> {
        vec![
            spec("systemd", "service_nginx", &[("units", "nginx.service")]),
            spec("port", "port_80", &[("host", "127.0.0.1"), ("port", "80")]),
            spec("http", "http", &[("url", "http://127.0.0.1/")]),
        ]
    }

    /// `child < parent` of each link with `proof`.
    fn with(specs: &[Spec], seen: Option<&Discovered>, proof: Proof) -> Vec<String> {
        links(specs, seen)
            .into_iter()
            .filter(|l| l.proof == proof)
            .map(|l| {
                let instance = match l.parent.instance.as_str() {
                    "" => String::new(),
                    unit => format!(" ({unit})"),
                };
                format!("{} < {}{instance}", l.child, l.parent.name)
            })
            .collect()
    }

    #[test]
    fn what_discovery_proposes_for_nginx_is_a_chain() {
        let running = seen(&["nginx.service", "ssh.service"], &[22, 80]);
        assert_eq!(
            with(&nginx(), Some(&running), Proof::Sure),
            ["http < port_80", "port_80 < service_nginx"]
        );
        // Without the port check, the site is behind the service itself.
        let mut checks = nginx();
        checks.remove(1);
        assert_eq!(
            with(&checks, Some(&running), Proof::Sure),
            ["http < service_nginx"]
        );
    }

    #[test]
    fn a_service_that_may_not_be_the_one_listening_is_not_linked() {
        // Stopped with its port closed: nothing is known.
        let stopped = seen(&["ssh.service"], &[22]);
        let port = ["port_80 < service_nginx"];
        assert_eq!(with(&nginx(), Some(&stopped), Proof::Unknown), port);
        assert_eq!(with(&nginx(), None, Proof::Unknown), port);
        for other in [
            // Stopped, and something else listens.
            &["ssh.service"][..],
            // Another web server, or a proxy in front.
            &["nginx.service", "apache2.service"],
            &["nginx.service", "haproxy.service"],
            &["nginx.service", "varnish.service"],
        ] {
            let seen = seen(other, &[80]);
            assert_eq!(with(&nginx(), Some(&seen), Proof::Wrong), port, "{other:?}");
            assert_eq!(
                with(&nginx(), Some(&seen), Proof::Sure),
                ["http < port_80"],
                "{other:?}"
            );
        }
        // A list cut short proves nothing.
        let many: Vec<String> = (0..MAX_SERVICES).map(|n| format!("s{n}.service")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(
            with(&nginx(), Some(&seen(&many, &[80])), Proof::Unknown),
            port
        );
    }

    #[test]
    fn only_checks_of_this_machine_are_linked() {
        let running = seen(
            &["nginx.service", "postgresql@16-main.service"],
            &[80, 5432],
        );
        let checks = [
            spec(
                "systemd",
                "web",
                &[("units", "nginx.service,php8.2-fpm.service")],
            ),
            spec("systemd", "db", &[("units", "postgresql@16-main.service")]),
            spec("port", "local", &[("host", "localhost"), ("port", "80")]),
            spec("port", "far", &[("host", "192.0.2.10"), ("port", "80")]),
            spec("port", "udp", &[("port", "80"), ("protocol", "udp")]),
            spec("port", "odd", &[("port", "8080")]),
            spec("http", "site", &[("url", "https://www.example.com/")]),
            spec("http", "own", &[("url", "http://[::1]:80/health")]),
            spec("postgresql", "postgresql", &[]),
            spec("postgresql", "other_db", &[("host", "db.example.com")]),
        ];
        assert_eq!(
            with(&checks, Some(&running), Proof::Sure),
            [
                "local < web (nginx.service)",
                "own < local",
                "postgresql < db",
            ]
        );
        assert!(with(&checks, Some(&running), Proof::Wrong).is_empty());
    }

    #[test]
    fn a_name_two_checks_share_is_not_linked() {
        let running = seen(&["nginx.service"], &[80]);
        let mut checks = nginx();
        checks.push(Spec {
            instance: "other".into(),
            ..spec("port", "port_80", &[("port", "8080")])
        });
        assert_eq!(
            with(&checks, Some(&running), Proof::Sure),
            ["http < service_nginx"]
        );
    }

    #[test]
    fn windows_services_are_linked_too() {
        let mut running = seen(&[], &[80]);
        running.windows_services = vec![WindowsService {
            name: "W3SVC".into(),
            display_name: "World Wide Web Publishing Service".into(),
        }];
        let checks = [
            spec("windows_service", "service_w3svc", &[("services", "w3svc")]),
            spec("port", "port_80", &[("port", "80")]),
        ];
        assert_eq!(
            with(&checks, Some(&running), Proof::Sure),
            ["port_80 < service_w3svc"]
        );
    }
}
