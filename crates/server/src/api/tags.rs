//! Tags on servers and devices (ADR-0240): made by global administrators
//! (global tags) or by administrators of a customer as a whole (its own),
//! put on servers by hand ([`super::server_tags`]) or by rules
//! ([`super::tag_rules`]).
//!
//! A user sees the global tags and those of the customers whose sites it
//! reads; rules only where it manages the tag, since a global tag's rule
//! may name any site.

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use monitorflow_common::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::access::Scope;
use super::auth::CurrentUser;
use super::sensors::{audit_by, body, parse_id};
use super::tag_rules::{self, Rule};
use super::{ApiError, ApiState};

/// The colours a tag may have, drawn by the web interface in both themes.
pub const COLORS: [&str; 8] = [
    "gray", "blue", "teal", "green", "yellow", "orange", "red", "purple",
];
/// Longest name of a tag.
pub const MAX_NAME: usize = 64;
const MAX_DESCRIPTION: usize = 500;

/// Query string of `GET /api/tags`.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct ListParams {
    /// Only the tags that may go on this customer's servers: the global
    /// ones and its own.
    pub customer_id: Option<Uuid>,
}

/// Body of `POST /api/tags` and `PUT /api/tags/{id}`; a change replaces
/// every field but the customer.
#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[schema(as = TagRequest)]
#[serde(deny_unknown_fields)]
pub struct TagRequest {
    /// The customer it belongs to; absent or `null` for a global tag,
    /// which only global administrators make. A change keeps it.
    #[serde(default)]
    pub customer_id: Option<Uuid>,
    /// 1 to 64 characters, unique without case among the tags a server of
    /// its customer may carry.
    pub name: String,
    /// `gray` (the default), `blue`, `teal`, `green`, `yellow`, `orange`,
    /// `red` or `purple`.
    #[serde(default = "gray")]
    pub color: String,
    /// At most 500 characters.
    #[serde(default)]
    pub description: String,
    /// 0 to 100, 50 by default: when two tags of a server set the same
    /// check or threshold, the higher priority wins, then the first name.
    #[serde(default = "fifty")]
    pub priority: u8,
    /// Up to 20; none for a tag put by hand only.
    #[serde(default)]
    pub rules: Vec<Rule>,
}

fn gray() -> String {
    "gray".into()
}

fn fifty() -> u8 {
    50
}

/// One tag.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = Tag)]
pub struct TagView {
    pub id: Uuid,
    /// `null` for a global tag.
    pub customer_id: Option<Uuid>,
    pub customer_name: Option<String>,
    pub name: String,
    pub color: String,
    pub description: String,
    pub priority: u8,
    /// Its rules, for those who manage it; `null` for others.
    pub rules: Option<Vec<Rule>>,
    /// The servers and devices carrying it, among those the user reads.
    pub server_count: i64,
    /// Whether this user manages it.
    pub can_change: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// Body of `GET /api/tags`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = TagList)]
pub struct TagList {
    /// Global tags first, then by name.
    pub tags: Vec<TagView>,
}

/// A request checked, ready to store.
#[derive(Debug, Clone, PartialEq)]
struct Valid {
    name: String,
    color: String,
    description: String,
    priority: i16,
    rules: Vec<Rule>,
}

/// What `request` says, or why not, before looking at the database.
fn shape(request: &TagRequest) -> Result<Valid, String> {
    let name = request.name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(format!(
            "Give the tag a name of 1 to {MAX_NAME} characters."
        ));
    }
    if !COLORS.contains(&request.color.as_str()) {
        return Err(format!("The colour is one of {}.", COLORS.join(", ")));
    }
    if request.description.chars().count() > MAX_DESCRIPTION {
        return Err(format!(
            "Keep the description under {MAX_DESCRIPTION} characters."
        ));
    }
    if request.priority > 100 {
        return Err("The priority is 0 to 100.".into());
    }
    Ok(Valid {
        name: name.to_owned(),
        color: request.color.clone(),
        description: request.description.trim().to_owned(),
        priority: i16::from(request.priority),
        rules: tag_rules::checked(&request.rules)?,
    })
}

/// Whether `user` manages the tags of `customer`, or the global ones.
pub(super) fn manages(user: &CurrentUser, customer: Option<Uuid>) -> bool {
    let administered = user.administered_customers();
    match customer {
        None => administered == Scope::All,
        Some(customer) => administered.contains(customer),
    }
}

/// The customers whose tags `user` sees: those granted as a whole and
/// those of the sites it reads.
async fn seen_customers(db: &mut PgConnection, user: &CurrentUser) -> Result<Scope, ApiError> {
    if !user.can_read() {
        return Err(ApiError::Forbidden);
    }
    if user.readable_sites() == Scope::All {
        return Ok(Scope::All);
    }
    let (_, sites) = user.readable_sites().bind();
    let mut customers: Vec<Uuid> =
        sqlx::query_scalar("SELECT DISTINCT customer_id FROM sites WHERE id = ANY($1)")
            .bind(&sites)
            .fetch_all(&mut *db)
            .await?;
    if let Scope::Only(granted) = user.visible_customers() {
        customers.extend(granted);
    }
    customers.sort_unstable();
    customers.dedup();
    Ok(Scope::Only(customers))
}

/// The customer a new tag is for, checked: 403 for a global tag but for
/// global administrators, 404 for a customer the user does not see, 403
/// for one it only reads.
pub(super) async fn owner_of(
    db: &mut PgConnection,
    user: &CurrentUser,
    customer: Option<Uuid>,
) -> Result<Option<Uuid>, ApiError> {
    let seen = seen_customers(db, user).await?;
    if let Some(customer) = customer {
        let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM customers WHERE id = $1")
            .bind(customer)
            .fetch_optional(&mut *db)
            .await?;
        if exists.is_none() || !seen.contains(customer) {
            return Err(ApiError::NotFound);
        }
    }
    if !manages(user, customer) {
        return Err(ApiError::Forbidden);
    }
    Ok(customer)
}

/// 409 when a tag a server of `customer` may carry already has `name`:
/// one of the customer, a global one, or for a global tag any tag.
async fn check_name(
    db: &mut PgConnection,
    id: Option<Uuid>,
    customer: Option<Uuid>,
    name: &str,
) -> Result<(), ApiError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('tag:' || lower($1)))")
        .bind(name)
        .execute(&mut *db)
        .await?;
    let taken: Option<bool> = sqlx::query_scalar(
        "SELECT customer_id IS NULL FROM tags
         WHERE lower(name) = lower($1) AND id IS DISTINCT FROM $2
           AND (customer_id IS NULL OR $3::uuid IS NULL OR customer_id = $3)
         LIMIT 1",
    )
    .bind(name)
    .bind(id)
    .bind(customer)
    .fetch_optional(&mut *db)
    .await?;
    match taken {
        Some(true) => Err(ApiError::Conflict(format!(
            "There is already a global tag named {name}."
        ))),
        Some(false) => Err(ApiError::Conflict(format!(
            "There is already a tag named {name}."
        ))),
        None => Ok(()),
    }
}

type Row = (
    Uuid,
    Option<Uuid>,
    Option<String>,
    String,
    String,
    String,
    i16,
    Timestamp,
    Timestamp,
    i64,
);

const SELECT: &str = "SELECT t.id, t.customer_id, c.name, t.name, t.color, t.description,
        t.priority, t.created_at, t.updated_at,
        (SELECT count(*) FROM server_tags st JOIN servers s ON s.id = st.server_id
         WHERE st.tag_id = t.id AND s.revoked_at IS NULL AND ($1 OR s.site_id = ANY($2)))
    FROM tags t LEFT JOIN customers c ON c.id = t.customer_id";

async fn views(
    db: &mut PgConnection,
    user: &CurrentUser,
    rows: Vec<Row>,
) -> Result<Vec<TagView>, ApiError> {
    let managed: Vec<Uuid> = rows
        .iter()
        .filter(|r| manages(user, r.1))
        .map(|r| r.0)
        .collect();
    let rules = tag_rules::of_tags(db, &managed).await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let can_change = managed.contains(&r.0);
            TagView {
                rules: can_change.then(|| {
                    rules
                        .iter()
                        .filter(|(tag, _)| *tag == r.0)
                        .map(|(_, rule)| rule.clone())
                        .collect()
                }),
                can_change,
                id: r.0,
                customer_id: r.1,
                customer_name: r.2,
                name: r.3,
                color: r.4,
                description: r.5,
                priority: u8::try_from(r.6).unwrap_or(50),
                created_at: r.7,
                updated_at: r.8,
                server_count: r.9,
            }
        })
        .collect())
}

/// `GET /api/tags`: the global tags and those of the customers the user
/// sees, global ones first, then by name.
pub async fn list(
    State(state): State<ApiState>,
    user: CurrentUser,
    params: Result<Query<ListParams>, QueryRejection>,
) -> Result<Json<TagList>, ApiError> {
    let Query(params) = params.map_err(|r| ApiError::Invalid(r.body_text()))?;
    let mut conn = state.pool.acquire().await?;
    let seen = seen_customers(&mut conn, &user).await?;
    if let Some(customer) = params.customer_id {
        if !seen.contains(customer) {
            return Err(ApiError::NotFound);
        }
    }
    let (all_sites, sites) = user.readable_sites().bind();
    let (all_customers, customers) = seen.bind();
    // SQL-safe: interpolates only the constant SELECT.
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT}
         WHERE (t.customer_id IS NULL OR $3 OR t.customer_id = ANY($4))
           AND ($5::uuid IS NULL OR t.customer_id IS NULL OR t.customer_id = $5)
         ORDER BY t.customer_id IS NOT NULL, lower(t.name), t.id"
    )))
    .bind(all_sites)
    .bind(&sites)
    .bind(all_customers)
    .bind(&customers)
    .bind(params.customer_id)
    .fetch_all(&mut *conn)
    .await?;
    let tags = views(&mut conn, &user, rows).await?;
    Ok(Json(TagList { tags }))
}

/// The tag `id` as `user` sees it, or 404.
async fn one(db: &mut PgConnection, user: &CurrentUser, id: Uuid) -> Result<TagView, ApiError> {
    let (all_sites, sites) = user.readable_sites().bind();
    // SQL-safe: interpolates only the constant SELECT.
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{SELECT} WHERE t.id = $3")))
        .bind(all_sites)
        .bind(&sites)
        .bind(id)
        .fetch_all(&mut *db)
        .await?;
    views(db, user, rows).await?.pop().ok_or(ApiError::NotFound)
}

/// The customer of the tag `id` if the user sees it, or 404; with
/// `manage`, 403 unless the user manages it.
async fn visible(
    db: &mut PgConnection,
    user: &CurrentUser,
    id: &str,
    manage: bool,
) -> Result<(Uuid, Option<Uuid>), ApiError> {
    let id = parse_id(id)?;
    Ok((id, reach(db, user, id, manage).await?))
}

/// The customer of the tag `id`, `None` for a global one, if `user` sees
/// it, or 404; with `manage`, 403 unless the user manages it. What the
/// rows of a tag, its checks and thresholds, are read and changed with.
pub(super) async fn reach(
    db: &mut PgConnection,
    user: &CurrentUser,
    id: Uuid,
    manage: bool,
) -> Result<Option<Uuid>, ApiError> {
    let seen = seen_customers(db, user).await?;
    let owner: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT customer_id FROM tags WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut *db)
            .await?;
    match owner {
        Some(customer) if customer.is_none_or(|c| seen.contains(c)) => {
            if manage && !manages(user, customer) {
                Err(ApiError::Forbidden)
            } else {
                Ok(customer)
            }
        }
        _ => Err(ApiError::NotFound),
    }
}

/// `GET /api/tags/{id}`.
pub async fn get(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<TagView>, ApiError> {
    let mut conn = state.pool.acquire().await?;
    let (id, _) = visible(&mut conn, &user, &id, false).await?;
    Ok(Json(one(&mut conn, &user, id).await?))
}

/// Writes the fields and rules of the tag `id`.
async fn store(db: &mut PgConnection, id: Uuid, valid: &Valid) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE tags SET name = $2, color = $3, description = $4, priority = $5,
                updated_at = now()
         WHERE id = $1",
    )
    .bind(id)
    .bind(&valid.name)
    .bind(&valid.color)
    .bind(&valid.description)
    .bind(valid.priority)
    .execute(&mut *db)
    .await?;
    tag_rules::store(db, id, &valid.rules).await?;
    Ok(())
}

fn audited(customer: Option<Uuid>, valid: &Valid) -> serde_json::Value {
    json!({
        "customer_id": customer,
        "name": valid.name,
        "color": valid.color,
        "priority": valid.priority,
        "rules": valid.rules,
    })
}

/// `POST /api/tags`.
pub async fn create(
    State(state): State<ApiState>,
    user: CurrentUser,
    request: Result<Json<TagRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<TagView>), ApiError> {
    let request = body(request)?;
    let mut tx = state.pool.begin().await?;
    let customer = owner_of(&mut tx, &user, request.customer_id).await?;
    let valid = shape(&request).map_err(ApiError::Invalid)?;
    tag_rules::check_sites(&mut tx, &user, customer, &valid.rules).await?;
    check_name(&mut tx, None, customer, &valid.name).await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO tags (customer_id, name, created_by) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(customer)
    .bind(&valid.name)
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;
    store(&mut tx, id, &valid).await?;
    audit_by(
        &mut *tx,
        &user,
        "tag.create",
        ("tag", &id.to_string()),
        audited(customer, &valid),
    )
    .await?;
    let view = one(&mut tx, &user, id).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(view)))
}

/// `PUT /api/tags/{id}`: every field but its customer.
pub async fn update(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<TagRequest>, JsonRejection>,
) -> Result<Json<TagView>, ApiError> {
    let request = body(request)?;
    let mut tx = state.pool.begin().await?;
    let (id, customer) = visible(&mut tx, &user, &id, true).await?;
    if request.customer_id.is_some() && request.customer_id != customer {
        return Err(ApiError::Invalid(
            "A tag stays with its customer; make a new one instead.".into(),
        ));
    }
    let valid = shape(&request).map_err(ApiError::Invalid)?;
    tag_rules::check_sites(&mut tx, &user, customer, &valid.rules).await?;
    check_name(&mut tx, Some(id), customer, &valid.name).await?;
    store(&mut tx, id, &valid).await?;
    audit_by(
        &mut *tx,
        &user,
        "tag.update",
        ("tag", &id.to_string()),
        audited(customer, &valid),
    )
    .await?;
    let view = one(&mut tx, &user, id).await?;
    tx.commit().await?;
    Ok(Json(view))
}

/// `DELETE /api/tags/{id}`: it comes off every server.
pub async fn remove(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let mut tx = state.pool.begin().await?;
    let (id, customer) = visible(&mut tx, &user, &id, true).await?;
    // Locked first, so no rule can name it meanwhile.
    sqlx::query("SELECT 1 FROM tags WHERE id = $1 FOR UPDATE")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let followers = crate::tags::followers(&mut *tx, id).await?;
    if !followers.is_empty() {
        return Err(ApiError::Conflict(format!(
            "The tag is in use by {}: change or remove them first.",
            followers.join(", ")
        )));
    }
    let name: String = sqlx::query_scalar("DELETE FROM tags WHERE id = $1 RETURNING name")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    audit_by(
        &mut *tx,
        &user,
        "tag.delete",
        ("tag", &id.to_string()),
        json!({"customer_id": customer, "name": name}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> TagRequest {
        TagRequest {
            customer_id: None,
            name: " databases ".into(),
            color: "blue".into(),
            description: String::new(),
            priority: 50,
            rules: vec![Rule {
                software: Some(" postgresql* ".into()),
                ..Rule::default()
            }],
        }
    }

    #[test]
    fn a_sensible_request_is_trimmed() {
        let valid = shape(&request()).unwrap();
        assert_eq!(valid.name, "databases");
        assert_eq!(valid.rules[0].software.as_deref(), Some("postgresql*"));
        assert_eq!(valid.priority, 50);
    }

    #[test]
    fn requests_that_say_nothing_sensible() {
        for bad in [
            TagRequest {
                name: "  ".into(),
                ..request()
            },
            TagRequest {
                name: "x".repeat(65),
                ..request()
            },
            TagRequest {
                name: "a\tb".into(),
                ..request()
            },
            TagRequest {
                color: "pink".into(),
                ..request()
            },
            TagRequest {
                priority: 101,
                ..request()
            },
            TagRequest {
                description: "x".repeat(501),
                ..request()
            },
            TagRequest {
                rules: vec![Rule::default()],
                ..request()
            },
        ] {
            assert!(shape(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_global_administrators_manage_global_tags() {
        use crate::api::access::Access;
        let nobody = CurrentUser::for_tests(Access::default());
        assert!(!manages(&nobody, None));
        assert!(!manages(&nobody, Some(Uuid::from_u128(1))));
    }
}
