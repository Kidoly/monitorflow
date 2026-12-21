//! The UDP side of a probe: listens on the flow ports while it has
//! exporters, takes datagrams only from their addresses, and sends the
//! window's reports out. NetFlow v9 and IPFIX templates of an address
//! that is no longer an exporter are forgotten.
//!
//! The source address is the only authentication of a datagram, so every
//! format, sFlow included, is taken only from an exporter's own address.
//! The receiving tasks check it before they copy and queue a datagram, so
//! a flood from elsewhere costs the queue nothing. Names are resolved
//! apart from the loop that decodes, in parallel, and a name that fails
//! to resolve keeps its last addresses.
//!
//! The listeners exist only while there are exporters, so a relay that
//! receives no flows opens no port. Every port accepts every format: the
//! datagram's version says which it is.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use monitorflow_common::proto::v1::FlowReports;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{interval, timeout, MissedTickBehavior};

use crate::aggregate::Aggregator;
use crate::{decode, Templates, IPFIX_PORT, NETFLOW_PORT, SFLOW_PORT};

/// Datagrams waiting to be decoded; more are dropped and counted.
const QUEUE: usize = 8192;
/// Time between two resolutions of exporters' names, and two tries to
/// open a port that could not be.
const RESOLVE_EVERY: Duration = Duration::from_secs(600);
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);
/// Largest UDP payload.
const MAX_DATAGRAM: usize = 65_535;

/// Where and how a probe listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The address to listen on; `None`: every address, IPv6 and IPv4.
    pub bind: Option<IpAddr>,
    /// UDP ports, each taking every format.
    pub ports: Vec<u16>,
    /// The length of a window.
    pub window: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            bind: None,
            ports: vec![NETFLOW_PORT, SFLOW_PORT, IPFIX_PORT],
            window: Duration::from_secs(60),
        }
    }
}

/// A device whose flows are taken, and the addresses they come from: IP
/// addresses or DNS names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exporter {
    pub device: String,
    pub addresses: Vec<String>,
}

/// Counters since the start.
#[derive(Debug, Default)]
pub struct Stats {
    pub datagrams: AtomicU64,
    pub flows: AtomicU64,
    /// From an address that is no exporter.
    pub unknown: AtomicU64,
    pub malformed: AtomicU64,
    /// Datagrams dropped because the decoder was behind.
    pub overflow: AtomicU64,
    /// Reports dropped because the way up was full.
    pub reports_dropped: AtomicU64,
}

impl Stats {
    fn bump(counter: &AtomicU64, by: u64) {
        counter.fetch_add(by, Ordering::Relaxed);
    }
}

/// The addresses datagrams are taken from, shared with the receiving
/// tasks; the decoding loop owns the device each one stands for.
type Sources = Arc<RwLock<HashSet<IpAddr>>>;

/// The receiving tasks of the open ports, stopped when dropped.
struct Listeners(Vec<JoinHandle<()>>);

impl Drop for Listeners {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

/// Receives flows from `exporters` until it is closed, sending each
/// window's reports to `out`; a full `out` drops them, counted.
pub async fn run(
    settings: Settings,
    mut exporters: watch::Receiver<Vec<Exporter>>,
    out: mpsc::Sender<FlowReports>,
    stats: Arc<Stats>,
) {
    let (datagrams_tx, mut datagrams) = mpsc::channel::<(Vec<u8>, IpAddr)>(QUEUE);
    let mut aggregator = Aggregator::new(
        i64::try_from(settings.window.as_millis()).unwrap_or(60_000),
        now_ms(),
    );
    let mut templates = Templates::default();
    let mut known: HashMap<IpAddr, String> = HashMap::new();
    let sources = Sources::default();
    // The last addresses each name resolved to.
    let mut names: HashMap<String, Vec<IpAddr>> = HashMap::new();
    let mut resolving: Option<JoinHandle<Resolved>> = None;
    let mut listeners: Option<Listeners> = None;
    let mut flush = interval(Duration::from_secs(1));
    flush.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut again = interval(RESOLVE_EVERY);
    again.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut list = exporters.borrow_and_update().clone();
    let mut refresh = true;
    loop {
        if refresh {
            refresh = false;
            // A list that changed again makes the running one stale.
            if let Some(task) = resolving.take() {
                task.abort();
            }
            resolving = Some(tokio::spawn(resolve_names(list.clone(), names.clone())));
        }
        tokio::select! {
            changed = exporters.changed() => {
                if changed.is_err() {
                    break;
                }
                list = exporters.borrow_and_update().clone();
                refresh = true;
            }
            _ = again.tick() => refresh = resolving.is_none(),
            done = async { resolving.as_mut().expect("guarded").await }, if resolving.is_some() => {
                resolving = None;
                let Ok(resolved) = done else { continue };
                known = resolved.known;
                names = resolved.names;
                *sources.write().unwrap_or_else(PoisonError::into_inner) =
                    known.keys().copied().collect();
                templates.retain(|a| known.contains_key(a));
                if known.is_empty() {
                    if listeners.take().is_some() {
                        tracing::info!("no flow exporters left; flow ports closed");
                    }
                } else if listeners.is_none() {
                    listeners = listen(&settings, &datagrams_tx, &sources, &stats).await;
                }
            }
            _ = flush.tick() => {
                let reports = aggregator.flush(now_ms());
                if !reports.is_empty() && out.try_send(FlowReports { reports }).is_err() {
                    Stats::bump(&stats.reports_dropped, 1);
                    tracing::debug!("flow reports dropped: the way up is full");
                }
            }
            Some((data, from)) = datagrams.recv() => {
                Stats::bump(&stats.datagrams, 1);
                // The receiving tasks checked it against a list that may
                // be one resolution behind.
                let Some(device) = known.get(&from) else {
                    Stats::bump(&stats.unknown, 1);
                    continue;
                };
                let decoded = decode(&data, from, &mut templates);
                if decoded.malformed {
                    Stats::bump(&stats.malformed, 1);
                }
                Stats::bump(&stats.flows, decoded.flows.len() as u64);
                for flow in &decoded.flows {
                    aggregator.add(device, flow);
                }
            }
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// What a resolution found: the addresses of the exporters, and what each
/// name resolved to, kept for when a later try fails.
struct Resolved {
    known: HashMap<IpAddr, String>,
    names: HashMap<String, Vec<IpAddr>>,
}

/// The addresses of `exporters`, names resolved; a name that does not
/// resolve is left out, logged.
pub async fn resolve(exporters: &[Exporter]) -> HashMap<IpAddr, String> {
    resolve_names(exporters.to_vec(), HashMap::new())
        .await
        .known
}

async fn lookup(name: &str) -> Option<Vec<IpAddr>> {
    match timeout(RESOLVE_TIMEOUT, tokio::net::lookup_host((name, 0))).await {
        Ok(Ok(found)) => Some(found.map(|a| a.ip().to_canonical()).collect()),
        _ => None,
    }
}

/// Resolves every name of `exporters` at once. A name that fails keeps
/// the addresses it had in `previous` (a DNS hiccup must not make an
/// exporter and its templates disappear for ten minutes); one that never
/// resolved is left out until the next try.
async fn resolve_names(
    exporters: Vec<Exporter>,
    previous: HashMap<String, Vec<IpAddr>>,
) -> Resolved {
    let mut lookups = JoinSet::new();
    let mut asked = HashSet::new();
    for address in exporters.iter().flat_map(|e| &e.addresses) {
        if address.parse::<IpAddr>().is_err() && asked.insert(address.clone()) {
            let name = address.clone();
            lookups.spawn(async move {
                let found = lookup(&name).await;
                (name, found)
            });
        }
    }
    let mut fresh: HashMap<String, Option<Vec<IpAddr>>> = HashMap::new();
    while let Some(done) = lookups.join_next().await {
        if let Ok((name, found)) = done {
            fresh.insert(name, found);
        }
    }
    let mut known = HashMap::new();
    let mut names = HashMap::new();
    for exporter in &exporters {
        for address in &exporter.addresses {
            if let Ok(ip) = address.parse::<IpAddr>() {
                known.insert(ip.to_canonical(), exporter.device.clone());
                continue;
            }
            let addresses = match fresh.get(address) {
                Some(Some(found)) => found,
                other => match previous.get(address) {
                    Some(kept) => {
                        if other.is_some() {
                            tracing::warn!(device = %exporter.device, name = %address.escape_debug(), "cannot resolve a flow exporter's name; its last addresses are kept");
                        }
                        kept
                    }
                    None => {
                        tracing::warn!(device = %exporter.device, name = %address.escape_debug(), "cannot resolve a flow exporter's name; its flows are dropped until it does");
                        continue;
                    }
                },
            };
            names.insert(address.clone(), addresses.clone());
            for ip in addresses {
                known.insert(*ip, exporter.device.clone());
            }
        }
    }
    Resolved { known, names }
}

/// Opens the ports; `None` when none could be, retried later.
async fn listen(
    settings: &Settings,
    to: &mpsc::Sender<(Vec<u8>, IpAddr)>,
    sources: &Sources,
    stats: &Arc<Stats>,
) -> Option<Listeners> {
    let mut tasks = Vec::new();
    for &port in &settings.ports {
        let socket = match settings.bind {
            Some(ip) => UdpSocket::bind(SocketAddr::new(ip, port)).await,
            // Dual-stack where the host has IPv6, IPv4 otherwise.
            None => {
                match UdpSocket::bind(SocketAddr::new(Ipv6Addr::UNSPECIFIED.into(), port)).await {
                    Ok(socket) => Ok(socket),
                    Err(_) => {
                        UdpSocket::bind(SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), port)).await
                    }
                }
            }
        };
        match socket {
            Ok(socket) => {
                tracing::info!(port, "listening for traffic flows");
                tasks.push(tokio::spawn(receive(
                    socket,
                    to.clone(),
                    sources.clone(),
                    stats.clone(),
                )));
            }
            Err(error) => {
                tracing::warn!(port, %error, "cannot listen for traffic flows on this port")
            }
        }
    }
    (!tasks.is_empty()).then_some(Listeners(tasks))
}

async fn receive(
    socket: UdpSocket,
    to: mpsc::Sender<(Vec<u8>, IpAddr)>,
    sources: Sources,
    stats: Arc<Stats>,
) {
    let mut buffer = vec![0u8; MAX_DATAGRAM];
    loop {
        match socket.recv_from(&mut buffer).await {
            Ok((n, from)) => {
                let from = from.ip().to_canonical();
                // Before the copy and the queue: what is not from an
                // exporter must not take room from what is.
                let allowed = sources
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains(&from);
                if !allowed {
                    Stats::bump(&stats.datagrams, 1);
                    Stats::bump(&stats.unknown, 1);
                    continue;
                }
                match to.try_send((buffer[..n].to_vec(), from)) {
                    Ok(()) => {}
                    Err(mpsc::error::TrySendError::Full(_)) => Stats::bump(&stats.overflow, 1),
                    Err(mpsc::error::TrySendError::Closed(_)) => return,
                }
            }
            Err(error) => {
                tracing::debug!(%error, "flow socket error");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netflow5::tests::datagram;

    fn free_port() -> u16 {
        std::net::UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    #[tokio::test]
    async fn receives_only_from_exporters_and_reports_each_window() {
        let port = free_port();
        let settings = Settings {
            bind: Some(Ipv4Addr::LOCALHOST.into()),
            ports: vec![port],
            window: Duration::from_secs(1),
        };
        let (set, exporters) = watch::channel(Vec::new());
        let (out, mut reports) = mpsc::channel(8);
        let stats = Arc::new(Stats::default());
        let task = tokio::spawn(run(settings, exporters, out, stats.clone()));
        set.send(vec![Exporter {
            device: "router".into(),
            addresses: vec!["127.0.0.1".into()],
        }])
        .unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let d = datagram(
            &[([192, 0, 2, 1], [198, 51, 100, 1], 6, 50_000, 443, 1500, 1)],
            0,
        );
        let report = timeout(Duration::from_secs(10), async {
            loop {
                let _ = sender.send_to(&d, ("127.0.0.1", port)).await;
                if let Ok(Some(r)) = timeout(Duration::from_millis(300), reports.recv()).await {
                    break r;
                }
            }
        })
        .await
        .expect("a report");
        assert_eq!(report.reports[0].device, "router");
        assert!(report.reports[0].bytes >= 1500);
        // No exporter left: the port closes.
        set.send(Vec::new()).unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            std::net::UdpSocket::bind(("127.0.0.1", port)).is_ok(),
            "port released"
        );
        drop(set);
        timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
        assert!(stats.flows.load(Ordering::Relaxed) >= 1);
    }

    #[tokio::test]
    async fn names_resolve_and_unknown_names_are_left_out() {
        let known = resolve(&[
            Exporter {
                device: "a".into(),
                addresses: vec!["localhost".into(), "::ffff:192.0.2.9".into()],
            },
            Exporter {
                device: "b".into(),
                addresses: vec!["no-such-name.invalid".into()],
            },
        ])
        .await;
        assert_eq!(
            known
                .get(&"192.0.2.9".parse::<IpAddr>().unwrap())
                .map(String::as_str),
            Some("a")
        );
        assert!(known.values().all(|d| d == "a"));
    }

    #[tokio::test]
    async fn sflow_is_taken_only_from_an_exporter_address() {
        use crate::packet::tests::frame;
        use crate::sflow::tests::{datagram as sflow, flow_sample};
        let port = free_port();
        let settings = Settings {
            bind: Some(Ipv4Addr::LOCALHOST.into()),
            ports: vec![port],
            window: Duration::from_secs(1),
        };
        let (set, exporters) = watch::channel(Vec::new());
        let (out, _reports) = mpsc::channel(8);
        let stats = Arc::new(Stats::default());
        let task = tokio::spawn(run(settings, exporters, out, stats.clone()));
        set.send(vec![Exporter {
            device: "switch".into(),
            addresses: vec!["127.0.0.2".into()],
        }])
        .unwrap();
        // From 127.0.0.1, which is no exporter, naming the exporter as
        // its agent: not taken, whatever the datagram says.
        let f = frame([192, 0, 2, 1], [198, 51, 100, 1], 6, 50_000, 443);
        let d = sflow([127, 0, 0, 2], &[flow_sample(512, 1514, &f)]);
        let stranger = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let exporter = UdpSocket::bind("127.0.0.2:0").await.unwrap();
        timeout(Duration::from_secs(10), async {
            loop {
                let _ = stranger.send_to(&d, ("127.0.0.1", port)).await;
                let _ = exporter.send_to(&d, ("127.0.0.1", port)).await;
                tokio::time::sleep(Duration::from_millis(100)).await;
                if stats.flows.load(Ordering::Relaxed) > 0 {
                    break;
                }
            }
        })
        .await
        .expect("the exporter's flows");
        assert!(stats.unknown.load(Ordering::Relaxed) >= 1);
        // Every flow counted is one datagram of the exporter, one flow
        // sample each.
        let received = stats.datagrams.load(Ordering::Relaxed);
        let unknown = stats.unknown.load(Ordering::Relaxed);
        assert_eq!(stats.flows.load(Ordering::Relaxed), received - unknown);
        drop(set);
        timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn a_name_that_fails_keeps_its_last_addresses() {
        let exporters = vec![Exporter {
            device: "a".into(),
            addresses: vec!["no-such-name.invalid".into(), "192.0.2.7".into()],
        }];
        let kept: IpAddr = "192.0.2.50".parse().unwrap();
        let previous = HashMap::from([("no-such-name.invalid".to_string(), vec![kept])]);
        let resolved = resolve_names(exporters.clone(), previous).await;
        assert_eq!(resolved.known.get(&kept).map(String::as_str), Some("a"));
        assert!(resolved.known.contains_key(&"192.0.2.7".parse().unwrap()));
        assert_eq!(resolved.names["no-such-name.invalid"], vec![kept]);
        // Never resolved: left out.
        let resolved = resolve_names(exporters, HashMap::new()).await;
        assert!(!resolved.known.contains_key(&kept));
        assert!(resolved.names.is_empty());
    }

    #[tokio::test]
    async fn names_are_resolved_together_not_one_after_another() {
        // Names that cannot resolve are the slow case; many of them must
        // not add up their timeouts. `.invalid` answers fast, so this
        // holds the shape: every name gets an entry from one pass.
        let exporters: Vec<Exporter> = (0..20)
            .map(|i| Exporter {
                device: format!("d{i}"),
                addresses: vec![format!("n{i}.invalid"), "localhost".into()],
            })
            .collect();
        let previous: HashMap<String, Vec<IpAddr>> = (0..20)
            .map(|i| {
                (
                    format!("n{i}.invalid"),
                    vec![IpAddr::from([192, 0, 2, i as u8])],
                )
            })
            .collect();
        let resolved = timeout(RESOLVE_TIMEOUT * 2, resolve_names(exporters, previous))
            .await
            .expect("one pass");
        for i in 0..20u8 {
            assert!(resolved.known.contains_key(&IpAddr::from([192, 0, 2, i])));
        }
    }
}
