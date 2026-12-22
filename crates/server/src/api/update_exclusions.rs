//! Package exclusions of a site or a server (ADR-0237):
//! `/api/sites/{id}/update-exclusions` and
//! `/api/servers/{id}/update-exclusions`. Whoever reads the site reads
//! them; administrators of its customer change them, as they queue updates
//! (ADR-0029). A change is audited with what it added and removed.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::access::{authorize, authorize_admin};
use super::audit;
use super::auth::CurrentUser;
use super::sensors::{body, parse_id};
use super::{ApiError, ApiState};
use crate::exclusions::{self, Owner, Rule};

/// Body of a PUT: the whole list.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = UpdateExclusionsRequest)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// At most 200, each once; an empty list removes them all.
    pub exclusions: Vec<Rule>,
}

/// A site's exclusions.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = SiteUpdateExclusions)]
pub struct SiteView {
    /// By manager and pattern.
    pub exclusions: Vec<Rule>,
}

/// A server's exclusions, and its site's, which apply to it as well.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = ServerUpdateExclusions)]
pub struct ServerView {
    /// The server's own, by manager and pattern.
    pub exclusions: Vec<Rule>,
    /// Its site's, changed on the site.
    pub site_exclusions: Vec<Rule>,
}

/// The rules of `request`, checked, without twins and in order.
fn checked(request: Request) -> Result<Vec<Rule>, ApiError> {
    exclusions::check(&request.exclusions).map_err(ApiError::Invalid)?;
    let mut rules = request.exclusions;
    rules.sort();
    Ok(rules)
}

/// `GET /api/sites/{id}/update-exclusions`.
pub async fn site(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<SiteView>, ApiError> {
    let id = parse_id(&id)?;
    let site: Option<Uuid> = sqlx::query_scalar("SELECT id FROM sites WHERE id = $1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await?;
    authorize(&user, site, false)?;
    let exclusions = exclusions::of(&state.pool, Owner::Site(id)).await?;
    Ok(Json(SiteView { exclusions }))
}

/// `PUT /api/sites/{id}/update-exclusions`.
pub async fn set_site(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<Request>, JsonRejection>,
) -> Result<Json<SiteView>, ApiError> {
    let id = parse_id(&id)?;
    let mut tx = state.pool.begin().await?;
    let site: Option<Uuid> = sqlx::query_scalar("SELECT id FROM sites WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    authorize_admin(&user, site)?;
    let rules = checked(body(request)?)?;
    let change = exclusions::replace(&mut tx, Owner::Site(id), &rules).await?;
    record(&mut tx, &user, "site", id, &change).await?;
    tx.commit().await?;
    Ok(Json(SiteView { exclusions: rules }))
}

/// `GET /api/servers/{id}/update-exclusions`.
pub async fn server(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<ServerView>, ApiError> {
    let id = parse_id(&id)?;
    let site = super::sensors::site_of_server(&state.pool, id).await?;
    let site = authorize(&user, site, false)?;
    let exclusions = exclusions::of(&state.pool, Owner::Server(id)).await?;
    let site_exclusions = exclusions::of(&state.pool, Owner::Site(site)).await?;
    Ok(Json(ServerView {
        exclusions,
        site_exclusions,
    }))
}

/// `PUT /api/servers/{id}/update-exclusions`.
pub async fn set_server(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<Request>, JsonRejection>,
) -> Result<Json<ServerView>, ApiError> {
    let id = parse_id(&id)?;
    let mut tx = state.pool.begin().await?;
    let site: Option<Uuid> =
        sqlx::query_scalar("SELECT site_id FROM servers WHERE id = $1 FOR NO KEY UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let site = authorize_admin(&user, site)?;
    let rules = checked(body(request)?)?;
    let change = exclusions::replace(&mut tx, Owner::Server(id), &rules).await?;
    record(&mut tx, &user, "server", id, &change).await?;
    let site_exclusions = exclusions::of(&mut *tx, Owner::Site(site)).await?;
    tx.commit().await?;
    Ok(Json(ServerView {
        exclusions: rules,
        site_exclusions,
    }))
}

/// Audits `change` of the `kind` (`site` or `server`) `id`, when it
/// changed anything.
async fn record(
    tx: &mut sqlx::PgConnection,
    user: &CurrentUser,
    kind: &str,
    id: Uuid,
    change: &exclusions::Change,
) -> Result<(), sqlx::Error> {
    if change.is_empty() {
        return Ok(());
    }
    audit::by_user(
        &mut *tx,
        user.id,
        &format!("{kind}.update_exclusions"),
        Some((kind, &id.to_string())),
        json!({"added": change.added, "removed": change.removed}),
    )
    .await?;
    tracing::info!(
        user = %user.id,
        %kind,
        %id,
        added = change.added.len(),
        removed = change.removed.len(),
        "package exclusions changed"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_checked_and_sorted() {
        let request: Request = serde_json::from_value(json!({"exclusions": [
            {"manager": "snap", "pattern": "core*"},
            {"manager": "os", "pattern": "linux-image-*"},
        ]}))
        .unwrap();
        let rules = checked(request).unwrap();
        assert_eq!(
            rules,
            [Rule::new("os", "linux-image-*"), Rule::new("snap", "core*")]
        );
        let twice: Request = serde_json::from_value(json!({"exclusions": [
            {"manager": "os", "pattern": "bash"},
            {"manager": "os", "pattern": "bash"},
        ]}))
        .unwrap();
        assert!(matches!(checked(twice), Err(ApiError::Invalid(_))));
        for bad in [
            json!({}),
            json!({"exclusions": [{"manager": "os"}]}),
            json!({"exclusions": [{"manager": "os", "pattern": "a", "site": 1}]}),
            json!({"exclusions": [], "extra": true}),
        ] {
            assert!(serde_json::from_value::<Request>(bad).is_err());
        }
    }
}
