//! Tags on servers (ADR-0240): the tags each server carries, as the fleet
//! and a server's page list them, and the tags put on it by hand.
//!
//! Putting a tag on a server needs the right to change that server; a
//! customer's tag goes only on that customer's servers (a trigger says so
//! too). Every tag on a server is global or of its customer, so whoever
//! reads the server sees them all.

use std::collections::HashMap;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::access::authorize;
use super::auth::CurrentUser;
use super::sensors::{audit_by, body, parse_id};
use super::servers::ServerView;
use super::{ApiError, ApiState};

/// A tag on a server, as servers list them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct ServerTag {
    pub id: Uuid,
    pub name: String,
    pub color: String,
    /// Put on it by a person.
    pub by_hand: bool,
    /// Put on it by one of the tag's rules.
    pub by_rule: bool,
}

/// Body of `PUT /api/servers/{id}/tags`.
#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[schema(as = ServerTagsRequest)]
#[serde(deny_unknown_fields)]
pub struct ServerTagsRequest {
    /// Every tag put on it by hand; the others put by hand come off. Tags
    /// its rules put stay.
    pub tag_ids: Vec<Uuid>,
}

/// Body of the answer of `PUT /api/servers/{id}/tags`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = ServerTagList)]
pub struct ServerTagList {
    /// By name.
    pub tags: Vec<ServerTag>,
}

/// The tags of the servers `ids`, by server and name.
async fn of_servers(
    db: &mut PgConnection,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<ServerTag>>, sqlx::Error> {
    type Line = (Uuid, Uuid, String, String, bool, bool);
    let lines: Vec<Line> = sqlx::query_as(
        "SELECT st.server_id, t.id, t.name, t.color, st.by_hand, st.by_rule
         FROM server_tags st JOIN tags t ON t.id = st.tag_id
         WHERE st.server_id = ANY($1)
         ORDER BY st.server_id, lower(t.name), t.id",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    let mut by_server: HashMap<Uuid, Vec<ServerTag>> = HashMap::new();
    for (server, id, name, color, by_hand, by_rule) in lines {
        by_server.entry(server).or_default().push(ServerTag {
            id,
            name,
            color,
            by_hand,
            by_rule,
        });
    }
    Ok(by_server)
}

/// Fills in the `tags` of `servers`.
pub(super) async fn fill(state: &ApiState, servers: &mut [ServerView]) -> Result<(), ApiError> {
    if servers.is_empty() {
        return Ok(());
    }
    let ids: Vec<Uuid> = servers.iter().map(|s| s.id).collect();
    let mut conn = state.pool.acquire().await?;
    let mut by_server = of_servers(&mut conn, &ids).await?;
    for server in servers.iter_mut() {
        server.tags = by_server.remove(&server.id).unwrap_or_default();
    }
    Ok(())
}

/// `PUT /api/servers/{id}/tags`: the tags put on it by hand, for operators
/// and above of its site.
pub async fn set(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<ServerTagsRequest>, JsonRejection>,
) -> Result<Json<ServerTagList>, ApiError> {
    let request = body(request)?;
    let id = parse_id(&id)?;
    let mut tx = state.pool.begin().await?;
    let server: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT s.site_id, si.customer_id FROM servers s JOIN sites si ON si.id = s.site_id
         WHERE s.id = $1 AND s.revoked_at IS NULL FOR UPDATE OF s",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    authorize(&user, server.map(|s| s.0), true)?;
    let Some((_, customer)) = server else {
        return Err(ApiError::NotFound);
    };
    let mut wanted = request.tag_ids;
    wanted.sort_unstable();
    wanted.dedup();
    let mut names: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, name FROM tags
         WHERE id = ANY($1) AND (customer_id IS NULL OR customer_id = $2)",
    )
    .bind(&wanted)
    .bind(customer)
    .fetch_all(&mut *tx)
    .await?;
    if let Some(missing) = wanted
        .iter()
        .find(|w| !names.iter().any(|(id, _)| id == *w))
    {
        return Err(ApiError::Invalid(format!(
            "{missing} is not a tag this server can carry."
        )));
    }
    // A tag a rule put as well stays, by its rule.
    sqlx::query(
        "WITH off AS (
             UPDATE server_tags SET by_hand = false
             WHERE server_id = $1 AND by_hand AND by_rule AND NOT (tag_id = ANY($2)))
         DELETE FROM server_tags
         WHERE server_id = $1 AND by_hand AND NOT by_rule AND NOT (tag_id = ANY($2))",
    )
    .bind(id)
    .bind(&wanted)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO server_tags (server_id, tag_id, by_hand)
         SELECT $1, unnest($2::uuid[]), true
         ON CONFLICT (server_id, tag_id) DO UPDATE SET by_hand = true",
    )
    .bind(id)
    .bind(&wanted)
    .execute(&mut *tx)
    .await?;
    names.sort_by_key(|(_, name)| name.to_lowercase());
    let names: Vec<String> = names.into_iter().map(|(_, name)| name).collect();
    audit_by(
        &mut *tx,
        &user,
        "server.tags",
        ("server", &id.to_string()),
        json!({"tag_ids": wanted, "names": names}),
    )
    .await?;
    let tags = of_servers(&mut tx, &[id])
        .await?
        .remove(&id)
        .unwrap_or_default();
    tx.commit().await?;
    Ok(Json(ServerTagList { tags }))
}
