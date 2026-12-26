//! Sending servers the repositories assigned to them (ADR-0238).
//!
//! What a server should have is [`Wanted`]; what it has is read from the
//! commands it was sent, whose payload carries the digest of what was
//! assigned. [`run`] compares them and queues a `configure_sources`, or a
//! `revert_sources` when nothing is left, for each server that differs:
//! after an assignment, a changed repository, an agent update that lets it
//! take more, a move to another site or a campaign that held its sources.
//! The API calls [`apply`] itself, so a change does not wait for the next
//! turn. A change that failed is not tried again until something changes
//! or a person asks.

use std::collections::HashSet;
use std::future::Future;
use std::time::Duration;

use monitorflow_common::command::{CONFIGURE_SOURCES, REVERT_SOURCES};
use monitorflow_common::proto::v1::configure_sources::{
    DirectRepository, Family as ProtoFamily, Mode, SigningKey,
};
use monitorflow_common::proto::v1::{ConfigureSources, RevertSources};
use prost::Message;
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::assign::{self, Assigned, Host, Reason, Wanted};
use super::store::{self, Repository, StoreError};
use super::Delivery;
use crate::api::audit::{self, Event};
use crate::api::commands::parameters;
use crate::api::package_sources::{self, History, Ready, Row};
use crate::commands::sources::{self, ArchiveKey, Selected, CURRENT};
use crate::commands::{CommandStore, NewCommand, State};
use crate::live_settings::Live;
use crate::mirror::{catalog, relays, Family, Mirrors};

/// Time between two looks at every server with repositories.
pub const POLL: Duration = Duration::from_secs(60);
/// Time to live of these commands: a server offline for a night still
/// takes them.
const TTL: Duration = Duration::from_secs(24 * 3600);

/// A command's kind and payload.
pub type Change = (&'static str, Vec<u8>);

/// The mirrors a server uses for its distribution, under its repositories.
#[derive(Debug, Clone)]
pub struct Base {
    pub selected: Vec<Selected>,
    pub mode: Mode,
}

/// `(mirror, snapshot)` of the entries of `spec` that are not assigned
/// repositories.
pub fn base_entries(spec: &ConfigureSources) -> impl Iterator<Item = (String, String)> + '_ {
    let apt = spec.apt.iter().map(|r| (&r.mirror, &r.snapshot));
    let dnf = spec.dnf.iter().map(|r| (&r.mirror, &r.snapshot));
    apt.chain(dnf)
        .filter(|(mirror, _)| !spec.repository_mirrors.contains(mirror))
        .map(|(mirror, snapshot)| (mirror.clone(), snapshot.clone()))
}

/// The revision a command of `kind` carries; `None` without repositories.
pub fn revision_of(kind: &str, payload: &[u8]) -> Option<String> {
    if kind != CONFIGURE_SOURCES {
        return None;
    }
    let spec = ConfigureSources::decode(payload).ok()?;
    Some(spec.repositories_revision).filter(|r| !r.is_empty())
}

/// `repository` as a command row holds it, without its login.
fn direct(repository: &Repository) -> DirectRepository {
    DirectRepository {
        repository_id: repository.id.to_string(),
        slug: repository.slug.clone(),
        name: repository.name.clone(),
        url: repository.url.clone(),
        suite: repository.suite.clone(),
        components: repository.components.clone(),
        architectures: repository.architectures.clone(),
        key: Some(vendor_key(repository)),
        login: repository.credentials,
        username: String::new(),
        password: String::new(),
    }
}

fn vendor_key(repository: &Repository) -> SigningKey {
    SigningKey {
        name: repository.slug.clone(),
        armored: repository.key_armored.clone(),
        fingerprint: repository.key_fingerprint.clone(),
    }
}

fn mirrored(wanted: &Wanted) -> impl Iterator<Item = &Repository> {
    wanted
        .fits
        .iter()
        .map(|a| &a.repository)
        .filter(|r| r.delivery == Delivery::Mirror)
}

/// Whether the command for `wanted` on `base` carries the key of the
/// mirrors.
pub fn needs_key(wanted: &Wanted, base: Option<&Base>) -> bool {
    base.is_some() || mirrored(wanted).next().is_some()
}

/// The command leaving a server with `base` and the repositories it
/// takes, or its own sources alone when there is neither. `key` is the
/// mirrors', when [`needs_key`]. `Ok(Err(why))` when it cannot be made.
pub async fn compose(
    pool: &PgPool,
    public_url: Option<&str>,
    key: Option<&ArchiveKey>,
    wanted: &Wanted,
    base: Option<Base>,
) -> Result<Result<Change, String>, sqlx::Error> {
    let Base { mut selected, mode } = base.unwrap_or(Base {
        selected: Vec::new(),
        mode: Mode::Add,
    });
    let mut repository_mirrors = Vec::new();
    let mut vendor_keys = Vec::new();
    for repository in mirrored(wanted) {
        // Named by the administrator among the server's mirrors already.
        if selected.iter().any(|s| s.mirror.name == repository.slug) {
            continue;
        }
        match sources::select(pool, &repository.slug, CURRENT).await? {
            Ok(found) => selected.push(found),
            Err(why) => return Ok(Err(why)),
        }
        repository_mirrors.push(repository.slug.clone());
        // Snapshots for apt are signed again with the mirrors' key; dnf
        // checks each package with its vendor's.
        if repository.family == Family::Dnf {
            vendor_keys.push(vendor_key(repository));
        }
    }
    let direct: Vec<DirectRepository> = wanted
        .fits
        .iter()
        .map(|a| &a.repository)
        .filter(|r| r.delivery == Delivery::Direct)
        .map(direct)
        .collect();
    if selected.is_empty() && direct.is_empty() {
        return Ok(Ok((REVERT_SOURCES, RevertSources {}.encode_to_vec())));
    }
    let mut spec = if selected.is_empty() {
        let family = match wanted.host.os_family.as_str() {
            "rhel" => ProtoFamily::Dnf,
            _ => ProtoFamily::Apt,
        };
        ConfigureSources {
            family: family.into(),
            mode: Mode::Add.into(),
            ..ConfigureSources::default()
        }
    } else {
        let Some(key) = key else {
            return Ok(Err("Mirrors are not enabled on this server.".into()));
        };
        let relay = relays::for_server(&mut *pool.acquire().await?, wanted.host.id).await?;
        let Some(url) = sources::base_url(public_url, relay.as_ref(), &selected) else {
            return Ok(Err(
                "The address of the mirrors isn't set. Set it on the Settings page.".into(),
            ));
        };
        match sources::build(&url, mode, &wanted.host.os_family, &selected, key) {
            Ok(spec) => spec,
            Err(why) => return Ok(Err(why)),
        }
    };
    spec.keys.extend(vendor_keys);
    spec.direct = direct;
    spec.repository_mirrors = repository_mirrors;
    spec.repositories_revision = wanted.revision();
    Ok(Ok((CONFIGURE_SOURCES, spec.encode_to_vec())))
}

/// The mirrors `server` uses for its distribution outside campaigns:
/// those of its last source command that succeeded and was not a
/// campaign's own, which the campaign undoes. `None` when it uses its own
/// sources.
pub async fn permanent(
    pool: &PgPool,
    server: Uuid,
) -> Result<Option<ConfigureSources>, sqlx::Error> {
    let last: Option<(String, Vec<u8>)> = sqlx::query_as(
        "SELECT c.kind, c.payload FROM commands c
         WHERE c.server_id = $1 AND c.state = 'succeeded' AND c.kind IN ($2, $3)
           AND (c.campaign_id IS NULL
                OR EXISTS (SELECT 1 FROM campaign_targets t
                           WHERE t.campaign_id = c.campaign_id AND t.restore_command_id = c.id)
                OR EXISTS (SELECT 1 FROM campaign_run_targets t
                           WHERE t.campaign_id = c.campaign_id AND t.restore_command_id = c.id))
         ORDER BY c.finished_at DESC NULLS LAST, c.issued_at DESC
         LIMIT 1",
    )
    .bind(server)
    .bind(CONFIGURE_SOURCES)
    .bind(REVERT_SOURCES)
    .fetch_optional(pool)
    .await?;
    Ok(last
        .filter(|(kind, _)| kind == CONFIGURE_SOURCES)
        .and_then(|(_, payload)| ConfigureSources::decode(&*payload).ok())
        .filter(|spec| base_entries(spec).next().is_some()))
}

/// [`permanent`] as mirrors to select again, those of the release the
/// server runs now when they were another's.
async fn base(pool: &PgPool, host: &Host) -> Result<Result<Option<Base>, String>, sqlx::Error> {
    let Some(spec) = permanent(pool, host.id).await? else {
        return Ok(Ok(None));
    };
    let entries: Vec<(String, String)> = base_entries(&spec).collect();
    let running = host
        .os_version
        .as_deref()
        .and_then(catalog::for_os_version)
        .filter(|now| {
            entries.iter().any(|(name, _)| {
                catalog::CATALOG
                    .iter()
                    .any(|d| d.id != now.id && d.mirror_names().any(|n| n == name))
            })
        });
    if let Some(distribution) = running {
        return Ok(match package_sources::ready(pool, distribution).await? {
            Ready::Yes(selected) => Ok(Some(Base {
                selected,
                mode: spec.mode(),
            })),
            Ready::No { problem, .. } => Err(problem),
        });
    }
    let mut selected = Vec::with_capacity(entries.len());
    for (name, snapshot) in entries {
        match sources::select(pool, &name, &snapshot).await? {
            Ok(found) => selected.push(found),
            Err(why) => return Ok(Err(why)),
        }
    }
    Ok(Ok(Some(Base {
        selected,
        mode: spec.mode(),
    })))
}

/// `payload`, a `configure_sources` sent before, without the direct
/// repositories `server` is no longer assigned: a login it could not have
/// back would make the agent refuse the whole command. [`run`] brings
/// what changed otherwise.
pub async fn still_assigned(
    conn: &mut PgConnection,
    server: Uuid,
    payload: Vec<u8>,
) -> Result<Change, sqlx::Error> {
    let mut spec = match ConfigureSources::decode(payload.as_slice()) {
        Ok(spec) if !spec.direct.is_empty() => spec,
        _ => return Ok((CONFIGURE_SOURCES, payload)),
    };
    let assigned: Vec<Uuid> = sqlx::query_scalar(
        "SELECT a.repository_id FROM package_repository_assignments a
         JOIN servers s ON a.server_id = s.id OR a.site_id = s.site_id
         WHERE s.id = $1",
    )
    .bind(server)
    .fetch_all(conn)
    .await?;
    let before = spec.direct.len();
    spec.direct.retain(|r| {
        r.repository_id
            .parse()
            .is_ok_and(|id: Uuid| assigned.contains(&id))
    });
    if spec.direct.len() == before {
        return Ok((CONFIGURE_SOURCES, payload));
    }
    if spec.direct.is_empty() && spec.apt.is_empty() && spec.dnf.is_empty() {
        return Ok((REVERT_SOURCES, RevertSources {}.encode_to_vec()));
    }
    // No longer what was assigned when it was first sent.
    spec.repositories_revision = "partial".into();
    Ok((CONFIGURE_SOURCES, spec.encode_to_vec()))
}

/// `payload` with the logins its repositories need, for the command about
/// to be signed. One whose repository is gone stays empty, which the
/// agent refuses.
pub async fn with_logins(
    pool: &PgPool,
    kind: &str,
    payload: &[u8],
) -> Result<Vec<u8>, sqlx::Error> {
    if kind != CONFIGURE_SOURCES {
        return Ok(payload.to_vec());
    }
    let mut spec = match ConfigureSources::decode(payload) {
        Ok(spec) if spec.direct.iter().any(|r| r.login) => spec,
        _ => return Ok(payload.to_vec()),
    };
    for repository in spec.direct.iter_mut().filter(|r| r.login) {
        let Ok(id) = repository.repository_id.parse() else {
            continue;
        };
        match store::credentials(pool, id).await {
            Ok(Some(credentials)) => {
                repository.username = credentials.username;
                repository.password = credentials.password;
            }
            Ok(None) => {}
            Err(StoreError::Database(error)) => return Err(error),
            Err(error) => {
                tracing::error!(repository = %id, %error, "cannot open the login of a repository")
            }
        }
    }
    Ok(spec.encode_to_vec())
}

/// Where one server stands.
#[derive(Debug)]
pub struct Standing {
    pub wanted: Wanted,
    revision: String,
    /// What it has now.
    has: ConfigureSources,
    open: bool,
    campaign: bool,
    /// The last command that carried what is wanted now, when it failed.
    failed: Option<Row>,
}

/// What a server needs now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Nothing,
    /// A change or a campaign has its sources.
    Wait,
    Send,
    /// What is wanted now failed: only a person asks for it again.
    Failed,
}

impl Standing {
    fn new(wanted: Wanted, history: Option<History>, campaign: bool) -> Self {
        let revision = wanted.revision();
        let history = history.unwrap_or_default();
        let done = history.done.as_ref();
        let failed = history
            .failed
            .filter(|row| done.is_none_or(|done| done.at < row.at))
            .filter(|row| row.spec().repositories_revision == revision);
        Self {
            revision,
            has: done.map(Row::spec).unwrap_or_default(),
            open: history.open.is_some(),
            campaign,
            failed,
            wanted,
        }
    }

    fn applied(&self) -> bool {
        self.has.repositories_revision == self.revision
    }

    fn next(&self) -> Next {
        if self.open || self.campaign {
            return Next::Wait;
        }
        if self.applied() {
            return Next::Nothing;
        }
        match &self.failed {
            None => Next::Send,
            // It never reached the agent: again once the server is back.
            Some(row) if row.state == State::Expired => {
                if self.wanted.host.last_seen_at.is_some_and(|at| at > row.at) {
                    Next::Send
                } else {
                    Next::Wait
                }
            }
            Some(_) => Next::Failed,
        }
    }

    /// Whether the server has `repository` as it is now.
    fn holds(&self, repository: &Repository) -> bool {
        match repository.delivery {
            Delivery::Direct => self.has.direct.contains(&direct(repository)),
            Delivery::Mirror => {
                let apt = self.has.apt.iter().map(|r| &r.mirror);
                let dnf = self.has.dnf.iter().map(|r| &r.mirror);
                apt.chain(dnf).any(|name| *name == repository.slug)
            }
        }
    }
}

/// Where each of the unrevoked `servers` stands.
pub async fn standings(pool: &PgPool, servers: &[Uuid]) -> Result<Vec<Standing>, sqlx::Error> {
    let wanted = assign::wanted(pool, servers).await?;
    let mut histories = package_sources::histories(pool, servers).await?;
    let campaigns = package_sources::in_campaigns(pool, servers).await?;
    Ok(wanted
        .into_iter()
        .map(|wanted| {
            let id = wanted.host.id;
            Standing::new(wanted, histories.remove(&id), campaigns.contains(&id))
        })
        .collect())
}

/// Where a repository stands on a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
#[schema(as = RepositoryState)]
#[serde(rename_all = "lowercase")]
pub enum Applied {
    /// On the server.
    Applied,
    /// On its way, or waiting for what `reason` says.
    Pending,
    /// The server refused it and was put back as it was.
    Failed,
    /// The server cannot take it.
    Impossible,
}

/// A repository on a server: its state, and why it is not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub state: Applied,
    pub reason: Option<Reason>,
}

/// A repository no longer assigned that the server still has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leaving {
    pub name: String,
    pub status: Status,
}

impl Standing {
    /// Each repository of the server with its state, by name, and those
    /// on their way out.
    pub async fn report(
        &self,
        pool: &PgPool,
        public_url: Option<&str>,
        mirrors: bool,
    ) -> Result<(Vec<(Assigned, Status)>, Vec<Leaving>), sqlx::Error> {
        // What stops the command from being made, if anything does.
        let blocked = match self.next() {
            Next::Send => {
                let key = ArchiveKey {
                    fingerprint: String::new(),
                    armored: String::new(),
                };
                match base(pool, &self.wanted.host).await? {
                    Ok(base) => compose(
                        pool,
                        public_url,
                        mirrors.then_some(&key),
                        &self.wanted,
                        base,
                    )
                    .await?
                    .err(),
                    Err(why) => Some(why),
                }
            }
            _ => None,
        };
        Ok(self.sorted_out(blocked))
    }

    fn sorted_out(&self, blocked: Option<String>) -> (Vec<(Assigned, Status)>, Vec<Leaving>) {
        let waiting = self.waiting(blocked);
        let mut all: Vec<(Assigned, Status)> = Vec::new();
        for one in &self.wanted.fits {
            // A changed login does not show in what the server has.
            let login_failed = one.repository.credentials && waiting.state == Applied::Failed;
            let applied = self.applied() || (self.holds(&one.repository) && !login_failed);
            let status = if applied {
                Status {
                    state: Applied::Applied,
                    reason: None,
                }
            } else {
                waiting.clone()
            };
            all.push((one.clone(), status));
        }
        for one in &self.wanted.copying {
            let reason = Reason::new(
                "copying",
                "The mirror is still copying it. It's added after the first sync.",
            );
            all.push((
                one.clone(),
                Status {
                    state: Applied::Pending,
                    reason: Some(reason),
                },
            ));
        }
        for (one, reason) in &self.wanted.refused {
            all.push((
                one.clone(),
                Status {
                    state: Applied::Impossible,
                    reason: Some(reason.clone()),
                },
            ));
        }
        all.sort_by_cached_key(|(a, _)| (a.repository.name.to_lowercase(), a.repository.id));

        let kept: HashSet<&str> = all.iter().map(|(a, _)| &*a.repository.slug).collect();
        let direct = self.has.direct.iter().map(|r| (&r.slug, &r.name));
        let mirrors = self.has.repository_mirrors.iter().map(|m| (m, m));
        let leaving = direct
            .chain(mirrors)
            .filter(|(slug, _)| !kept.contains(slug.as_str()))
            .map(|(_, name)| Leaving {
                name: name.clone(),
                status: waiting.clone(),
            })
            .collect();
        (all, leaving)
    }

    /// The state of what is not applied yet.
    fn waiting(&self, blocked: Option<String>) -> Status {
        let pending = |code, message: &str| Status {
            state: Applied::Pending,
            reason: Some(Reason::new(code, message)),
        };
        if self.campaign {
            return pending(
                "campaign",
                "An update campaign has this server's package sources for now. It follows when the campaign gives them back.",
            );
        }
        if self.open {
            return pending("sending", "The change is on its way to the server.");
        }
        if let Some(why) = blocked {
            return pending("blocked", &why);
        }
        match &self.failed {
            Some(row) if row.state == State::Expired => pending(
                "offline",
                "The server was offline. The change is sent again when it connects.",
            ),
            Some(row) => Status {
                state: Applied::Failed,
                reason: Some(Reason::new(
                    "failed",
                    row.error
                        .as_deref()
                        .map(said)
                        .unwrap_or_else(|| "The server didn't say why.".into()),
                )),
            },
            None => pending("sending", "The change is on its way to the server."),
        }
    }
}

/// What a person needs of the error of a failed change: not which helper
/// ran nor that the sources were put back, which its state says already.
fn said(error: &str) -> String {
    error
        .split_once("post-check failed, sources reverted: ")
        .map_or(error, |(_, why)| why)
        .trim()
        .to_owned()
}

/// What [`apply`] needs of the server: the address of the mirrors and
/// their signing key.
#[derive(Clone)]
pub struct Context {
    pub pool: PgPool,
    pub live: Live,
    pub mirrors: Option<Mirrors>,
}

/// Queues what the servers with repositories need, only `servers` when
/// given: how many commands. `actor` is the person who asked, `None` for
/// MonitorFlow itself; `again` tries what failed again.
pub async fn apply(
    context: &Context,
    servers: Option<&[Uuid]>,
    actor: Option<Uuid>,
    again: bool,
) -> Result<usize, sqlx::Error> {
    let pool = &context.pool;
    let candidates: Vec<Uuid> = sqlx::query_scalar(
        "SELECT s.id FROM servers s
         WHERE s.revoked_at IS NULL AND ($1::uuid[] IS NULL OR s.id = ANY($1))
           AND (EXISTS (SELECT 1 FROM package_repository_assignments a
                        WHERE a.server_id = s.id OR a.site_id = s.site_id)
                OR EXISTS (SELECT 1 FROM commands c
                           WHERE c.server_id = s.id AND c.repositories_revision IS NOT NULL))",
    )
    .bind(servers)
    .fetch_all(pool)
    .await?;
    if candidates.is_empty() {
        return Ok(0);
    }
    let public_url = context.live.mirror_public_url();
    let mut key: Option<Option<ArchiveKey>> = None;
    let mut queued = 0;
    for standing in standings(pool, &candidates).await? {
        match standing.next() {
            Next::Send => {}
            Next::Failed if again => {}
            _ => continue,
        }
        let host = &standing.wanted.host;
        let base = match base(pool, host).await? {
            Ok(base) => base,
            Err(why) => {
                tracing::debug!(server = %host.id, %why, "repositories wait");
                continue;
            }
        };
        if key.is_none() && needs_key(&standing.wanted, base.as_ref()) {
            key = Some(archive_key(context.mirrors.as_ref()).await);
        }
        let read = key.as_ref().and_then(Option::as_ref);
        match compose(pool, public_url.as_deref(), read, &standing.wanted, base).await? {
            Ok(change) => queued += usize::from(queue(pool, host, change, actor).await?),
            Err(why) => tracing::debug!(server = %host.id, %why, "repositories wait"),
        }
    }
    Ok(queued)
}

async fn archive_key(mirrors: Option<&Mirrors>) -> Option<ArchiveKey> {
    let mirrors = mirrors?;
    sources::archive_key(mirrors.runner(), mirrors.layout())
        .await
        .inspect_err(|error| tracing::warn!(%error, "cannot read the mirror signing key"))
        .ok()
}

/// Queues `change` for `host` unless a source command came in between.
async fn queue(
    pool: &PgPool,
    host: &Host,
    (kind, payload): Change,
    actor: Option<Uuid>,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM servers WHERE id = $1 FOR NO KEY UPDATE")
        .bind(host.id)
        .execute(&mut *tx)
        .await?;
    let busy: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM commands WHERE server_id = $1 AND kind IN ($2, $3)
             AND state IN ('queued', 'sent', 'running'))",
    )
    .bind(host.id)
    .bind(CONFIGURE_SOURCES)
    .bind(REVERT_SOURCES)
    .fetch_one(&mut *tx)
    .await?;
    if busy {
        return Ok(false);
    }
    let new = NewCommand {
        server_id: host.id,
        kind: kind.into(),
        payload,
        ttl: TTL,
        requested_by: actor,
        campaign_id: None,
    };
    let row = CommandStore::enqueue_in(&mut *tx, &new).await?;
    let actor_id = actor.map_or_else(|| "repositories".to_owned(), |id| id.to_string());
    audit::record(
        &mut *tx,
        Event {
            actor_kind: if actor.is_some() { "user" } else { "system" },
            actor_id: &actor_id,
            action: "command.create",
            target: Some(("command", &row.id.to_string())),
            details: json!({
                "server_id": host.id,
                "peer_id": host.peer_id,
                "kind": row.kind,
                "parameters": parameters(&row.kind, &row.payload),
                "ttl_s": TTL.as_secs(),
            }),
        },
    )
    .await?;
    tx.commit().await?;
    tracing::info!(command_id = %row.id, peer_id = %host.peer_id, kind = %row.kind, "queued repositories");
    Ok(true)
}

/// [`apply`] to every server, every [`POLL`], until `until` ends.
pub async fn run(context: Context, until: impl Future<Output = ()>) {
    tokio::pin!(until);
    loop {
        if let Err(error) = apply(&context, None, None, false).await {
            tracing::warn!(%error, "could not apply repositories; will retry");
        }
        tokio::select! {
            () = &mut until => return,
            () = tokio::time::sleep(POLL) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::assign::tests::{docker, host, wants};
    use super::*;
    use monitorflow_common::time::Timestamp;

    fn sent(wanted: &Wanted) -> ConfigureSources {
        ConfigureSources {
            direct: wanted.fits.iter().map(|a| direct(&a.repository)).collect(),
            repositories_revision: wanted.revision(),
            ..ConfigureSources::default()
        }
    }

    fn row(spec: &ConfigureSources, state: State, at: i64) -> Row {
        Row::of(
            CONFIGURE_SOURCES,
            spec.encode_to_vec(),
            state,
            Timestamp::from_second(at).unwrap(),
        )
    }

    fn standing(wanted: &Wanted, history: History) -> Standing {
        Standing::new(wanted.clone(), Some(history), false)
    }

    #[test]
    fn a_change_is_sent_once_and_a_failure_waits_for_a_person() {
        let one = wants(host(), vec![docker()]);
        assert_eq!(standing(&one, History::default()).next(), Next::Send);

        let spec = sent(&one);
        let open = History {
            open: Some(row(&spec, State::Queued, 10)),
            ..History::default()
        };
        assert_eq!(standing(&one, open).next(), Next::Wait);
        let done = |at| Some(row(&spec, State::Succeeded, at));
        let applied = History {
            done: done(10),
            ..History::default()
        };
        assert_eq!(standing(&one, applied).next(), Next::Nothing);

        let mut held = Standing::new(one.clone(), None, true);
        assert_eq!(held.next(), Next::Wait);
        assert_eq!(held.waiting(None).reason.unwrap().code, "campaign");
        held.campaign = false;

        let failed = || History {
            failed: Some(row(&spec, State::Failed, 10)),
            ..History::default()
        };
        assert_eq!(standing(&one, failed()).next(), Next::Failed);
        // A change of the repository is another try.
        let mut changed = docker();
        changed.updated_at = Timestamp::from_second(9).unwrap();
        let changed = wants(host(), vec![changed]);
        assert_eq!(standing(&changed, failed()).next(), Next::Send);

        // Undelivered: again once the server was seen since.
        let expired = || History {
            failed: Some(row(&spec, State::Expired, 10)),
            ..History::default()
        };
        assert_eq!(standing(&one, expired()).next(), Next::Wait);
        let mut back = one.clone();
        back.host.last_seen_at = Some(Timestamp::from_second(11).unwrap());
        assert_eq!(standing(&back, expired()).next(), Next::Send);

        // Nothing assigned any more: the server still has it.
        let none = wants(host(), Vec::new());
        let had = History {
            done: done(10),
            ..History::default()
        };
        let left = standing(&none, had);
        assert_eq!(left.next(), Next::Send);
        assert_eq!(left.sorted_out(None).1[0].name, "Docker");
        assert_eq!(standing(&none, History::default()).next(), Next::Nothing);
    }

    #[test]
    fn a_repository_already_there_stays_applied_when_another_fails() {
        let one = wants(host(), vec![docker()]);
        let mut grafana = docker();
        grafana.id = Uuid::from_u128(8);
        grafana.name = "Grafana".into();
        grafana.slug = "grafana".into();
        let mut both = wants(host(), vec![docker(), grafana]);
        let mut old = docker();
        old.id = Uuid::from_u128(6);
        old.name = "Agent".into();
        old.slug = "old".into();
        let assigned = Assigned {
            repository: old,
            to: super::super::assign::AssignedTo::Site,
        };
        both.refused
            .push((assigned, Reason::new("agent_too_old", "too old")));
        let mut failure = row(&sent(&both), State::Failed, 20);
        failure.error = Some(
            "`sudo -n /usr/bin/monitorflow-agent sources apply` exited with 1: Error: \
             post-check failed, sources reverted: the key does not match"
                .into(),
        );
        let history = History {
            done: Some(row(&sent(&one), State::Succeeded, 10)),
            failed: Some(failure),
            open: None,
        };
        let (all, leaving) = standing(&both, history).sorted_out(None);
        let states: Vec<_> = all
            .iter()
            .map(|(a, s)| (a.repository.name.as_str(), s.state))
            .collect();
        assert_eq!(
            states,
            [
                ("Agent", Applied::Impossible),
                ("Docker", Applied::Applied),
                ("Grafana", Applied::Failed),
            ]
        );
        let reason = all[2].1.reason.as_ref().unwrap();
        assert_eq!(reason.message, "the key does not match");
        assert!(leaving.is_empty());
    }

    #[test]
    fn a_row_holds_no_login_and_names_its_revision() {
        let mut enterprise = docker();
        enterprise.credentials = true;
        let wanted = wants(host(), vec![enterprise]);
        let spec = sent(&wanted);
        assert!(spec.direct[0].login);
        assert!(spec.direct[0].username.is_empty() && spec.direct[0].password.is_empty());
        let payload = spec.encode_to_vec();
        assert_eq!(
            revision_of(CONFIGURE_SOURCES, &payload),
            Some(wanted.revision())
        );
        assert_eq!(revision_of(REVERT_SOURCES, &[]), None);
        let plain = ConfigureSources::default().encode_to_vec();
        assert_eq!(revision_of(CONFIGURE_SOURCES, &plain), None);
    }
}
