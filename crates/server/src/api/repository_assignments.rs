//! Repositories assigned to a site or a server (ADR-0238):
//! `/api/sites/{id}/repositories` and `/api/servers/{id}/repositories`.
//! Whoever reads the site reads them, with the state of each on each
//! server; administrators of its customer change them, as they change
//! package sources. A repository of another customer does not exist here.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::access::{authorize, authorize_admin};
use super::auth::CurrentUser;
use super::repositories::visible;
use super::sensors::{body, parse_id};
use super::{ApiError, ApiState};
use crate::repositories::apply::{self, Applied, Context, Status};
use crate::repositories::assign::{self, AssignedTo, Owner};
use crate::repositories::model::{Delivery, Family};
use crate::repositories::store::Repository;

/// Body of a POST.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = AssignRepositoryRequest)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// A repository of the customer, or one shared by every customer.
    pub repository_id: Uuid,
}

/// What a repository is, without its key.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[schema(as = AssignedRepositorySummary)]
pub struct Summary {
    pub repository_id: Uuid,
    pub name: String,
    pub delivery: Delivery,
    pub family: Family,
    pub url: String,
    /// apt suite, or a flat repository's path; empty for dnf.
    pub suite: String,
    pub components: Vec<String>,
    pub key_fingerprint: String,
    /// Whether it has a login.
    pub credentials: bool,
}

impl From<&Repository> for Summary {
    fn from(r: &Repository) -> Self {
        Self {
            repository_id: r.id,
            name: r.name.clone(),
            delivery: r.delivery,
            family: r.family,
            url: r.url.clone(),
            suite: r.suite.clone(),
            components: r.components.clone(),
            key_fingerprint: r.key_fingerprint.clone(),
            credentials: r.credentials,
        }
    }
}

/// Where a repository stands on one server.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[schema(as = RepositoryStatus)]
pub struct StatusView {
    pub state: Applied,
    /// [`Self::message`] as a code, for a client to word in its own
    /// language: `sending`, `campaign`, `offline`, `copying` or `blocked`
    /// (pending); `failed`; `agent_too_old`, `other_family`, `windows` or
    /// `no_package_updates` (impossible). `null` when applied.
    pub code: Option<&'static str>,
    /// Why it is not applied, in a sentence; with `failed`, what the
    /// server answered. `null` when applied.
    pub message: Option<String>,
}

impl From<Status> for StatusView {
    fn from(status: Status) -> Self {
        let (code, message) = status.reason.map(|r| (r.code, r.message)).unzip();
        Self {
            state: status.state,
            code,
            message,
        }
    }
}

/// A repository of a server.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = ServerRepository)]
pub struct ServerRepository {
    #[serde(flatten)]
    pub repository: Summary,
    pub assigned_to: AssignedTo,
    #[serde(flatten)]
    pub status: StatusView,
}

/// A repository no longer assigned that is not off the server yet.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = LeavingRepository)]
pub struct LeavingRepository {
    pub name: String,
    #[serde(flatten)]
    pub status: StatusView,
}

/// A server's repositories.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = ServerRepositories)]
pub struct ServerView {
    /// Its own and its site's, by name.
    pub repositories: Vec<ServerRepository>,
    /// Those on their way out.
    pub leaving: Vec<LeavingRepository>,
}

/// A repository on one server of a site.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = SiteRepositoryServer)]
pub struct SiteServer {
    /// The server.
    pub id: Uuid,
    pub hostname: String,
    #[serde(flatten)]
    pub status: StatusView,
}

/// A repository of a site.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = SiteRepository)]
pub struct SiteRepository {
    #[serde(flatten)]
    pub repository: Summary,
    /// Every enrolled server of the site, by host name.
    pub servers: Vec<SiteServer>,
}

/// A site's repositories.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = SiteRepositories)]
pub struct SiteView {
    /// Those assigned to the site itself, by name.
    pub repositories: Vec<SiteRepository>,
}

/// What applying repositories needs of `state`.
pub(super) fn context(state: &ApiState) -> Context {
    Context {
        pool: state.pool.clone(),
        live: state.settings.live.clone(),
        mirrors: state.mirrors.clone(),
    }
}

/// `(site, customer, revoked)` of the server or site `owner`.
async fn place(state: &ApiState, owner: Owner) -> Result<Option<(Uuid, Uuid)>, sqlx::Error> {
    let (sql, id) = match owner {
        Owner::Site(id) => ("SELECT id, customer_id FROM sites WHERE id = $1", id),
        Owner::Server(id) => (
            "SELECT t.id, t.customer_id FROM servers s JOIN sites t ON t.id = s.site_id
             WHERE s.id = $1 AND s.revoked_at IS NULL",
            id,
        ),
    };
    sqlx::query_as(sql)
        .bind(id)
        .fetch_optional(&state.pool)
        .await
}

/// The servers `owner` stands for.
async fn servers(state: &ApiState, owner: Owner) -> Result<Vec<Uuid>, sqlx::Error> {
    match owner {
        Owner::Server(id) => Ok(vec![id]),
        Owner::Site(id) => {
            sqlx::query_scalar("SELECT id FROM servers WHERE site_id = $1 AND revoked_at IS NULL")
                .bind(id)
                .fetch_all(&state.pool)
                .await
        }
    }
}

async fn server_view(state: &ApiState, id: Uuid) -> Result<ServerView, ApiError> {
    let standing = apply::standings(&state.pool, &[id])
        .await?
        .pop()
        .ok_or(ApiError::NotFound)?;
    let url = state.settings.live.mirror_public_url();
    let (all, leaving) = standing
        .report(&state.pool, url.as_deref(), state.mirrors.is_some())
        .await?;
    Ok(ServerView {
        repositories: all
            .into_iter()
            .map(|(assigned, status)| ServerRepository {
                repository: (&assigned.repository).into(),
                assigned_to: assigned.to,
                status: status.into(),
            })
            .collect(),
        leaving: leaving
            .into_iter()
            .map(|one| LeavingRepository {
                name: one.name,
                status: one.status.into(),
            })
            .collect(),
    })
}

async fn site_view(state: &ApiState, id: Uuid) -> Result<SiteView, ApiError> {
    let mut repositories: Vec<SiteRepository> = assign::of(&state.pool, Owner::Site(id))
        .await?
        .iter()
        .map(|repository| SiteRepository {
            repository: repository.into(),
            servers: Vec::new(),
        })
        .collect();
    if repositories.is_empty() {
        return Ok(SiteView { repositories });
    }
    let servers = servers(state, Owner::Site(id)).await?;
    let url = state.settings.live.mirror_public_url();
    for standing in apply::standings(&state.pool, &servers).await? {
        let (all, _) = standing
            .report(&state.pool, url.as_deref(), state.mirrors.is_some())
            .await?;
        for (assigned, status) in all {
            let row = repositories
                .iter_mut()
                .find(|r| r.repository.repository_id == assigned.repository.id);
            if let Some(row) = row {
                row.servers.push(SiteServer {
                    id: standing.wanted.host.id,
                    hostname: standing.wanted.host.hostname.clone(),
                    status: status.into(),
                });
            }
        }
    }
    Ok(SiteView { repositories })
}

/// `owner` once `user` administers its customer.
async fn administered(
    state: &ApiState,
    user: &CurrentUser,
    owner: Owner,
) -> Result<Uuid, ApiError> {
    let place = place(state, owner).await?;
    authorize_admin(user, place.map(|p| p.0))?;
    Ok(place.ok_or(ApiError::NotFound)?.1)
}

/// Assigns the repository of `request` to `owner` and sends it.
async fn add(
    state: &ApiState,
    user: &CurrentUser,
    owner: Owner,
    request: Result<Json<Request>, JsonRejection>,
) -> Result<(), ApiError> {
    let customer = administered(state, user, owner).await?;
    let request = body(request)?;
    let repository = visible(state, user, &request.repository_id.to_string()).await?;
    if repository.customer_id.is_some_and(|c| c != customer) {
        return Err(ApiError::Invalid(
            "this repository belongs to another customer".into(),
        ));
    }
    if let Owner::Server(id) = owner {
        let wanted = assign::wanted(&state.pool, &[id])
            .await?
            .pop()
            .ok_or(ApiError::NotFound)?;
        if let Some(reason) = wanted.host.refuses(&repository) {
            return Err(ApiError::Conflict(reason.message));
        }
    }
    let mut tx = state.pool.begin().await?;
    assign::assign(&mut tx, owner, &repository, user.id)
        .await?
        .map_err(ApiError::Conflict)?;
    tx.commit().await?;
    tracing::info!(user = %user.id, repository = %repository.id, ?owner, "repository assigned");
    send(state, user, owner, false).await
}

async fn remove(
    state: &ApiState,
    user: &CurrentUser,
    owner: Owner,
    repository: &str,
) -> Result<StatusCode, ApiError> {
    administered(state, user, owner).await?;
    let repository = visible(state, user, repository).await?;
    let mut tx = state.pool.begin().await?;
    if !assign::unassign(&mut tx, owner, &repository, user.id).await? {
        return Err(ApiError::NotFound);
    }
    tx.commit().await?;
    tracing::info!(user = %user.id, repository = %repository.id, ?owner, "repository unassigned");
    send(state, user, owner, false).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Queues what the servers of `owner` need now.
async fn send(
    state: &ApiState,
    user: &CurrentUser,
    owner: Owner,
    again: bool,
) -> Result<(), ApiError> {
    let servers = servers(state, owner).await?;
    apply::apply(&context(state), Some(&servers), Some(user.id), again).await?;
    Ok(())
}

/// `GET /api/servers/{id}/repositories`.
pub async fn server(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<ServerView>, ApiError> {
    let id = parse_id(&id)?;
    let place = place(&state, Owner::Server(id)).await?;
    authorize(&user, place.map(|p| p.0), false)?;
    Ok(Json(server_view(&state, id).await?))
}

/// `POST /api/servers/{id}/repositories`.
pub async fn add_server(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<Request>, JsonRejection>,
) -> Result<(StatusCode, Json<ServerView>), ApiError> {
    let id = parse_id(&id)?;
    add(&state, &user, Owner::Server(id), request).await?;
    Ok((StatusCode::CREATED, Json(server_view(&state, id).await?)))
}

/// `DELETE /api/servers/{id}/repositories/{repository_id}`.
pub async fn remove_server(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path((id, repository)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    remove(&state, &user, Owner::Server(parse_id(&id)?), &repository).await
}

/// `POST /api/servers/{id}/repositories/apply`.
pub async fn apply_server(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<ServerView>, ApiError> {
    let id = parse_id(&id)?;
    let owner = Owner::Server(id);
    administered(&state, &user, owner).await?;
    send(&state, &user, owner, true).await?;
    Ok(Json(server_view(&state, id).await?))
}

/// `GET /api/sites/{id}/repositories`.
pub async fn site(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<SiteView>, ApiError> {
    let id = parse_id(&id)?;
    let place = place(&state, Owner::Site(id)).await?;
    authorize(&user, place.map(|p| p.0), false)?;
    Ok(Json(site_view(&state, id).await?))
}

/// `POST /api/sites/{id}/repositories`.
pub async fn add_site(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<Request>, JsonRejection>,
) -> Result<(StatusCode, Json<SiteView>), ApiError> {
    let id = parse_id(&id)?;
    add(&state, &user, Owner::Site(id), request).await?;
    Ok((StatusCode::CREATED, Json(site_view(&state, id).await?)))
}

/// `DELETE /api/sites/{id}/repositories/{repository_id}`.
pub async fn remove_site(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path((id, repository)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    remove(&state, &user, Owner::Site(parse_id(&id)?), &repository).await
}

/// `POST /api/sites/{id}/repositories/apply`.
pub async fn apply_site(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<SiteView>, ApiError> {
    let id = parse_id(&id)?;
    let owner = Owner::Site(id);
    administered(&state, &user, owner).await?;
    send(&state, &user, owner, true).await?;
    Ok(Json(site_view(&state, id).await?))
}
