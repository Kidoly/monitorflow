//! Ready-made application checks (ADR-0183): PostgreSQL, MySQL and
//! MariaDB, SQL Server, Redis, Java virtual machines through Jolokia,
//! Docker, Kubernetes and Proxmox VE (ADR-0233), as kinds of check with
//! their metrics and default alerts ([`templates`]) instead of scripts;
//! and backup jobs (ADR-0242), restic, borg, Proxmox Backup Server,
//! Windows Server Backup, Veeam Backup & Replication and Veeam Agent for
//! Linux first, which share one job model ([`backup`]).
//!
//! `postgresql`, `mysql`, `mssql`, `redis`, `jmx`, `proxmox` and `veeam` connect over the network, so the
//! server's agent runs them against `127.0.0.1` (within its
//! `sensors.port_targets`, ADR-0111) and a probe, the central server or a
//! relay (ADR-0148), against the server's or device's address. `docker`
//! reads the Docker Engine API on the local socket: agents only, on Linux.
//! `kubernetes` reads a cluster's API with a service account's token:
//! probes only. `restic` and `borg` run the program installed on the
//! server: agents only, on Linux. `pbs` reads a Proxmox Backup Server's
//! API with a read-only token: probes only. `windows_backup` runs a
//! script built into the agent: agents only, on Windows. `veeam_agent`
//! runs `veeamconfig`: agents only, on Linux.
//!
//! Every kind reports `up`: 1 when the application answered and the login
//! worked, 0 with labels `reason` (`connect`, `timeout`, `tls`, `login`,
//! `permission`, `protocol`) and `error`, so a stopped database alerts
//! like a failed check. The password ([`SECRET_PARAM`]), a Kubernetes
//! cluster's token and CA, or a Proxmox token's secret
//! ([`secret_params`]), is kept sealed by the server and
//! given only to whoever runs the check; it is never in a sample, a label
//! or a log line.

pub mod backup;
pub mod borg;
mod central;
pub mod docker;
pub mod jmx;
pub mod kubernetes;
pub mod mssql;
pub mod mysql;
mod params;
pub mod pbs;
pub mod postgresql;
pub mod proxmox;
mod rates;
pub mod redis;
mod resp;
pub mod restic;
mod tds;
pub mod templates;
// Docker's socket exists on Unix only; Windows reports the check unsupported.
#[cfg(unix)]
mod unix_http;
pub mod veeam;
pub mod veeam_agent;
pub mod windows_backup;

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::Arc;
use std::time::Duration;

use monitorflow_sensors::port::{parse_host, Host, PortTargets};
use monitorflow_sensors::{BuildError, Sample, Sensor};

pub use params::Params;

/// PostgreSQL, from 10 on.
pub const POSTGRESQL: &str = "postgresql";
/// MySQL from 5.7 and MariaDB from 10.3.
pub const MYSQL: &str = "mysql";
/// SQL Server from 2012, and Azure SQL Managed Instance.
pub const MSSQL: &str = "mssql";
/// Redis from 5, and servers that speak its protocol (Valkey, KeyDB).
pub const REDIS: &str = "redis";
/// A Java virtual machine, read through Jolokia's HTTP bridge to JMX.
pub const JMX: &str = "jmx";
/// The containers of the local Docker or Podman engine.
pub const DOCKER: &str = "docker";
/// A Kubernetes cluster, through its API.
pub const KUBERNETES: &str = "kubernetes";
/// A Proxmox VE node or cluster, through its API (ADR-0233).
pub const PROXMOX: &str = "proxmox";
/// The backup jobs of a restic repository (ADR-0242).
pub const RESTIC: &str = "restic";
/// A Borg repository, or one series of its archives, as a backup job
/// (ADR-0242).
pub const BORG: &str = "borg";
/// The backup jobs of a Proxmox Backup Server, through its API (ADR-0242).
pub const PBS: &str = "pbs";
/// The backup of Windows Server Backup, as a backup job (ADR-0242).
pub const WINDOWS_BACKUP: &str = "windows_backup";
/// The jobs of a Veeam Backup & Replication server, through its API
/// (ADR-0242).
pub const VEEAM: &str = "veeam";
/// The jobs of Veeam Agent for Linux, standalone (ADR-0242).
pub const VEEAM_AGENT: &str = "veeam_agent";
/// Every kind of this crate.
pub const KINDS: [&str; 14] = [
    POSTGRESQL,
    MYSQL,
    MSSQL,
    REDIS,
    JMX,
    DOCKER,
    KUBERNETES,
    PROXMOX,
    RESTIC,
    BORG,
    PBS,
    WINDOWS_BACKUP,
    VEEAM,
    VEEAM_AGENT,
];
/// The kinds a probe runs as well as an agent: those over the network.
pub const NETWORK_KINDS: [&str; 7] = [POSTGRESQL, MYSQL, MSSQL, REDIS, JMX, PROXMOX, VEEAM];
/// The kinds a probe runs: those over the network, and Kubernetes and
/// Proxmox Backup Server, which only a probe runs.
pub const PROBE_KINDS: [&str; 9] = [
    POSTGRESQL, MYSQL, MSSQL, REDIS, JMX, PROXMOX, VEEAM, KUBERNETES, PBS,
];
/// The parameter holding the password: sealed by the server, never stored
/// with the check's other parameters nor returned.
pub const SECRET_PARAM: &str = "password";

/// Time kept before the deadline to report `up 0` rather than be
/// cancelled with nothing, which could not alert.
const MARGIN: Duration = Duration::from_millis(300);
/// Longest `error` label.
const MAX_ERROR: usize = 200;

/// Whether `kind` is one of this crate's.
pub fn is_kind(kind: &str) -> bool {
    KINDS.contains(&kind)
}

/// The parameters of `kind` the server keeps sealed instead of storing
/// them with the others, the main one first: an update without it keeps
/// what is sealed.
pub fn secret_params(kind: &str) -> &'static [&'static str] {
    match kind {
        KUBERNETES => &[kubernetes::TOKEN_PARAM, kubernetes::CA_PARAM],
        PROXMOX => &[proxmox::TOKEN_PARAM],
        RESTIC => &[SECRET_PARAM, restic::STORAGE_KEY_PARAM],
        BORG => &[SECRET_PARAM],
        PBS => &[pbs::TOKEN_PARAM],
        k if NETWORK_KINDS.contains(&k) => &[SECRET_PARAM],
        _ => &[],
    }
}

/// Whether checks of `kind` take a password or a token.
pub fn takes_secret(kind: &str) -> bool {
    !secret_params(kind).is_empty()
}

/// The one text the server seals from the secret parameters `given` of
/// `kind`: the password or token itself (a Proxmox token's secret), or,
/// for a kind with several (a Kubernetes cluster's token and CA, a
/// repository's password and storage key), a JSON object of them.
pub fn seal_form(kind: &str, given: &BTreeMap<String, String>) -> String {
    let names = secret_params(kind);
    if names.len() > 1 {
        let fields: serde_json::Map<String, serde_json::Value> = names
            .iter()
            .map(|name| {
                (
                    (*name).to_owned(),
                    given.get(*name).cloned().unwrap_or_default().into(),
                )
            })
            .collect();
        return serde_json::Value::Object(fields).to_string();
    }
    let main = names.first().copied().unwrap_or(SECRET_PARAM);
    given.get(main).cloned().unwrap_or_default()
}

/// Puts what [`seal_form`] made back as the parameters the check reads.
pub fn open_into(kind: &str, sealed: &str, params: &mut BTreeMap<String, String>) {
    let names = secret_params(kind);
    if names.len() <= 1 {
        let main = names.first().copied().unwrap_or(SECRET_PARAM);
        params.insert(main.into(), sealed.to_owned());
        return;
    }
    let value: serde_json::Value = serde_json::from_str(sealed).unwrap_or_default();
    for name in names {
        if let Some(text) = value[*name].as_str().filter(|t| !t.is_empty()) {
            params.insert((*name).into(), text.to_owned());
        }
    }
}

/// The parameters that say where a kept secret goes: an update that
/// changes one of them must give the secret again, so a kept password
/// never follows a check to a new address or repository.
pub fn destination_params(kind: &str) -> &'static [&'static str] {
    match kind {
        RESTIC => &[restic::REPOSITORY_PARAM],
        BORG => &[borg::REPOSITORY_PARAM],
        _ => &["host", "port"],
    }
}

/// Who builds the check, and within which limits.
#[derive(Debug, Clone, Copy)]
pub enum Place<'a> {
    /// A server's agent, with its `sensors.port_targets` when set.
    Agent(Option<&'a PortTargets>),
    /// A relay.
    Relay,
    /// The central server, which serves every customer: it never connects
    /// to a link-local address, as website checks do not (ADR-0150).
    Central,
    /// The server checking a row before it stores it.
    Check,
}

/// Checks `params` and builds the check of `kind`.
pub fn build(
    kind: &str,
    params: &BTreeMap<String, String>,
    place: Place<'_>,
) -> Result<Arc<dyn Sensor>, BuildError> {
    let Some(kind) = KINDS.iter().copied().find(|k| *k == kind) else {
        return Err(BuildError::UnknownKind(kind.to_owned()));
    };
    let mut p = Params::new(kind, params);
    let sensor: Arc<dyn Sensor> = match kind {
        POSTGRESQL => Arc::new(postgresql::Postgresql::from_params(&mut p, place)?),
        MYSQL => Arc::new(mysql::Mysql::from_params(&mut p, place)?),
        MSSQL => Arc::new(mssql::Mssql::from_params(&mut p, place)?),
        REDIS => Arc::new(redis::Redis::from_params(&mut p, place)?),
        JMX => Arc::new(jmx::Jmx::from_params(&mut p, place)?),
        KUBERNETES => Arc::new(kubernetes::Kubernetes::from_params(&mut p, place)?),
        PROXMOX => Arc::new(proxmox::Proxmox::from_params(&mut p, place)?),
        RESTIC => Arc::new(restic::Restic::from_params(&mut p, place)?),
        BORG => Arc::new(borg::Borg::from_params(&mut p, place)?),
        PBS => Arc::new(pbs::Pbs::from_params(&mut p, place)?),
        WINDOWS_BACKUP => Arc::new(windows_backup::WindowsBackup::from_params(&mut p, place)?),
        VEEAM => Arc::new(veeam::Veeam::from_params(&mut p, place)?),
        VEEAM_AGENT => Arc::new(veeam_agent::VeeamAgent::from_params(&mut p, place)?),
        _ => Arc::new(docker::Docker::from_params(&mut p, place)?),
    };
    p.finish()?;
    Ok(sensor)
}

/// How a connection is encrypted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tls {
    /// Plain text.
    Off,
    /// Encrypted when the server offers it, its certificate not verified:
    /// what PostgreSQL's and MySQL's own clients do by default.
    Prefer,
    /// Encrypted, the certificate verified against the machine's roots and
    /// the host name.
    Verify,
    /// SQL Server only: TDS 8.0's strict encryption, TLS before anything
    /// else, verified as `Verify` is.
    Strict,
}

impl Tls {
    fn parse(p: &mut Params<'_>, default: Self) -> Result<Self, BuildError> {
        match p.get("tls") {
            None => Ok(default),
            Some("off") => Ok(Self::Off),
            Some("prefer") => Ok(Self::Prefer),
            Some("verify") => Ok(Self::Verify),
            Some("strict") if p.kind() == MSSQL => Ok(Self::Strict),
            Some(_) if p.kind() == MSSQL => {
                Err(p.bad("tls", "must be `off`, `prefer`, `verify` or `strict`"))
            }
            Some(_) => Err(p.bad("tls", "must be `off`, `prefer` or `verify`")),
        }
    }
}

/// Where and as whom a network check connects.
#[derive(Clone, PartialEq, Eq)]
pub struct Target {
    /// As given, without brackets around an IPv6 address.
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub password: Option<String>,
    pub tls: Tls,
    /// Built for the central server: a name is resolved at every
    /// connection and may not lead to a link-local address.
    central: bool,
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Target")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "set"))
            .field("tls", &self.tls)
            .finish()
    }
}

/// Longest user name or password.
const MAX_CREDENTIAL: usize = 256;

impl Target {
    /// Reads `host`, `port`, `user`, `password` and `tls`, and checks the
    /// address against `place`'s limits.
    fn parse(
        p: &mut Params<'_>,
        place: Place<'_>,
        default_port: u16,
        default_user: Option<&str>,
        default_tls: Tls,
    ) -> Result<Self, BuildError> {
        let raw = p.get("host").unwrap_or("127.0.0.1");
        let host = parse_host(raw).map_err(|reason| p.bad("host", reason))?;
        let port = match p.get("port") {
            None => default_port,
            Some(port) => port
                .parse::<u16>()
                .ok()
                .filter(|p| *p > 0)
                .ok_or_else(|| p.bad("port", "must be between 1 and 65535"))?,
        };
        let user = match p.get("user") {
            Some("") | None => default_user.map(str::to_owned),
            Some(user) => Some(user.to_owned()),
        };
        if user
            .as_deref()
            .is_some_and(|u| u.len() > MAX_CREDENTIAL || u.chars().any(char::is_control))
        {
            return Err(p.bad(
                "user",
                "must be at most 256 bytes without control characters",
            ));
        }
        let password = p.get_raw(SECRET_PARAM).filter(|s| !s.is_empty());
        if password.is_some_and(|s| s.len() > MAX_CREDENTIAL || s.contains(['\r', '\n', '\0'])) {
            return Err(p.bad(
                SECRET_PARAM,
                "must be at most 256 bytes without line breaks",
            ));
        }
        let tls = Tls::parse(p, default_tls)?;
        // Over `prefer` the password stays protected (PostgreSQL's SCRAM,
        // MySQL's `caching_sha2_password`, TDS never in clear: ADR-0183);
        // without TLS, outside this machine, it would cross the network
        // readable or barely obfuscated. Redis speaks no TLS here, so its
        // `AUTH` is what it is, and Jolokia has its own rule.
        if password.is_some()
            && tls == Tls::Off
            && !matches!(p.kind(), REDIS | JMX)
            && !matches!(&host, Host::Name(name) if loopback(name))
            && !matches!(&host, Host::Ip(ip) if ip.is_loopback())
        {
            return Err(p.bad(
                SECRET_PARAM,
                "is sent encrypted only (`tls` `prefer` or `verify`), or to this machine's loopback",
            ));
        }
        check_place(p, place, &host, port)?;
        let host = match host {
            Host::Ip(ip) => ip.to_string(),
            Host::Name(name) => name,
        };
        Ok(Self {
            host,
            port,
            user,
            password: password.map(str::to_owned),
            tls,
            central: matches!(place, Place::Central),
        })
    }

    /// For the central server, a name must not resolve to a link-local
    /// address. Called before a client that resolves the name itself
    /// connects: the client's own lookup is a second one, which a hostile
    /// DNS could answer differently; [`Self::connect_tcp`] and the HTTP
    /// clients connect to the checked addresses instead.
    async fn guard(&self) -> Result<(), Failure> {
        if self.central && self.host.parse::<IpAddr>().is_err() {
            central::lookup(&self.host, self.port).await?;
        }
        Ok(())
    }

    /// A TCP connection to the target; from the central server, to the
    /// addresses checked as not link-local.
    async fn connect_tcp(&self) -> Result<tokio::net::TcpStream, Failure> {
        let connected = if self.central && self.host.parse::<IpAddr>().is_err() {
            let found = central::lookup(&self.host, self.port).await?;
            tokio::net::TcpStream::connect(found.as_slice()).await
        } else {
            tokio::net::TcpStream::connect((self.host.as_str(), self.port)).await
        };
        connected.map_err(|e| Failure::new(Reason::Connect, e.to_string()))
    }

    /// `text` without the password, should an error ever quote it.
    fn scrub(&self, text: &str) -> String {
        match &self.password {
            Some(password) if password.len() >= 3 => text.replace(password.as_str(), "***"),
            _ => text.to_owned(),
        }
    }
}

/// Refuses an address `place` may not reach: outside an agent's
/// `sensors.port_targets`, or link-local from the central server.
fn check_place(p: &Params<'_>, place: Place<'_>, host: &Host, port: u16) -> Result<(), BuildError> {
    match place {
        Place::Agent(Some(targets)) => {
            if targets.is_empty() {
                return Err(
                    p.refused("this agent connects nowhere: its sensors.port_targets is empty")
                );
            }
            let allowed = match host {
                Host::Ip(ip) => targets.allows_ip(*ip, port),
                Host::Name(name) => targets.allows_name(name, port),
            };
            if !allowed {
                return Err(p.refused(format!(
                    "{} is not in this agent's sensors.port_targets",
                    monitorflow_sensors::port::target(host, port)
                )));
            }
            Ok(())
        }
        Place::Central => match host {
            Host::Ip(ip) if link_local(*ip) => {
                Err(p.refused("the central server does not connect to link-local addresses"))
            }
            _ => Ok(()),
        },
        Place::Agent(None) | Place::Relay | Place::Check => Ok(()),
    }
}

/// Link-local addresses (169.254.0.0/16, fe80::/10, also inside IPv6) and
/// the IPv6 instance metadata address of AWS, `fd00:ec2::254`: what
/// website checks refuse as well (`monitorflow-webcheck`'s `is_link_local`).
fn link_local(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.is_link_local(),
        IpAddr::V6(ip) => {
            (ip.segments()[0] & 0xffc0) == 0xfe80
                || ip == Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254)
        }
    }
}

/// Whether `host` is this machine's loopback.
fn loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Why a collection did not reach the application, as `up`'s `reason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Connect,
    Timeout,
    Tls,
    Login,
    Permission,
    Protocol,
    /// The program or module that reads the application is not on the
    /// host (ADR-0242).
    NotInstalled,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connect => "connect",
            Self::Timeout => "timeout",
            Self::Tls => "tls",
            Self::Login => "login",
            Self::Permission => "permission",
            Self::Protocol => "protocol",
            Self::NotInstalled => "not_installed",
        }
    }
}

/// A failure to collect, with what to say about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub reason: Reason,
    pub error: String,
}

impl Failure {
    pub fn new(reason: Reason, error: impl Into<String>) -> Self {
        Self {
            reason,
            error: error.into(),
        }
    }
}

/// `up 0` with the failure's reason and error, the password scrubbed.
fn down(target: Option<&Target>, failure: &Failure) -> Sample {
    let error = target.map_or_else(|| failure.error.clone(), |t| t.scrub(&failure.error));
    Sample::metric("up", 0.0)
        .with_label("reason", failure.reason.as_str())
        .with_label("error", label(&error, MAX_ERROR))
}

/// `text` without control characters, cut to `max` bytes on a character
/// boundary.
pub(crate) fn label(text: &str, max: usize) -> String {
    let mut out = String::new();
    for c in text.chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    out
}

/// Runs `work` until `deadline` less [`MARGIN`]; a timeout is a failure.
async fn within<T>(
    deadline: tokio::time::Instant,
    work: impl std::future::Future<Output = Result<T, Failure>>,
) -> Result<T, Failure> {
    let cutoff = deadline
        .checked_sub(MARGIN)
        .unwrap_or_else(tokio::time::Instant::now);
    match tokio::time::timeout_at(cutoff, work).await {
        Ok(result) => result,
        Err(_) => Err(Failure::new(
            Reason::Timeout,
            "no answer before the check's timeout",
        )),
    }
}

/// The roots the machine trusts, for `tls` `verify` where the client is
/// this crate's: the system's, or Mozilla's when the system has none (a
/// minimal container). Loaded once per process.
fn roots() -> Arc<rustls::RootCertStore> {
    monitorflow_common::tls::trust::roots()
}

/// A sample of `metric` at `value`, finite values only.
fn gauge(metric: &str, value: f64) -> Option<Sample> {
    value.is_finite().then(|| Sample::metric(metric, value))
}

/// `part / whole`, when `whole` is positive.
fn ratio(part: f64, whole: f64) -> Option<f64> {
    (whole > 0.0 && part.is_finite()).then(|| (part / whole).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests;
