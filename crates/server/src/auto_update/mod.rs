//! Automatic agent and relay updates (ADR-0055, after ADR-0053's per-site
//! policy).
//!
//! Every `auto_update.interval` (5 minutes), unless paused, the server picks the release peers move
//! to ([`policy::target`]) and queues a `self_update` to it for online
//! relays, then agents, of the sites where automatic updates apply: the
//! server-wide setting, or the site's override. [`policy`] decides how
//! many per site: a canary, then batches. Upstream first: an agent waits
//! while its relay runs an older version or is being updated, and a relay
//! waits while an agent behind it is being updated. A peer is updated
//! automatically at most once per version (`agent_auto_updates`,
//! `relay_auto_updates`), so a release that rolls back is not retried in a
//! loop; one whose command expired unsent never ran and is tried again.
//! Once [`policy::Settings::failure_threshold`] updates to a version failed,
//! its rollout for that kind of peer halts (`auto_rollouts`), is audited
//! and logged as an error, and waits for an administrator.

pub mod policy;
pub mod store;

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::str::FromStr;
use std::time::Duration;

use monitorflow_common::command::SELF_UPDATE;
use monitorflow_common::release::Version;
use monitorflow_common::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::agent_releases::Sources;
use crate::api::audit::{self, Event};
use crate::commands::{CommandStore, Commands, NewCommand};
use crate::grpc::Registry;
use crate::mirror::relays;
use crate::relay_commands::{self, RelayCommands};
use policy::Tries;
use store::{Kind, Rollout, RolloutState};

/// How long a queued automatic update may wait for its peer.
pub const TTL: Duration = Duration::from_secs(24 * 60 * 60);
pub(crate) const ACTOR: (&str, &str) = ("system", "auto-update");

/// The automatic updater; clones share the pool.
#[derive(Clone)]
pub struct AutoUpdate {
    pool: PgPool,
    sources: Sources,
    /// `auto_update.enabled` from the configuration, which wins.
    enabled_override: Option<bool>,
    /// Peers never move past the server's own version.
    server_version: Version,
    /// Only connected peers are picked; `None` takes every peer.
    registry: Option<Registry>,
    relay_commands: Option<RelayCommands>,
}

/// One unrevoked agent or relay and its automatic update to the target,
/// if any.
#[derive(Debug, sqlx::FromRow)]
pub(crate) struct Peer {
    pub id: Uuid,
    pub peer_id: String,
    pub site_id: Uuid,
    pub site_override: Option<bool>,
    pub version: Option<String>,
    /// State of the command of this version's automatic update: `None`
    /// when not tried, `unknown` when the command is gone.
    pub tried: Option<String>,
    /// Whether that update counts towards the rollout's failures.
    pub counted: Option<bool>,
    /// Another `self_update` is in flight: its own, or for a relay, one
    /// of an agent behind it.
    pub busy: bool,
    /// For an agent, the version of the relay it connects through.
    pub relay_version: Option<String>,
    /// For an agent, its relay is being updated.
    pub relay_busy: bool,
}

impl Peer {
    pub fn needs(&self, target: &Version) -> bool {
        self.version
            .as_deref()
            .is_some_and(|v| policy::needs_update(v, target))
    }

    /// Upstream first: the relay in front runs an older version than
    /// `target`, or is being updated.
    pub fn held_by_relay(&self, target: &Version) -> bool {
        self.relay_busy
            || self
                .relay_version
                .as_deref()
                .and_then(|v| Version::from_str(v).ok())
                .is_some_and(|v| v < *target)
    }
}

/// Where a peer stands towards the target, as the totals of
/// `GET /api/auto-update` count it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = AutoUpdatePeerState)]
#[serde(rename_all = "snake_case")]
pub enum PeerState {
    /// On the target or newer, or its automatic update to it succeeded.
    UpToDate,
    /// Older and not tried yet.
    Waiting,
    /// Its automatic update is queued and not finished.
    Pending,
    /// Its automatic update failed since the rollout started or was
    /// resumed.
    Failed,
}

/// The outcome of a peer's automatic update to the target, once tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attempt {
    Pending,
    Succeeded,
    Failed,
}

impl Peer {
    /// `None` when not tried, and for an update counted nowhere: expired,
    /// cancelled, its command gone, or failed before the count started.
    fn attempt(&self) -> Option<Attempt> {
        match self.tried.as_deref() {
            Some("queued" | "sent" | "running") => Some(Attempt::Pending),
            Some("succeeded") => Some(Attempt::Succeeded),
            Some("failed") if self.counted == Some(true) => Some(Attempt::Failed),
            _ => None,
        }
    }

    /// Where it stands towards `target`; `None` for a peer counted in no
    /// total, like one of unknown version or a development build.
    pub fn state(&self, target: &Version) -> Option<PeerState> {
        if self.tried.is_some() {
            return match self.attempt()? {
                Attempt::Pending => Some(PeerState::Pending),
                Attempt::Succeeded => Some(PeerState::UpToDate),
                Attempt::Failed => Some(PeerState::Failed),
            };
        }
        if self.needs(target) {
            return Some(PeerState::Waiting);
        }
        self.version
            .as_deref()
            .and_then(|v| Version::from_str(v).ok())
            .is_some_and(|v| v >= *target)
            .then_some(PeerState::UpToDate)
    }
}

/// Why a waiting peer is not updated yet: the first thing that holds it
/// back, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[schema(as = AutoUpdateWaitReason)]
#[serde(rename_all = "snake_case")]
pub enum WaitReason {
    /// Every automatic update is paused.
    Paused,
    /// The rollout of the target halted after too many failures.
    Halted,
    /// Automatic updates are off for its site.
    TurnedOff,
    /// Its site's first update to the target failed: the site waits until
    /// the rollout is resumed.
    SiteBlocked,
    /// Not connected: it is updated once back.
    Offline,
    /// Its relay runs an older version or is being updated.
    Relay,
    /// Another update of it is in flight; for a relay, of an agent behind
    /// it.
    Busy,
    /// Its site has as many updates in flight as allowed: a later batch
    /// takes it.
    NextBatch,
    /// The next pass queues its update.
    NextCheck,
}

/// Why each waiting peer of `peers` is not updated yet, as the next pass
/// sees it: the peers it queues have [`WaitReason::NextCheck`]. Peers in
/// another state are left out.
pub(crate) fn wait_reasons(
    peers: &[Peer],
    target: &Version,
    settings: &policy::Settings,
    halted: bool,
    online: impl Fn(&Peer) -> bool,
) -> HashMap<Uuid, WaitReason> {
    let sites = tries(peers);
    let mut by_site: BTreeMap<Uuid, Vec<&Peer>> = BTreeMap::new();
    for peer in peers {
        by_site.entry(peer.site_id).or_default().push(peer);
    }
    let mut reasons = HashMap::new();
    for (site, members) in by_site {
        let tries = sites.get(&site).copied().unwrap_or_default();
        let mut allowance = tries.allowance(members.len());
        for peer in members {
            if peer.state(target) != Some(PeerState::Waiting) {
                continue;
            }
            let reason = if settings.paused {
                WaitReason::Paused
            } else if halted {
                WaitReason::Halted
            } else if !settings.site_enabled(peer.site_override) {
                WaitReason::TurnedOff
            } else if tries.phase() == policy::SitePhase::Blocked {
                WaitReason::SiteBlocked
            } else if !online(peer) {
                WaitReason::Offline
            } else if peer.held_by_relay(target) {
                WaitReason::Relay
            } else if peer.busy {
                WaitReason::Busy
            } else if allowance == 0 {
                WaitReason::NextBatch
            } else {
                allowance -= 1;
                WaitReason::NextCheck
            };
            reasons.insert(peer.id, reason);
        }
    }
    reasons
}

/// The automatic updates of `peers`, per site.
pub(crate) fn tries(peers: &[Peer]) -> BTreeMap<Uuid, Tries> {
    let mut sites: BTreeMap<Uuid, Tries> = BTreeMap::new();
    for peer in peers {
        let tries = sites.entry(peer.site_id).or_default();
        match peer.attempt() {
            Some(Attempt::Pending) => tries.pending += 1,
            Some(Attempt::Succeeded) => tries.succeeded += 1,
            Some(Attempt::Failed) => tries.failed += 1,
            None => {}
        }
    }
    sites
}

impl AutoUpdate {
    pub fn new(pool: PgPool, sources: Sources) -> Self {
        Self {
            pool,
            sources,
            enabled_override: None,
            server_version: server_version(),
            registry: None,
            relay_commands: None,
        }
    }

    pub fn with_enabled_override(mut self, enabled: Option<bool>) -> Self {
        self.enabled_override = enabled;
        self
    }

    pub fn with_registry(mut self, registry: Registry) -> Self {
        self.registry = Some(registry);
        self
    }

    pub fn with_server_version(mut self, version: Version) -> Self {
        self.server_version = version;
        self
    }

    /// Wakes the relay command sender for the relays that got an update.
    pub fn with_relay_commands(mut self, commands: RelayCommands) -> Self {
        self.relay_commands = Some(commands);
        self
    }

    fn online(&self, kind: Kind, peer_id: &str) -> bool {
        self.registry
            .as_ref()
            .is_none_or(|registry| registry.live(kind.role(), peer_id).is_some())
    }

    /// Queues the agent updates due now; returns the agents that got one.
    pub async fn tick(&self) -> Result<Vec<String>, sqlx::Error> {
        self.tick_kind(Kind::Agent).await
    }

    /// Queues the relay updates due now; returns the relays that got one.
    pub async fn tick_relays(&self) -> Result<Vec<String>, sqlx::Error> {
        self.tick_kind(Kind::Relay).await
    }

    async fn tick_kind(&self, kind: Kind) -> Result<Vec<String>, sqlx::Error> {
        let settings = store::settings(&self.pool, self.enabled_override).await?;
        if settings.paused {
            return Ok(Vec::new());
        }
        store::release_expired(&self.pool).await?;
        let held = self.sources.held().await;
        let Some(target) = policy::target(&held, &self.server_version).cloned() else {
            return Ok(Vec::new());
        };
        let rollout = Rollout::load(&self.pool, kind, &target).await?;
        if rollout
            .as_ref()
            .is_some_and(|r| r.state == RolloutState::Halted)
        {
            return Ok(Vec::new());
        }
        let counted_from = rollout.as_ref().map(|r| r.counted_from);
        let peers = store::peers(&self.pool, kind, &target, counted_from).await?;
        let sites = tries(&peers);
        let failed: usize = sites.values().map(|t| t.failed).sum();
        if policy::halts(failed, settings.failure_threshold) {
            let reason = format!(
                "{failed} automatic {} updates to {target} failed (threshold {})",
                kind.as_str(),
                settings.failure_threshold
            );
            if Rollout::halt(&self.pool, kind, &target, &reason).await? {
                tracing::error!(kind = kind.as_str(), version = %target, failed, "automatic rollout halted; resume it in the web interface once the cause is fixed");
            }
            return Ok(Vec::new());
        }

        let reasons = wait_reasons(&peers, &target, &settings, false, |p| {
            self.online(kind, &p.peer_id)
        });
        let due = peers
            .iter()
            .filter(|p| reasons.get(&p.id) == Some(&WaitReason::NextCheck));
        let mut queued = Vec::new();
        for peer in due {
            let queued_one = match kind {
                Kind::Agent => self.queue_agent(peer, &target).await?,
                Kind::Relay => self.queue_relay(peer, &target).await?,
            };
            if queued_one {
                queued.push(peer.peer_id.clone());
            }
        }
        Ok(queued)
    }

    /// Queues one agent update, claiming the server and version first;
    /// `false` when another tick claimed it.
    async fn queue_agent(&self, peer: &Peer, target: &Version) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        Rollout::start(&mut tx, Kind::Agent, target).await?;
        let claimed = sqlx::query(
            "INSERT INTO agent_auto_updates (server_id, version) VALUES ($1, $2)
             ON CONFLICT DO NOTHING",
        )
        .bind(peer.id)
        .bind(target.to_string())
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if claimed == 0 {
            return Ok(false);
        }
        let relay = relays::url_for_server(&mut tx, peer.id).await?;
        let new = NewCommand {
            server_id: peer.id,
            kind: SELF_UPDATE.into(),
            payload: self.sources.payload(target, relay.as_deref(), false, 0),
            ttl: TTL,
            requested_by: None,
            campaign_id: None,
        };
        let command = CommandStore::enqueue_in(&mut *tx, &new).await?;
        sqlx::query(
            "UPDATE agent_auto_updates SET command_id = $3 WHERE server_id = $1 AND version = $2",
        )
        .bind(peer.id)
        .bind(target.to_string())
        .bind(command.id)
        .execute(&mut *tx)
        .await?;
        audit::record(
            &mut *tx,
            Event {
                actor_kind: ACTOR.0,
                actor_id: ACTOR.1,
                action: "agent.auto_update",
                target: Some(("command", &command.id.to_string())),
                details: json!({
                    "server_id": peer.id,
                    "peer_id": peer.peer_id,
                    "from": peer.version,
                    "to": target.to_string(),
                }),
            },
        )
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Queues one relay update, claiming the relay and version first;
    /// `false` when another tick claimed it or the relay has an update in
    /// flight.
    async fn queue_relay(&self, peer: &Peer, target: &Version) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        Rollout::start(&mut tx, Kind::Relay, target).await?;
        let claimed = sqlx::query(
            "INSERT INTO relay_auto_updates (relay_id, version) VALUES ($1, $2)
             ON CONFLICT DO NOTHING",
        )
        .bind(peer.id)
        .bind(target.to_string())
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if claimed == 0 {
            return Ok(false);
        }
        let payload = self.sources.payload(target, None, false, 0);
        let Some(command) =
            relay_commands::enqueue_in(&mut tx, peer.id, &target.to_string(), &payload, TTL, None)
                .await?
        else {
            return Ok(false);
        };
        sqlx::query(
            "UPDATE relay_auto_updates SET command_id = $3 WHERE relay_id = $1 AND version = $2",
        )
        .bind(peer.id)
        .bind(target.to_string())
        .bind(command.id)
        .execute(&mut *tx)
        .await?;
        audit::record(
            &mut *tx,
            Event {
                actor_kind: ACTOR.0,
                actor_id: ACTOR.1,
                action: "relay.auto_update",
                target: Some(("relay", &peer.id.to_string())),
                details: json!({
                    "command_id": command.id,
                    "peer_id": peer.peer_id,
                    "from": peer.version,
                    "to": target.to_string(),
                }),
            },
        )
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Runs [`Self::tick_relays`] then [`Self::tick`] every `poll` until
    /// `shutdown`, waking the senders for the peers that got an update.
    pub async fn run(self, commands: Commands, poll: Duration, shutdown: impl Future<Output = ()>) {
        let mut interval = tokio::time::interval(poll);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tokio::pin!(shutdown);
        loop {
            tokio::select! {
                _ = &mut shutdown => break,
                _ = interval.tick() => {}
            }
            match self.tick_relays().await {
                Ok(peers) if peers.is_empty() => {}
                Ok(peers) => {
                    tracing::info!(relays = peers.len(), "automatic relay updates queued");
                    if let Some(relay_commands) = &self.relay_commands {
                        peers.iter().for_each(|peer| relay_commands.dispatch(peer));
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "cannot queue automatic relay updates; will retry")
                }
            }
            match self.tick().await {
                Ok(peers) if peers.is_empty() => {}
                Ok(peers) => {
                    tracing::info!(agents = peers.len(), "automatic agent updates queued");
                    peers.iter().for_each(|peer| commands.dispatch(peer));
                }
                Err(error) => {
                    tracing::warn!(%error, "cannot queue automatic agent updates; will retry")
                }
            }
            if let Err(error) = store::record_next_check(&self.pool, Timestamp::now() + poll).await
            {
                tracing::warn!(%error, "cannot record the next automatic update pass");
            }
        }
    }
}

/// This server's version, the ceiling of automatic updates.
pub use crate::release_check::running_version as server_version;

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(site: u128, tried: Option<&str>, counted: bool) -> Peer {
        Peer {
            id: Uuid::new_v4(),
            peer_id: "p".into(),
            site_id: Uuid::from_u128(site),
            site_override: None,
            version: Some("0.1.0".into()),
            tried: tried.map(str::to_owned),
            counted: Some(counted),
            busy: false,
            relay_version: None,
            relay_busy: false,
        }
    }

    #[test]
    fn tries_count_per_site_and_failures_only_since_the_count_started() {
        let peers = [
            peer(1, Some("running"), true),
            peer(1, Some("succeeded"), true),
            peer(1, Some("failed"), true),
            peer(1, Some("failed"), false),
            peer(1, Some("cancelled"), true),
            peer(1, None, true),
            peer(2, Some("queued"), true),
        ];
        let sites = tries(&peers);
        assert_eq!(
            sites[&Uuid::from_u128(1)],
            Tries {
                pending: 1,
                succeeded: 1,
                failed: 1
            }
        );
        assert_eq!(sites[&Uuid::from_u128(2)].pending, 1);
    }

    #[test]
    fn peers_need_an_update_only_from_an_older_version() {
        let target: Version = "0.2.0".parse().unwrap();
        let mut p = peer(1, None, true);
        assert!(p.needs(&target));
        p.version = Some("0.2.0".into());
        assert!(!p.needs(&target));
        p.version = None;
        assert!(!p.needs(&target));
    }

    #[test]
    fn agents_wait_for_their_relay() {
        let target: Version = "0.3.0".parse().unwrap();
        let mut p = peer(1, None, true);
        assert!(
            !p.held_by_relay(&target),
            "direct, or a relay of unknown version"
        );
        p.relay_version = Some("0.2.0".into());
        assert!(p.held_by_relay(&target), "the relay is older");
        p.relay_version = Some("0.3.0".into());
        assert!(!p.held_by_relay(&target));
        p.relay_busy = true;
        assert!(p.held_by_relay(&target), "the relay is being updated");
        p.relay_busy = false;
        p.relay_version = Some("dev".into());
        assert!(!p.held_by_relay(&target), "a development build");
    }

    #[test]
    fn each_peer_has_one_state_matching_the_tries() {
        let target: Version = "0.2.0".parse().unwrap();
        let mut current = peer(1, None, true);
        current.version = Some("0.2.0".into());
        let mut dev = peer(1, None, true);
        dev.version = Some("dev".into());
        let mut held = peer(1, None, true);
        held.relay_version = Some("0.1.0".into());
        let cases = [
            (peer(1, None, true), Some(PeerState::Waiting)),
            (held, Some(PeerState::Waiting)),
            (current, Some(PeerState::UpToDate)),
            (dev, None),
            (peer(1, Some("queued"), true), Some(PeerState::Pending)),
            (peer(1, Some("running"), false), Some(PeerState::Pending)),
            (peer(1, Some("succeeded"), true), Some(PeerState::UpToDate)),
            (peer(1, Some("failed"), true), Some(PeerState::Failed)),
            (peer(1, Some("failed"), false), None),
            (peer(1, Some("expired"), true), None),
            (peer(1, Some("unknown"), true), None),
        ];
        for (p, state) in &cases {
            assert_eq!(p.state(&target), *state, "{:?}", p.tried);
        }
        let peers: Vec<Peer> = cases.into_iter().map(|(p, _)| p).collect();
        let t = tries(&peers)[&Uuid::from_u128(1)];
        let count = |s| peers.iter().filter(|p| p.state(&target) == Some(s)).count();
        assert_eq!(t.pending, count(PeerState::Pending));
        assert_eq!(t.failed, count(PeerState::Failed));
    }

    #[test]
    fn waiting_peers_say_what_holds_them_back_and_the_next_pass_queues_the_rest() {
        let target: Version = "0.2.0".parse().unwrap();
        let mut peers = Vec::new();
        // Site 1, before its canary: one at the next pass, then the others.
        peers.extend((0..3).map(|_| peer(1, None, true)));
        // Site 2, after its canary, 8 peers: batches of 2. The offline, the
        // held and the busy ones do not take a place in the batch.
        peers.push(peer(2, Some("succeeded"), true));
        let mut offline = peer(2, None, true);
        offline.peer_id = "offline".into();
        let mut held = peer(2, None, true);
        held.relay_version = Some("0.1.0".into());
        let mut busy = peer(2, None, true);
        busy.busy = true;
        peers.extend([offline, held, busy]);
        peers.extend((0..4).map(|_| peer(2, None, true)));
        // Site 3: its canary failed. Site 4: turned off.
        peers.push(peer(3, Some("failed"), true));
        peers.push(peer(3, None, true));
        let mut off = peer(4, None, true);
        off.site_override = Some(false);
        peers.push(off);

        let settings = policy::Settings::default();
        let online = |p: &Peer| p.peer_id != "offline";
        let reasons = wait_reasons(&peers, &target, &settings, false, online);
        let of = |site: u128| -> Vec<WaitReason> {
            peers
                .iter()
                .filter(|p| p.site_id == Uuid::from_u128(site))
                .filter_map(|p| reasons.get(&p.id).copied())
                .collect()
        };
        use WaitReason::*;
        assert_eq!(of(1), [NextCheck, NextBatch, NextBatch]);
        assert_eq!(
            of(2),
            [Offline, Relay, Busy, NextCheck, NextCheck, NextBatch, NextBatch],
            "the succeeded one is not waiting"
        );
        assert_eq!(of(3), [SiteBlocked]);
        assert_eq!(of(4), [TurnedOff]);

        let halted = wait_reasons(&peers, &target, &settings, true, online);
        assert!(halted.values().all(|r| *r == Halted));
        assert_eq!(halted.len(), reasons.len());
        let paused = policy::Settings {
            paused: true,
            ..settings
        };
        let reasons = wait_reasons(&peers, &target, &paused, true, online);
        assert!(reasons.values().all(|r| *r == Paused));
    }

    #[test]
    fn the_server_version_parses() {
        assert_eq!(server_version().to_string(), monitorflow_common::VERSION);
    }
}
