//! Package sources from a server's page or for a whole site (ADR-0074):
//! where a server's sources stand, and pointing it at the mirrors of its
//! own distribution or back at its own sources, without naming a mirror.
//! Built on what campaigns use: the same spec, relay choice and commands
//! (ADR-0035, ADR-0038). Reading needs a role on the site, changing needs
//! an administrator of its customer, the rule of [`super::sources`].
//! Windows servers have no mirror: their status carries where Windows
//! Update takes their updates from instead (ADR-0086).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use monitorflow_common::command::{CONFIGURE_SOURCES, REVERT_SOURCES};
use monitorflow_common::proto::v1::configure_sources::Mode;
use monitorflow_common::proto::v1::ConfigureSources;
use monitorflow_common::time::Timestamp;
use prost::Message;
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use super::access::{authorize, authorize_admin};
use super::auth::CurrentUser;
use super::commands::{queue, CommandDetail, Target};
use super::sensors::parse_id;
use super::sources::signing_key;
use super::{ApiError, ApiState};
use crate::commands::sources::{self, ArchiveKey, Selected, CURRENT};
use crate::commands::update_source::UpdateSource;
use crate::commands::State as CommandState;
use crate::mirror::catalog::{self, Distribution};
use crate::repositories::apply::{self, Base, Change};
use crate::repositories::assign;

/// Time to live of these commands: a server offline for a night still
/// takes them.
const TTL: Duration = Duration::from_secs(24 * 3600);

const NOT_ENABLED: &str = "Mirrors are not enabled on this server.";

/// Where a server's packages come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[schema(as = SourcesUsing)]
#[serde(rename_all = "lowercase")]
pub enum Using {
    /// A mirror of this install.
    Mirror,
    /// The sources the server came with.
    Own,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct UsedMirror {
    /// The mirror's `name`.
    pub name: String,
    /// A snapshot name, or `current` for the newest.
    pub snapshot: String,
}

/// Body of `GET /api/servers/{id}/sources`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct SourcesStatus {
    /// What the last change that succeeded left; `own` when none did.
    pub using: Using,
    /// With `mirror`: the mirrors and snapshots used. Empty otherwise.
    pub mirrors: Vec<UsedMirror>,
    /// A change on its way to the server; `null` when none.
    pub changing_to: Option<Using>,
    /// A change on its way that only adds or removes additional
    /// repositories (ADR-0238): `using` stays, and nothing else can change
    /// until it ends.
    pub repositories_changing: bool,
    /// Why the last change failed, when none succeeded or started since.
    pub failed: Option<String>,
    /// A campaign has the sources for now.
    pub campaign: bool,
    /// The catalog's name for what the server runs, such as `Debian 12`;
    /// `null` when no mirror matches it.
    pub distribution: Option<&'static str>,
    /// Why the server cannot use a mirror, in a sentence for the page;
    /// `null` when it can.
    pub problem: Option<String>,
    /// The fix is adding [`Self::distribution`] on the Mirrors page.
    pub add_mirror: bool,
    /// [`Self::problem`] as a code, for a client to word in its own
    /// language: `no_package_updates`, `windows`, `no_distribution`,
    /// `no_catalog`, `not_enabled`, `no_mirror` or `copying`. Its values
    /// are [`Self::distribution`] and the server's OS version.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem_code: Option<&'static str>,
    /// Windows servers: where Windows Update takes updates from, from the
    /// latest package report. `null` on Linux and until an agent that
    /// reports it sends a report (ADR-0086).
    pub windows_update_source: Option<UpdateSource>,
}

impl SourcesStatus {
    /// Why the server cannot be pointed at a mirror now.
    fn refusal(&self) -> Option<String> {
        if self.using == Using::Mirror {
            Some("This server already uses a mirror.".into())
        } else {
            self.busy().or_else(|| self.problem.clone())
        }
    }

    /// Why the server's sources cannot change now.
    fn busy(&self) -> Option<String> {
        if self.changing_to.is_some() || self.repositories_changing {
            Some("A change of package sources is on its way to this server.".into())
        } else if self.campaign {
            Some("An update campaign has this server's package sources for now.".into())
        } else {
            None
        }
    }
}

/// One server of `GET /api/sites/{id}/sources`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = SiteSourcesServer)]
pub struct SiteServer {
    /// The server.
    pub id: Uuid,
    pub hostname: String,
    /// As in the server listing, so Windows rows read differently.
    pub os_family: String,
    #[serde(flatten)]
    pub status: SourcesStatus,
}

/// Body of `GET /api/sites/{id}/sources`, by host name.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct SiteSources {
    /// Every enrolled server of the site.
    pub servers: Vec<SiteServer>,
}

/// A server a site's change left out, and why.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = SkippedServer)]
pub struct Skipped {
    /// The server.
    pub id: Uuid,
    pub hostname: String,
    /// A sentence for the page.
    pub reason: String,
}

/// Answer of the site's changes: each server is queued or skipped alone.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = SiteSourcesChange)]
pub struct SiteChange {
    /// Servers a command was queued for.
    pub queued: Vec<Uuid>,
    /// Servers that needed the change but could not take it now. Servers
    /// already as asked are in neither list.
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct Host {
    id: Uuid,
    site_id: Uuid,
    peer_id: String,
    hostname: String,
    os_family: String,
    os_version: Option<String>,
    package_updates: bool,
    windows_update_source: Option<sqlx::types::Json<UpdateSource>>,
}

impl Host {
    fn target(&self) -> Target {
        Target {
            id: self.id,
            peer_id: self.peer_id.clone(),
            os_family: self.os_family.clone(),
            package_updates: self.package_updates,
            revoked: false,
            device: false,
        }
    }
}

const HOST_COLUMNS: &str =
    "id, site_id, peer_id, hostname, os_family, os_version, package_updates, windows_update_source";

/// The last source commands of a server, one for each outcome.
#[derive(Debug, Default)]
pub(crate) struct History {
    pub open: Option<Row>,
    pub done: Option<Row>,
    pub failed: Option<Row>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub(crate) struct Row {
    server_id: Uuid,
    outcome: String,
    pub kind: String,
    payload: Vec<u8>,
    pub state: CommandState,
    pub error: Option<String>,
    pub at: Timestamp,
}

impl Row {
    #[cfg(test)]
    pub fn of(kind: &str, payload: Vec<u8>, state: CommandState, at: Timestamp) -> Self {
        Self {
            server_id: Uuid::nil(),
            outcome: String::new(),
            kind: kind.into(),
            payload,
            state,
            error: None,
            at,
        }
    }

    /// What it sends; nothing for a revert.
    pub fn spec(&self) -> ConfigureSources {
        match self.kind.as_str() {
            CONFIGURE_SOURCES => ConfigureSources::decode(&*self.payload).unwrap_or_default(),
            _ => ConfigureSources::default(),
        }
    }
}

pub(crate) async fn histories(
    pool: impl sqlx::PgExecutor<'_>,
    servers: &[Uuid],
) -> Result<HashMap<Uuid, History>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT DISTINCT ON (server_id, outcome) *
         FROM (SELECT server_id, kind, payload, state, error,
                   COALESCE(finished_at, issued_at) AS at,
                   CASE WHEN state IN ('queued', 'sent', 'running') THEN 'open'
                        WHEN state = 'succeeded' THEN 'done'
                        ELSE 'failed' END AS outcome
               FROM commands WHERE server_id = ANY($1) AND kind IN ($2, $3)) c
         ORDER BY server_id, outcome, at DESC",
    )
    .bind(servers)
    .bind(CONFIGURE_SOURCES)
    .bind(REVERT_SOURCES)
    .fetch_all(pool)
    .await?;
    let mut histories: HashMap<Uuid, History> = HashMap::new();
    for row in rows {
        let history = histories.entry(row.server_id).or_default();
        match row.outcome.as_str() {
            "open" => history.open = Some(row),
            "done" => history.done = Some(row),
            _ => history.failed = Some(row),
        }
    }
    Ok(histories)
}

/// Servers whose sources an unfinished campaign has changed and not yet
/// restored, or that it is taking to a new release.
pub(crate) async fn in_campaigns(
    pool: &PgPool,
    servers: &[Uuid],
) -> Result<HashSet<Uuid>, sqlx::Error> {
    let rows: Vec<Uuid> = sqlx::query_scalar(
        "SELECT t.server_id FROM campaign_targets t
         JOIN campaigns c ON c.id = t.campaign_id
         WHERE t.server_id = ANY($1)
           AND c.state NOT IN ('stopped', 'completed', 'failed')
           AND ((t.sources_command_id IS NOT NULL AND t.restore_command_id IS NULL)
                OR (c.major_upgrade IS NOT NULL AND t.command_id IS NOT NULL
                    AND t.upgraded_at IS NULL AND t.error IS NULL))",
    )
    .bind(servers)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// The mirrors `spec` points a server at for its distribution: the
/// repositories assigned to it are not among them (ADR-0238).
fn repositories(spec: &ConfigureSources) -> Vec<UsedMirror> {
    apply::base_entries(spec)
        .map(|(name, snapshot)| UsedMirror { name, snapshot })
        .collect()
}

/// What a server uses once `row` succeeded, and with which mirrors.
fn left_by(row: &Row) -> (Using, Vec<UsedMirror>) {
    let spec = row.spec();
    let mirrors = repositories(&spec);
    // A payload that does not read, or names nothing, still configured
    // mirrors: only assigned repositories come alone.
    let alone = !spec.repositories_revision.is_empty() && mirrors.is_empty();
    if row.kind == CONFIGURE_SOURCES && !alone {
        (Using::Mirror, mirrors)
    } else {
        (Using::Own, Vec::new())
    }
}

/// Where a server's sources stand, from its commands.
#[derive(Debug, PartialEq, Eq)]
struct Stand {
    using: Using,
    mirrors: Vec<UsedMirror>,
    changing_to: Option<Using>,
    /// A change on its way that only touches its additional repositories.
    repositories_changing: bool,
    failed: Option<String>,
}

fn stand(history: &History) -> Stand {
    let done = history.done.as_ref();
    let (using, mirrors) = done.map_or((Using::Own, Vec::new()), left_by);
    // The page of additional repositories tells about those (ADR-0238).
    let repositories_only = |row: &Row| {
        left_by(row) == (using, mirrors.clone())
            && [Some(row), done]
                .into_iter()
                .flatten()
                .any(|row| !row.spec().repositories_revision.is_empty())
    };
    let open = history.open.as_ref();
    let changing_to = open
        .filter(|row| !repositories_only(row))
        .map(|row| left_by(row).0);
    let failed = history
        .failed
        .as_ref()
        .filter(|_| open.is_none())
        .filter(|row| done.is_none_or(|done| done.at < row.at))
        .filter(|row| !repositories_only(row))
        .map(|row| {
            row.error
                .clone()
                .unwrap_or_else(|| format!("The last change {}.", row.state.as_str()))
        });
    Stand {
        using,
        changing_to,
        repositories_changing: open.is_some() && changing_to.is_none(),
        failed,
        mirrors,
    }
}

/// What the mirrors of this install hold for one distribution.
pub(crate) enum Ready {
    Yes(Vec<Selected>),
    No {
        code: &'static str,
        problem: String,
        add_mirror: bool,
    },
}

/// Why a server cannot use a mirror: a code and its sentence.
type Problem = (&'static str, String);

pub(crate) async fn ready(
    pool: &PgPool,
    distribution: &Distribution,
) -> Result<Ready, sqlx::Error> {
    let mut selected = Vec::new();
    let mut waiting = false;
    for name in distribution.mirror_names() {
        if crate::mirror::store::by_name(pool, name).await?.is_none() {
            let problem = format!(
                "No mirror carries {} yet, so this server keeps its own package sources.",
                distribution.name
            );
            return Ok(Ready::No {
                code: "no_mirror",
                problem,
                add_mirror: true,
            });
        }
        match sources::select(pool, name, CURRENT).await? {
            Ok(found) => selected.push(found),
            Err(_) => waiting = true,
        }
    }
    Ok(if waiting {
        Ready::No {
            code: "copying",
            problem: format!(
                "{} is still being copied. This server can use it after the first sync; until then it keeps its own package sources.",
                distribution.name
            ),
            add_mirror: false,
        }
    } else {
        Ready::Yes(selected)
    })
}

/// The servers among `servers` whose distribution comes from the mirrors
/// now (ADR-0074), for the mirror check of a major upgrade (ADR-0182).
pub(crate) async fn using_mirror(
    pool: impl sqlx::PgExecutor<'_>,
    servers: &[Uuid],
) -> Result<HashSet<Uuid>, sqlx::Error> {
    Ok(histories(pool, servers)
        .await?
        .into_iter()
        .filter(|(_, history)| stand(history).using == Using::Mirror)
        .map(|(id, _)| id)
        .collect())
}

/// The servers among `servers` with an entry of any mirror now, an
/// assigned repository's included: a major upgrade by the distribution's
/// own tool puts their sources back first (ADR-0182).
pub(crate) async fn on_any_mirror(
    pool: impl sqlx::PgExecutor<'_>,
    servers: &[Uuid],
) -> Result<HashSet<Uuid>, sqlx::Error> {
    Ok(histories(pool, servers)
        .await?
        .into_iter()
        .filter(|(_, history)| {
            history.done.as_ref().is_some_and(|row| {
                let spec = row.spec();
                left_by(row).0 == Using::Mirror || !(spec.apt.is_empty() && spec.dnf.is_empty())
            })
        })
        .map(|(id, _)| id)
        .collect())
}

/// Why the mirrors of this install do not serve the catalog's
/// distribution `id` yet; `None` when they do.
pub(crate) async fn mirror_problem(pool: &PgPool, id: &str) -> Result<Option<String>, sqlx::Error> {
    let Some(distribution) = catalog::find(id) else {
        return Ok(Some(format!("MonitorFlow has no mirror for {id}.")));
    };
    Ok(match ready(pool, distribution).await? {
        Ready::Yes(_) => None,
        Ready::No { problem, .. } => Some(problem),
    })
}

/// The command giving `server`, now on `os_version`, the mirrors of that
/// release and its repositories: after a major upgrade (ADR-0182). One
/// whose distribution came from its own sources before keeps them.
/// `Ok(Err(why))` when the mirrors do not carry the release.
pub(crate) async fn after_upgrade(
    pool: &PgPool,
    public_url: Option<&str>,
    key: &ArchiveKey,
    server: Uuid,
    os_version: &str,
) -> Result<Result<Change, String>, sqlx::Error> {
    let Some(wanted) = assign::wanted(pool, &[server]).await?.pop() else {
        return Ok(Err("the server is revoked".into()));
    };
    let base = if apply::permanent(pool, server).await?.is_none() {
        None
    } else {
        let Some(distribution) = catalog::for_os_version(os_version) else {
            return Ok(Err(format!("MonitorFlow has no mirror for {os_version}.")));
        };
        match ready(pool, distribution).await? {
            Ready::Yes(selected) => Some(Base {
                selected,
                mode: Mode::Replace,
            }),
            Ready::No { problem, .. } => return Ok(Err(problem)),
        }
    };
    apply::compose(pool, public_url, Some(key), &wanted, base).await
}

/// Sorts out servers and caches what each distribution holds.
struct Fit<'a> {
    state: &'a ApiState,
    ready: HashMap<&'static str, Ready>,
}

impl<'a> Fit<'a> {
    fn new(state: &'a ApiState) -> Self {
        Self {
            state,
            ready: HashMap::new(),
        }
    }

    /// `(distribution, problem, add_mirror)` of `host`.
    async fn of(
        &mut self,
        host: &Host,
    ) -> Result<(Option<&'static str>, Option<Problem>, bool), sqlx::Error> {
        let keeps = "It keeps its own package sources.";
        if !host.package_updates {
            let problem = format!("Package updates aren't available on this system. {keeps}");
            return Ok((None, Some(("no_package_updates", problem)), false));
        }
        if host.os_family == "windows" {
            let problem = format!("Mirrors carry Linux packages only. {keeps}");
            return Ok((None, Some(("windows", problem)), false));
        }
        let Some(version) = host.os_version.as_deref().filter(|v| !v.is_empty()) else {
            let problem =
                format!("This server hasn't said which distribution it runs, so no mirror matches it. {keeps}");
            return Ok((None, Some(("no_distribution", problem)), false));
        };
        let Some(distribution) = catalog::for_os_version(version) else {
            let problem = format!("MonitorFlow has no mirror for {version}. {keeps}");
            return Ok((None, Some(("no_catalog", problem)), false));
        };
        if self.state.mirrors.is_none() {
            let problem = ("not_enabled", NOT_ENABLED.into());
            return Ok((Some(distribution.name), Some(problem), false));
        }
        if !self.ready.contains_key(distribution.id) {
            let found = ready(&self.state.pool, distribution).await?;
            self.ready.insert(distribution.id, found);
        }
        Ok(match &self.ready[distribution.id] {
            Ready::Yes(_) => (Some(distribution.name), None, false),
            Ready::No {
                code,
                problem,
                add_mirror,
            } => (
                Some(distribution.name),
                Some((*code, problem.clone())),
                *add_mirror,
            ),
        })
    }

    fn selected(&self, host: &Host) -> Option<&[Selected]> {
        let distribution = catalog::for_os_version(host.os_version.as_deref()?)?;
        match self.ready.get(distribution.id)? {
            Ready::Yes(selected) => Some(selected),
            Ready::No { .. } => None,
        }
    }

    /// The status of each of `hosts`.
    async fn statuses(&mut self, hosts: &[Host]) -> Result<Vec<SourcesStatus>, sqlx::Error> {
        let ids: Vec<Uuid> = hosts.iter().map(|h| h.id).collect();
        let histories = histories(&self.state.pool, &ids).await?;
        let campaigns = in_campaigns(&self.state.pool, &ids).await?;
        let mut statuses = Vec::with_capacity(hosts.len());
        for host in hosts {
            let Stand {
                using,
                mirrors,
                changing_to,
                repositories_changing,
                failed,
            } = stand(histories.get(&host.id).unwrap_or(&History::default()));
            let (distribution, problem, add_mirror) = self.of(host).await?;
            statuses.push(SourcesStatus {
                using,
                mirrors,
                changing_to,
                repositories_changing,
                failed,
                campaign: campaigns.contains(&host.id),
                distribution,
                problem_code: problem.as_ref().map(|p| p.0),
                problem: problem.map(|p| p.1),
                add_mirror,
                windows_update_source: host
                    .windows_update_source
                    .as_ref()
                    .filter(|_| host.os_family == "windows")
                    .map(|source| source.0.clone()),
            });
        }
        Ok(statuses)
    }

    /// The command pointing `host`, which [`Self::of`] found ready, at
    /// the mirrors, its repositories with them. Replaces its sources: a
    /// mirror next to the Internet would not be used, and only this works
    /// on a site without Internet.
    async fn change(&self, host: &Host, key: &ArchiveKey) -> Result<Change, ApiError> {
        let selected = self
            .selected(host)
            .ok_or_else(|| ApiError::Conflict(NOT_ENABLED.into()))?;
        let base = Base {
            selected: selected.to_vec(),
            mode: Mode::Replace,
        };
        command_for(self.state, host.id, Some(base), Some(key)).await
    }
}

/// The command leaving `server` with `base` and the repositories assigned
/// to it (ADR-0238). The mirrors' key is read when it needs one and `key`
/// is not given.
pub(super) async fn command_for(
    state: &ApiState,
    server: Uuid,
    base: Option<Base>,
    key: Option<&ArchiveKey>,
) -> Result<Change, ApiError> {
    let wanted = assign::wanted(&state.pool, &[server])
        .await?
        .pop()
        .ok_or_else(|| ApiError::Conflict("the server is revoked".into()))?;
    let read = match (&state.mirrors, key) {
        (Some(mirrors), None) if apply::needs_key(&wanted, base.as_ref()) => {
            Some(signing_key(mirrors).await?)
        }
        _ => None,
    };
    apply::compose(
        &state.pool,
        state.settings.live.mirror_public_url().as_deref(),
        key.or(read.as_ref()),
        &wanted,
        base,
    )
    .await?
    .map_err(ApiError::Conflict)
}

async fn find_host(state: &ApiState, id: Uuid) -> Result<Option<Host>, sqlx::Error> {
    // SQL-safe: interpolates only the constant HOST_COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {HOST_COLUMNS} FROM servers WHERE id = $1 AND revoked_at IS NULL"
    )))
    .bind(id)
    .fetch_optional(&state.pool)
    .await
}

/// `GET /api/servers/{id}/sources`.
pub async fn server(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<SourcesStatus>, ApiError> {
    let host = find_host(&state, parse_id(&id)?).await?;
    authorize(&user, host.as_ref().map(|h| h.site_id), false)?;
    let host = host.ok_or(ApiError::NotFound)?;
    let mut statuses = Fit::new(&state).statuses(&[host]).await?;
    Ok(Json(statuses.remove(0)))
}

/// `POST /api/servers/{id}/sources/use-mirror`: 201 with the command that
/// points the server at the mirrors of its distribution, 409 saying why
/// not.
pub async fn use_mirror(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<CommandDetail>), ApiError> {
    let target = Target::find(&state, &user, &id).await?;
    let host = find_host(&state, target.id)
        .await?
        .ok_or_else(|| ApiError::Conflict("the server is revoked".into()))?;
    let mut fit = Fit::new(&state);
    let hosts = [host];
    let status = fit.statuses(&hosts).await?.remove(0);
    if let Some(refusal) = status.refusal() {
        return Err(ApiError::Conflict(refusal));
    }
    let mirrors = state
        .mirrors
        .as_ref()
        .ok_or_else(|| ApiError::Conflict(NOT_ENABLED.into()))?;
    let key = signing_key(mirrors).await?;
    let (kind, payload) = fit.change(&hosts[0], &key).await?;
    queue(&state, &user, &target, kind, payload, TTL).await
}

async fn site_hosts(state: &ApiState, site: Uuid) -> Result<Vec<Host>, sqlx::Error> {
    // SQL-safe: interpolates only the constant HOST_COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {HOST_COLUMNS} FROM servers
         WHERE site_id = $1 AND revoked_at IS NULL ORDER BY hostname, peer_id"
    )))
    .bind(site)
    .fetch_all(&state.pool)
    .await
}

async fn find_site(state: &ApiState, id: &str) -> Result<Option<Uuid>, ApiError> {
    Ok(sqlx::query_scalar("SELECT id FROM sites WHERE id = $1")
        .bind(parse_id(id)?)
        .fetch_optional(&state.pool)
        .await?)
}

/// `GET /api/sites/{id}/sources`.
pub async fn site(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<SiteSources>, ApiError> {
    let site = authorize(&user, find_site(&state, &id).await?, false)?;
    let hosts = site_hosts(&state, site).await?;
    let statuses = Fit::new(&state).statuses(&hosts).await?;
    let servers = hosts
        .into_iter()
        .zip(statuses)
        .map(|(host, status)| SiteServer {
            id: host.id,
            hostname: host.hostname,
            os_family: host.os_family,
            status,
        })
        .collect();
    Ok(Json(SiteSources { servers }))
}

/// Records the outcome of one server of a site.
fn sort_out(
    change: &mut SiteChange,
    host: &Host,
    result: Result<(), ApiError>,
) -> Result<(), ApiError> {
    match result {
        Ok(()) => change.queued.push(host.id),
        Err(ApiError::Conflict(reason) | ApiError::Invalid(reason)) => {
            change.skipped.push(Skipped {
                id: host.id,
                hostname: host.hostname.clone(),
                reason,
            })
        }
        Err(other) => return Err(other),
    }
    Ok(())
}

/// `POST /api/sites/{id}/sources/use-mirror`: points every server of the
/// site that can use a mirror at the mirrors of its distribution, and
/// says why the others were skipped.
pub async fn site_use_mirror(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<SiteChange>, ApiError> {
    let site = authorize_admin(&user, find_site(&state, &id).await?)?;
    let hosts = site_hosts(&state, site).await?;
    let mut fit = Fit::new(&state);
    let statuses = fit.statuses(&hosts).await?;
    let mut change = SiteChange {
        queued: Vec::new(),
        skipped: Vec::new(),
    };
    let mut key = None;
    for (host, status) in hosts.iter().zip(&statuses) {
        // Already there is what was asked for.
        if status.using == Using::Mirror && status.changing_to.is_none() {
            continue;
        }
        let result = async {
            if let Some(refusal) = status.refusal() {
                return Err(ApiError::Conflict(refusal));
            }
            if key.is_none() {
                let mirrors = state
                    .mirrors
                    .as_ref()
                    .ok_or_else(|| ApiError::Conflict(NOT_ENABLED.into()))?;
                key = Some(signing_key(mirrors).await?);
            }
            let key = key.as_ref().expect("set above");
            let (kind, payload) = fit.change(host, key).await?;
            queue(&state, &user, &host.target(), kind, payload, TTL)
                .await
                .map(drop)
        }
        .await;
        sort_out(&mut change, host, result)?;
    }
    Ok(Json(change))
}

/// `DELETE /api/sites/{id}/sources`: puts back the own sources of every
/// server of the site that uses a mirror, with the repositories assigned
/// to it.
pub async fn site_back(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<SiteChange>, ApiError> {
    let site = authorize_admin(&user, find_site(&state, &id).await?)?;
    let hosts = site_hosts(&state, site).await?;
    let statuses = Fit::new(&state).statuses(&hosts).await?;
    let mut change = SiteChange {
        queued: Vec::new(),
        skipped: Vec::new(),
    };
    for (host, status) in hosts.iter().zip(&statuses) {
        if status.using != Using::Mirror {
            continue;
        }
        let result = async {
            if let Some(busy) = status.busy() {
                return Err(ApiError::Conflict(busy));
            }
            let (kind, payload) = command_for(&state, host.id, None, None).await?;
            queue(&state, &user, &host.target(), kind, payload, TTL)
                .await
                .map(drop)
        }
        .await;
        sort_out(&mut change, host, result)?;
    }
    Ok(Json(change))
}

#[cfg(test)]
mod tests {
    use monitorflow_common::proto::v1::configure_sources::AptRepository;

    use super::*;

    fn row(kind: &str, state: CommandState, at: i64) -> Row {
        let spec = ConfigureSources {
            apt: vec![AptRepository {
                mirror: "debian-12".into(),
                snapshot: CURRENT.into(),
                ..AptRepository::default()
            }],
            ..ConfigureSources::default()
        };
        let at = Timestamp::from_second(at).unwrap();
        Row::of(kind, spec.encode_to_vec(), state, at)
    }

    #[test]
    fn a_server_never_changed_uses_its_own_sources() {
        let own = stand(&History::default());
        assert_eq!(own.using, Using::Own);
        assert!(own.mirrors.is_empty() && own.changing_to.is_none() && own.failed.is_none());
    }

    #[test]
    fn the_last_success_says_where_a_server_stands() {
        let mut history = History {
            done: Some(row(CONFIGURE_SOURCES, CommandState::Succeeded, 10)),
            ..History::default()
        };
        let now = stand(&history);
        assert_eq!(now.using, Using::Mirror);
        assert_eq!(now.mirrors[0].name, "debian-12");

        history.open = Some(row(REVERT_SOURCES, CommandState::Queued, 20));
        assert_eq!(stand(&history).changing_to, Some(Using::Own));

        history.done = Some(row(REVERT_SOURCES, CommandState::Succeeded, 30));
        history.open = None;
        assert_eq!(stand(&history).using, Using::Own);
    }

    #[test]
    fn only_a_failure_after_the_last_success_is_told() {
        let mut failed = row(CONFIGURE_SOURCES, CommandState::Failed, 10);
        failed.error = Some("apt-get update failed".into());
        let mut history = History {
            failed: Some(failed),
            done: None,
            open: None,
        };
        assert_eq!(
            stand(&history).failed.as_deref(),
            Some("apt-get update failed")
        );
        history.done = Some(row(REVERT_SOURCES, CommandState::Succeeded, 20));
        assert_eq!(stand(&history).failed, None);
        history.done = Some(row(REVERT_SOURCES, CommandState::Succeeded, 5));
        history.open = Some(row(CONFIGURE_SOURCES, CommandState::Sent, 30));
        assert_eq!(stand(&history).failed, None);

        history.open = None;
        history.failed = Some(row(CONFIGURE_SOURCES, CommandState::Expired, 10));
        assert_eq!(
            stand(&history).failed.as_deref(),
            Some("The last change expired.")
        );
    }

    /// A `configure_sources` with an assigned repository, next to the
    /// mirrors with `mirrors`.
    fn with_repository(mirrors: bool, state: CommandState, at: i64) -> Row {
        let mut row = row(CONFIGURE_SOURCES, state, at);
        let mut spec = row.spec();
        if !mirrors {
            spec.apt.clear();
        }
        spec.repositories_revision = "r1".into();
        row.payload = spec.encode_to_vec();
        row
    }

    #[test]
    fn additional_repositories_do_not_change_what_a_server_uses() {
        let mut history = History {
            open: Some(with_repository(false, CommandState::Sent, 10)),
            ..History::default()
        };
        let now = stand(&history);
        assert_eq!((now.using, now.changing_to), (Using::Own, None));
        assert!(now.repositories_changing);

        // Added next to the server's own sources, then failing to go.
        history.done = history.open.take();
        history.failed = Some(row(REVERT_SOURCES, CommandState::Failed, 20));
        let now = stand(&history);
        assert_eq!((now.using, now.failed), (Using::Own, None));

        // The mirrors with a repository: a change of mirrors is one still.
        history.open = Some(with_repository(true, CommandState::Queued, 30));
        assert_eq!(stand(&history).changing_to, Some(Using::Mirror));
        history.done = history.open.take();
        let now = stand(&history);
        assert_eq!((now.using, now.mirrors.len()), (Using::Mirror, 1));
        history.failed = Some(row(CONFIGURE_SOURCES, CommandState::Failed, 40));
        assert_eq!(stand(&history).failed, None, "removing the repository");
        history.failed = Some(row(REVERT_SOURCES, CommandState::Failed, 40));
        assert!(stand(&history).failed.is_some(), "leaving the mirrors");
    }

    #[test]
    fn a_status_says_why_not() {
        let mut status = SourcesStatus {
            using: Using::Own,
            mirrors: Vec::new(),
            changing_to: None,
            repositories_changing: false,
            failed: None,
            campaign: false,
            distribution: Some("Debian 12 (bookworm)"),
            problem: None,
            add_mirror: false,
            problem_code: None,
            windows_update_source: None,
        };
        assert_eq!(status.refusal(), None);
        status.problem = Some("no".into());
        assert_eq!(status.refusal().as_deref(), Some("no"));
        status.campaign = true;
        assert!(status.refusal().unwrap().contains("campaign"));
        status.changing_to = Some(Using::Mirror);
        assert!(status.refusal().unwrap().contains("on its way"));
        status.using = Using::Mirror;
        assert!(status.refusal().unwrap().contains("already"));
    }
}
