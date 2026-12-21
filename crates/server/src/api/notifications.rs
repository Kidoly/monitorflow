//! Notification channels (ADR-0060): email, webhook, and Slack, Teams or
//! Discord (ADR-0077) destinations, with a test that answers in plain
//! words. Each covers everything, one customer or one site, and an
//! administrator manages exactly the channels of what they administer
//! (ADR-0078): others do not exist for them. The SMTP password, webhook
//! signing secret or chat webhook URL is written, never read back: views
//! say `has_secret`. A webhook's path and query often hold a token, so
//! views show only its origin (ADR-0123).

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use monitorflow_common::redact::Secret;
use monitorflow_common::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use super::access::Scope;
use super::audit::{self, Event};
use super::auth::CurrentUser;
use super::roles::Role;
use super::sensors::{body, parse_id};
use super::{ApiError, ApiState};
use crate::notify::{self, Channel, Coverage, Destination, Dispatcher};
use crate::plugins;

/// Longest accepted secret.
const MAX_SECRET: usize = 1024;

/// A channel as the web interface shows it. Never its secret: a
/// webhook shows only its origin, and `has_secret` says whether a
/// password, signing secret or chat webhook URL is stored.
#[derive(Debug, Clone, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[schema(as = NotificationChannel)]
pub struct ChannelView {
    /// The channel's ID.
    pub id: Uuid,
    /// `email`, `webhook`, `slack`, `teams`, `discord` or `plugin`.
    pub kind: String,
    /// email: `{"host", "port", "username", "from", "to"}`; webhook:
    /// `{"origin"}`, the URL's scheme, host and port (ADR-0123); chat:
    /// `{"name", "host"}`; plugin: `{"plugin", "name", "values"}`, its
    /// secret settings apart (ADR-0103).
    #[schema(value_type = Object)]
    pub settings: Value,
    /// Whether a password, signing secret or chat webhook URL is stored.
    pub has_secret: bool,
    /// The customer it covers, or the customer of the site it covers;
    /// `null` for everything.
    pub customer_id: Option<Uuid>,
    /// Name of `customer_id`; `null` with it.
    pub customer_name: Option<String>,
    /// The site it covers; `null` for a whole customer or everything.
    pub site_id: Option<Uuid>,
    /// Name of `site_id`; `null` with it.
    pub site_name: Option<String>,
    /// When it was added.
    pub created_at: Timestamp,
    /// The last message that went through; `null` before the first.
    pub last_sent_at: Option<Timestamp>,
    /// The last delivery's or test's error, `null` once one works.
    pub last_error: Option<String>,
    /// When `last_error` happened; `null` with it.
    pub last_error_at: Option<Timestamp>,
    /// Hears only follow-up steps that name it, and their resolution
    /// (ADR-0082).
    pub follow_up_only: bool,
    /// Hears only of servers with this tag (ADR-0240); `null` for all it
    /// covers.
    pub tag_id: Option<Uuid>,
    /// Name of `tag_id`; `null` with it.
    pub tag_name: Option<String>,
}

/// Body of `GET /api/notifications/channels`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = NotificationChannelList)]
pub struct ChannelList {
    /// Oldest first.
    pub channels: Vec<ChannelView>,
}

/// Body of `POST /api/notifications/channels` and of `PUT` on one.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = NotificationChannelRequest)]
#[serde(deny_unknown_fields)]
pub struct ChannelRequest {
    /// `email`, `webhook`, `slack`, `teams`, `discord` or `plugin`.
    pub kind: String,
    /// email: `{"host", "port" (587 when absent), "username" (empty
    /// without authentication), "from" (the username when empty), "to"
    /// (1 to 20 addresses)}`; webhook: `{"url"}`, http or https without
    /// a user or password, empty on `PUT` to keep the stored one; chat:
    /// `{"name"}`, at most 80 characters, the URL going in `secret`;
    /// plugin: `{"plugin", "name", "values"}`, without its secret
    /// settings.
    #[schema(value_type = Object)]
    pub settings: Value,
    /// The SMTP password, webhook signing secret or chat webhook URL, or
    /// a plugin's secret settings as a JSON object of strings; at most
    /// 1024 bytes. Write-only: never returned. On `PUT`, absent, `null`
    /// or empty keeps the stored one.
    #[serde(default)]
    pub secret: Option<String>,
    /// The customer to cover; with `site_id` also `null`, everything.
    #[serde(default)]
    pub customer_id: Option<Uuid>,
    /// The site to cover. Not together with `customer_id`.
    #[serde(default)]
    pub site_id: Option<Uuid>,
    /// Only follow-up steps that name it, not every event it covers
    /// (ADR-0082).
    #[serde(default)]
    pub follow_up_only: bool,
    /// Only events about servers with this tag, now and as tags change
    /// (ADR-0240): a global tag, or one of the customer it covers.
    #[serde(default)]
    pub tag_id: Option<Uuid>,
}

/// Body of `POST /api/notifications/channels/{id}/test`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = NotificationChannelTest)]
pub struct TestResult {
    /// Whether the test message went through.
    pub ok: bool,
    /// Why it failed, in plain words; `null` when it went through.
    pub error: Option<String>,
}

/// A webhook's URL is normalized and has no user or password, so its
/// origin is everything before the first `/`, `?` or `#` after `://`.
const VIEW: &str = "SELECT n.id, n.kind,
        CASE WHEN n.kind = 'webhook' THEN jsonb_build_object('origin',
            substring(n.settings->>'url' from '^[a-z]+://[^/?#]+'))
        ELSE n.settings END AS settings,
        n.secret IS NOT NULL AS has_secret,
        coalesce(n.customer_id, s.customer_id) AS customer_id, c.name AS customer_name,
        n.site_id, s.name AS site_name, n.created_at, n.last_sent_at,
        n.last_error, n.last_error_at, n.follow_up_only, n.tag_id, t.name AS tag_name
    FROM notification_channels n
    LEFT JOIN sites s ON s.id = n.site_id
    LEFT JOIN customers c ON c.id = coalesce(n.customer_id, s.customer_id)
    LEFT JOIN tags t ON t.id = n.tag_id";

pub(crate) fn is_global_admin(user: &CurrentUser) -> bool {
    user.administered_customers() == Scope::All
}

/// Whether `user` may see and change what covers `coverage`: everything
/// takes a global administrator, a customer an administrator of it, and a
/// site an administrator of it or of its customer.
pub(super) fn manages(user: &CurrentUser, coverage: Coverage) -> bool {
    match coverage {
        Coverage::Everything => is_global_admin(user),
        Coverage::Customer(id) => user.administered_customers().contains(id),
        Coverage::Site(id) => user.sites_with(Role::Administrator).contains(id),
    }
}

/// Writes `action` on `target`, a kind and an ID, to the audit log as done
/// by `user`; within a request made with an API key the log names the key
/// too ([`audit::record`]).
pub(super) async fn audit_by(
    db: impl PgExecutor<'_>,
    user: &CurrentUser,
    action: &str,
    target: (&str, &str),
    details: Value,
) -> Result<(), sqlx::Error> {
    audit::record(
        db,
        Event {
            actor_kind: "user",
            actor_id: &user.id.to_string(),
            action,
            target: Some(target),
            details,
        },
    )
    .await
}

/// Only administrators reach channels at all; for them a channel they do
/// not manage is 404, like a site they do not read.
pub(super) fn require_administrator(user: &CurrentUser) -> Result<(), ApiError> {
    if user.is_administrator() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

async fn view(db: impl PgExecutor<'_>, id: Uuid) -> Result<ChannelView, ApiError> {
    // SQL-safe: interpolates only the constant VIEW.
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{VIEW} WHERE n.id = $1")))
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or(ApiError::NotFound)
}

/// 400 unless the customer or site `coverage` names exists.
pub(super) async fn check_exists(
    db: impl PgExecutor<'_>,
    coverage: Coverage,
) -> Result<(), ApiError> {
    let unknown = match coverage {
        Coverage::Everything => None,
        Coverage::Customer(id) => Some((
            sqlx::query_scalar("SELECT id FROM customers WHERE id = $1").bind(id),
            "unknown customer",
        )),
        Coverage::Site(id) => Some((
            sqlx::query_scalar("SELECT id FROM sites WHERE id = $1").bind(id),
            "unknown site",
        )),
    };
    if let Some((query, error)) = unknown {
        let exists: Option<Uuid> = query.fetch_optional(db).await?;
        exists.ok_or_else(|| ApiError::Invalid(error.into()))?;
    }
    Ok(())
}

/// A valid request: what it sends to, its secret and what it covers.
struct Valid {
    destination: Destination,
    secret: Option<Secret>,
    coverage: Coverage,
}

/// Checks a request `user` may make; `current` is the channel it edits, if
/// any. Whether `user` manages what it asks to cover comes first and needs
/// no lookup, so a refusal says nothing about which customers and sites
/// exist. A chat channel's secret is its URL: a new one is checked for its
/// service, and an edit without one keeps the stored URL's host, so that
/// [`Destination::same_target`] sees the same place. A webhook edit without
/// a URL keeps the stored one, which views do not show in full.
async fn validate(
    db: impl PgExecutor<'_>,
    user: &CurrentUser,
    request: ChannelRequest,
    current: Option<&Channel>,
) -> Result<Valid, ApiError> {
    let coverage = Coverage::from_columns(request.customer_id, request.site_id)
        .ok_or_else(|| ApiError::Invalid("choose a customer or a site, not both".into()))?;
    if !manages(user, coverage) {
        return Err(ApiError::Forbidden);
    }
    let (destination, secret) = checked(
        &request.kind,
        request.settings,
        request.secret,
        current.map(|c| &c.destination),
    )?;
    check_exists(db, coverage).await?;
    Ok(Valid {
        destination,
        secret: secret.map(Secret::new),
        coverage,
    })
}

/// Refuses the tag `tag` of a channel covering `coverage`: 404 when the
/// user cannot see it, 400 when it is another customer's.
async fn check_tag(
    db: &mut PgConnection,
    user: &CurrentUser,
    coverage: Coverage,
    tag: Uuid,
) -> Result<(), ApiError> {
    let owner = super::tags::reach(&mut *db, user, tag, false).await?;
    let customer = match coverage {
        Coverage::Everything => None,
        Coverage::Customer(id) => Some(id),
        Coverage::Site(id) => {
            sqlx::query_scalar("SELECT customer_id FROM sites WHERE id = $1")
                .bind(id)
                .fetch_optional(&mut *db)
                .await?
        }
    };
    if owner.is_some() && owner != customer {
        return Err(ApiError::Invalid(
            "A channel's tag is a global tag or one of the customer it covers.".into(),
        ));
    }
    Ok(())
}

/// The destination of `kind` and `settings`, trimmed and checked, with
/// the secret to store: `None` keeps the stored one. A chat destination's
/// secret is its URL: a new one is checked for its service, and without
/// one the stored chat URL's host is kept, so that
/// [`Destination::same_target`] sees the same place. An empty webhook URL
/// keeps the stored one (ADR-0123).
pub(crate) fn checked(
    kind: &str,
    mut settings: Value,
    secret: Option<String>,
    current: Option<&Destination>,
) -> Result<(Destination, Option<String>), ApiError> {
    let Some(object) = settings.as_object_mut() else {
        return Err(ApiError::Invalid("settings must be an object".into()));
    };
    object.insert("kind".into(), kind.into());
    let mut destination: Destination = serde_json::from_value(settings)
        .map_err(|error| ApiError::Invalid(format!("invalid {kind} settings: {error}")))?;
    if let (Destination::Webhook(new), Some(Destination::Webhook(stored))) =
        (&mut destination, current)
    {
        if new.url.trim().is_empty() {
            new.url.clone_from(&stored.url);
        }
    }
    let mut destination = destination.normalize().map_err(ApiError::Invalid)?;
    let mut secret = secret.filter(|s| !s.is_empty());
    if secret.as_ref().is_some_and(|s| s.len() > MAX_SECRET) {
        return Err(ApiError::Invalid(format!(
            "the secret is longer than {MAX_SECRET} bytes"
        )));
    }
    if let Some((service, _)) = destination.chat() {
        let host = match (secret.take(), current.and_then(Destination::chat)) {
            (Some(url), _) => {
                let checked = service.check_url(&url).map_err(ApiError::Invalid)?;
                secret = Some(checked.url);
                checked.host
            }
            (None, Some((_, chat))) => chat.host.clone(),
            (None, None) => {
                return Err(ApiError::Invalid(format!(
                    "Paste the {} webhook URL.",
                    service.name()
                )))
            }
        };
        destination = destination.with_chat_host(&host);
    }
    Ok((destination, secret))
}

/// A plugin channel's settings and secret settings checked against the
/// plugin, which must be turned on for what the channel covers (ADR-0103).
/// `secret` is the JSON object of secret settings it will keep.
async fn check_plugin(
    db: impl PgExecutor<'_>,
    destination: &Destination,
    secret: Option<&Secret>,
    coverage: Coverage,
) -> Result<(), ApiError> {
    let Destination::Plugin(plugin) = destination else {
        return Ok(());
    };
    let (customer, site) = coverage.columns();
    let installed = plugins::usable(db, &plugin.plugin, customer, site)
        .await?
        .ok_or_else(|| {
            ApiError::Invalid(format!(
                "The {} plugin is not turned on for what this channel covers.",
                plugin.plugin
            ))
        })?;
    let manifest = &installed.manifest;
    if manifest.kind != monitorflow_plugin::Kind::Channel {
        return Err(ApiError::Invalid(format!(
            "{} is not a channel plugin.",
            plugin.plugin
        )));
    }
    let secrets =
        plugins::channel::secrets(secret.map(Secret::expose)).map_err(ApiError::Invalid)?;
    let is_secret = |key: &String| {
        manifest
            .setting(key)
            .is_some_and(|s| s.kind == monitorflow_plugin::SettingType::Secret)
    };
    if let Some(key) = plugin.values.keys().find(|k| is_secret(k)) {
        return Err(ApiError::Invalid(format!(
            "{key} is a secret setting: send it as the secret."
        )));
    }
    if let Some(key) = secrets.keys().find(|k| !is_secret(k)) {
        return Err(ApiError::Invalid(format!(
            "{key} is not a secret setting of {}.",
            plugin.plugin
        )));
    }
    let mut values = plugin.values.clone();
    values.extend(secrets);
    manifest
        .values(&values)
        .map(drop)
        .map_err(|e| ApiError::Invalid(e.to_string()))
}

/// What the audit keeps of a channel: no secret, and only the host of a
/// webhook, whose path often is one.
fn audited(destination: &Destination, coverage: Coverage) -> Value {
    let target = match destination {
        Destination::Email(email) => json!({
            "host": email.host, "port": email.port, "to": email.to,
        }),
        Destination::Webhook(webhook) => json!({
            "host": Some(crate::integrations::host(&webhook.url)).filter(|h| !h.is_empty()),
        }),
        Destination::Slack(chat) | Destination::Teams(chat) | Destination::Discord(chat) => {
            json!({ "host": chat.host, "name": chat.name })
        }
        // Setting names only: their values may say more than a host.
        Destination::Plugin(plugin) => json!({
            "plugin": plugin.plugin, "name": plugin.name, "settings": plugin.values.keys().collect::<Vec<_>>(),
        }),
    };
    let (customer_id, site_id) = coverage.columns();
    json!({
        "kind": destination.kind(),
        "target": target,
        "customer_id": customer_id,
        "site_id": site_id,
    })
}

async fn record(
    db: impl PgExecutor<'_>,
    user: &CurrentUser,
    action: &str,
    id: Uuid,
    mut details: Value,
    secret_set: bool,
) -> Result<(), ApiError> {
    details["secret_set"] = secret_set.into();
    let target = id.to_string();
    audit_by(db, user, action, ("notification_channel", &target), details).await?;
    Ok(())
}

/// `GET /api/notifications/channels`: the channels `user` manages.
pub async fn list(
    State(state): State<ApiState>,
    user: CurrentUser,
) -> Result<Json<ChannelList>, ApiError> {
    require_administrator(&user)?;
    let (all, customers) = user.administered_customers().bind();
    let (_, sites) = user.sites_with(Role::Administrator).bind();
    // SQL-safe: interpolates only the constant VIEW.
    let channels = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{VIEW} WHERE $1 OR n.customer_id = ANY($2) OR n.site_id = ANY($3)
         ORDER BY n.created_at, n.id"
    )))
    .bind(all)
    .bind(&customers)
    .bind(&sites)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(ChannelList { channels }))
}

/// `POST /api/notifications/channels`: administrators of what it covers;
/// audited as `notification.channel_create`.
pub async fn create(
    State(state): State<ApiState>,
    user: CurrentUser,
    request: Result<Json<ChannelRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<ChannelView>), ApiError> {
    require_administrator(&user)?;
    let request = body(request)?;
    let (follow_up_only, tag) = (request.follow_up_only, request.tag_id);
    let valid = validate(&state.pool, &user, request, None).await?;
    check_plugin(
        &state.pool,
        &valid.destination,
        valid.secret.as_ref(),
        valid.coverage,
    )
    .await?;
    let mut tx = state.pool.begin().await?;
    if let Some(tag) = tag {
        check_tag(&mut tx, &user, valid.coverage, tag).await?;
    }
    let id = notify::insert(
        &mut *tx,
        &valid.destination,
        valid.secret.as_ref(),
        valid.coverage,
        !is_global_admin(&user),
    )
    .await?;
    notify::set_follow_up_only(&mut *tx, id, follow_up_only).await?;
    notify::set_tag(&mut *tx, id, tag).await?;
    let mut details = audited(&valid.destination, valid.coverage);
    details["follow_up_only"] = follow_up_only.into();
    details["tag_id"] = json!(tag);
    record(
        &mut *tx,
        &user,
        "notification.channel_create",
        id,
        details,
        valid.secret.is_some(),
    )
    .await?;
    let view = view(&mut *tx, id).await?;
    tx.commit().await?;
    tracing::info!(user = %user.id, channel = %id, kind = valid.destination.kind(), "added a notification channel");
    Ok((StatusCode::CREATED, Json(view)))
}

/// `PUT /api/notifications/channels/{id}`: administrators of what it covers
/// now and of what it will cover; replaces the settings and coverage, and
/// the secret when one is given; audited as `notification.channel_update`.
///
/// A stored secret stays only with its target, or a customer administrator
/// could point a channel an MSP set up at their own server and receive the
/// MSP's mail password. Whoever changes where a channel sends types it
/// again.
pub async fn update(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<ChannelRequest>, JsonRejection>,
) -> Result<Json<ChannelView>, ApiError> {
    require_administrator(&user)?;
    let id = parse_id(&id)?;
    let request = body(request)?;
    let (follow_up_only, tag) = (request.follow_up_only, request.tag_id);
    let mut tx = state.pool.begin().await?;
    let current = notify::lock(&mut *tx, id)
        .await?
        .filter(|c| manages(&user, c.coverage))
        .ok_or(ApiError::NotFound)?;
    let valid = validate(&mut *tx, &user, request, Some(&current)).await?;
    if let Some(tag) = tag {
        check_tag(&mut tx, &user, valid.coverage, tag).await?;
    }
    // A new chat URL is a new target, though the host may stay the same.
    let new_chat_url = valid.destination.chat().is_some() && valid.secret.is_some();
    let same_target = current.destination.same_target(&valid.destination) && !new_chat_url;
    // A stored secret that does not open (ADR-0125) is still one.
    let stored = current.secret.is_some() || current.secret_error.is_some();
    if !same_target && stored && valid.secret.is_none() {
        return Err(ApiError::Invalid(
            "Enter the password, signing secret or webhook URL again: a saved one stays with the address it was saved for."
                .into(),
        ));
    }
    let kept = valid.secret.as_ref().or(current.secret.as_ref());
    check_plugin(&mut *tx, &valid.destination, kept, valid.coverage).await?;
    // A global administrator's save vouches for the destination; anyone
    // else's leaves it limited, and limits a new one.
    let public_only = !is_global_admin(&user) && (current.public_only || !same_target);
    let found = notify::update(
        &mut *tx,
        id,
        &valid.destination,
        valid.secret.as_ref().map(Some),
        valid.coverage,
        public_only,
    )
    .await?;
    if !found {
        return Err(ApiError::NotFound);
    }
    notify::set_follow_up_only(&mut *tx, id, follow_up_only).await?;
    notify::set_tag(&mut *tx, id, tag).await?;
    let mut details = audited(&valid.destination, valid.coverage);
    details["follow_up_only"] = follow_up_only.into();
    details["tag_id"] = json!(tag);
    record(
        &mut *tx,
        &user,
        "notification.channel_update",
        id,
        details,
        valid.secret.is_some(),
    )
    .await?;
    let view = view(&mut *tx, id).await?;
    tx.commit().await?;
    Ok(Json(view))
}

/// `DELETE /api/notifications/channels/{id}`: administrators of what it
/// covers; 204; audited as `notification.channel_delete`.
pub async fn delete(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    require_administrator(&user)?;
    let id = parse_id(&id)?;
    let mut tx = state.pool.begin().await?;
    let channel = notify::lock(&mut *tx, id)
        .await?
        .filter(|c| manages(&user, c.coverage))
        .ok_or(ApiError::NotFound)?;
    sqlx::query("DELETE FROM notification_channels WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    record(
        &mut *tx,
        &user,
        "notification.channel_delete",
        id,
        json!({ "kind": channel.destination.kind() }),
        false,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/notifications/channels/{id}/test`: administrators of what it
/// covers; sends a test now and answers whether it went through, with the
/// error in plain words. The outcome is also the channel's last status.
pub async fn test(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<TestResult>, ApiError> {
    require_administrator(&user)?;
    let id = parse_id(&id)?;
    let channel = notify::load(&state.pool, id)
        .await?
        .filter(|c| manages(&user, c.coverage))
        .ok_or(ApiError::NotFound)?;
    let dispatcher = Dispatcher::new(state.pool.clone(), state.settings.web_url.clone());
    let result = dispatcher.test(&channel).await?;
    tracing::info!(user = %user.id, channel = %id, ok = result.is_ok(), "tested a notification channel");
    Ok(Json(match result {
        Ok(()) => TestResult {
            ok: true,
            error: None,
        },
        Err(error) => TestResult {
            ok: false,
            error: Some(error.message),
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::{Chat, Email, Webhook};

    #[test]
    fn the_audit_keeps_no_secret_and_only_the_webhook_host() {
        let hook = Destination::Webhook(Webhook {
            url: "https://hooks.slack.com/services/T0/B0/XXXXSECRET".into(),
        });
        let details = audited(&hook, Coverage::Everything).to_string();
        assert!(details.contains("hooks.slack.com"));
        assert!(!details.contains("XXXXSECRET"));
        let mail = Destination::Email(Email {
            host: "smtp.x.io".into(),
            port: 587,
            username: "ops".into(),
            from: "ops@x.io".into(),
            to: vec!["a@x.io".into()],
        });
        let details = audited(&mail, Coverage::Site(Uuid::nil()));
        assert_eq!(details["target"]["to"][0], "a@x.io");
        assert_eq!(details["site_id"], Uuid::nil().to_string());
        assert_eq!(details["customer_id"], Value::Null);
        let chat = Destination::Slack(Chat {
            name: "#ops".into(),
            host: "hooks.slack.com".into(),
        });
        let details = audited(&chat, Coverage::Everything);
        assert_eq!(details["target"]["host"], "hooks.slack.com");
        assert_eq!(details["kind"], "slack");
    }
}
