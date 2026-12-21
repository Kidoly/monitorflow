//! Package repositories (ADR-0238): listing, adding, changing and
//! removing apt and dnf repositories with their signing key and optional
//! login, and reading a key before anyone trusts it. A direct repository
//! belongs to one customer, whose administrators change it; one copied by
//! a mirror is shared by every customer (`customer_id` null) and only
//! global administrators change it. Anyone who sees a customer sees the
//! shared repositories and that customer's. Credentials are never
//! returned.

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use monitorflow_common::openpgp::{self, PublicKey, MAX_KEY_BYTES};
use monitorflow_common::time::Timestamp;
use serde::{Deserialize, Deserializer, Serialize};
use uuid::Uuid;

use super::auth::CurrentUser;
use super::sensors::{body, parse_id};
use super::server_update::require_global_admin;
use super::{ApiError, ApiState};
use crate::notify::send;
use crate::repositories::model::{
    slug_from, validate_url, Credentials, Delivery, Family, KeyRequest, Source,
};
use crate::repositories::store::{self, Changes, New, Repository, StoreError};
use crate::repositories::templates::{self, Template};

/// A repository's signing key.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = RepositoryKey)]
pub struct KeyView {
    /// Uppercase hex of the primary key: compare it with the vendor's.
    pub fingerprint: String,
    /// Who the key says it belongs to.
    pub user_ids: Vec<String>,
    /// The key, armored, as servers get it.
    pub armored: String,
}

impl From<PublicKey> for KeyView {
    fn from(key: PublicKey) -> Self {
        Self {
            fingerprint: key.fingerprint,
            user_ids: key.user_ids,
            armored: key.armored,
        }
    }
}

/// One repository, without its login.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = Repository)]
pub struct View {
    pub id: Uuid,
    /// The customer of a direct repository; `null` for one copied by a
    /// mirror, shared by every customer.
    pub customer_id: Option<Uuid>,
    pub name: String,
    /// Names its files on servers (`monitorflow-<slug>`); never changes.
    pub slug: String,
    pub delivery: Delivery,
    pub family: Family,
    pub url: String,
    /// apt suite, or a flat repository's path ending with `/`; empty for
    /// dnf.
    pub suite: String,
    pub components: Vec<String>,
    /// Empty: every architecture the server has.
    pub architectures: Vec<String>,
    pub key: KeyView,
    /// Whether it has a login. The login itself is never returned.
    pub credentials: bool,
    /// The template it was filled from.
    pub template: Option<String>,
    /// The mirror copying it, for `delivery` `mirror`.
    pub mirror_id: Option<Uuid>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl From<Repository> for View {
    fn from(r: Repository) -> Self {
        let key = match openpgp::parse(r.key_armored.as_bytes()) {
            Ok(key) => key.into(),
            // The column only holds checked keys.
            Err(_) => KeyView {
                fingerprint: r.key_fingerprint,
                user_ids: Vec::new(),
                armored: r.key_armored,
            },
        };
        Self {
            id: r.id,
            customer_id: r.customer_id,
            name: r.name,
            slug: r.slug,
            delivery: r.delivery,
            family: r.family,
            url: r.url,
            suite: r.suite,
            components: r.components,
            architectures: r.architectures,
            key,
            credentials: r.credentials,
            template: r.template,
            mirror_id: r.mirror_id,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

/// Body of `GET /api/repositories`, by name.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = RepositoryList)]
pub struct List {
    pub repositories: Vec<View>,
}

#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct ListParams {
    /// Only the shared repositories and this customer's.
    pub customer_id: Option<Uuid>,
}

/// Body of `POST /api/repositories`: a direct repository.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = CreateRepositoryRequest)]
#[serde(deny_unknown_fields)]
pub struct CreateRequest {
    /// The customer whose servers may use it.
    pub customer_id: Uuid,
    /// 1 to 100 characters.
    pub name: String,
    /// Names its files on servers: 1 to 64 of a-z, 0-9, `.`, `_` and `-`.
    /// Made from the name when absent.
    pub slug: Option<String>,
    pub family: Family,
    /// http or https, without login, query or fragment. A dnf URL may use
    /// `$releasever`, `$releasever_major`, `$releasever_minor`,
    /// `$basearch` and `$arch`.
    pub url: String,
    /// apt: a suite such as `bookworm`, or a flat repository's path ending
    /// with `/`. Absent for dnf.
    #[serde(default)]
    pub suite: String,
    /// apt: at least one, such as `main`; none for a flat repository.
    #[serde(default)]
    pub components: Vec<String>,
    /// apt: empty for every architecture the server has.
    #[serde(default)]
    pub architectures: Vec<String>,
    pub key: KeyRequest,
    /// A login, for a repository that needs one.
    pub credentials: Option<Credentials>,
    /// The template it is filled from, as `GET /api/repositories/templates`
    /// lists them: the key must then be the one its vendor documents.
    pub template: Option<String>,
}

/// Body of `GET /api/repositories/templates`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = RepositoryTemplateList)]
pub struct TemplateList {
    pub templates: Vec<Template>,
}

/// Body of `PATCH /api/repositories/{id}`: what changes. Its customer,
/// short name, family and delivery stay.
#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
#[schema(as = UpdateRepositoryRequest)]
#[serde(deny_unknown_fields)]
pub struct UpdateRequest {
    pub name: Option<String>,
    pub url: Option<String>,
    pub suite: Option<String>,
    pub components: Option<Vec<String>>,
    pub architectures: Option<Vec<String>>,
    /// A new key, with the fingerprint the person confirmed.
    pub key: Option<KeyRequest>,
    /// A new login; `null` removes it; absent keeps it.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<Credentials>, nullable)]
    pub credentials: Option<Option<Credentials>>,
}

/// A field that is present, even as `null`.
fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Body of `POST /api/repositories/key`: the key as text, or where the
/// central server downloads it from. Exactly one.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = ReadRepositoryKeyRequest)]
#[serde(deny_unknown_fields)]
pub struct KeyLookup {
    /// An armored OpenPGP public key.
    pub armored: Option<String>,
    /// An http or https URL serving the key, armored or binary.
    pub url: Option<String>,
}

/// Whether `user` may change repositories of `customer`: its
/// administrators, or global ones for shared repositories.
fn authorize_change(user: &CurrentUser, customer: Option<Uuid>) -> Result<(), ApiError> {
    if !user.can_read() {
        return Err(ApiError::Forbidden);
    }
    match customer {
        None => require_global_admin(user),
        Some(id) if !user.visible_customers().contains(id) => Err(ApiError::NotFound),
        Some(id) if user.administered_customers().contains(id) => Ok(()),
        Some(_) => Err(ApiError::Forbidden),
    }
}

/// The repository `id` if `user` sees it.
pub(super) async fn visible(
    state: &ApiState,
    user: &CurrentUser,
    id: &str,
) -> Result<Repository, ApiError> {
    let repository = store::get(&state.pool, parse_id(id)?)
        .await?
        .ok_or(ApiError::NotFound)?;
    match repository.customer_id {
        _ if !user.can_read() => Err(ApiError::NotFound),
        Some(c) if !user.visible_customers().contains(c) => Err(ApiError::NotFound),
        _ => Ok(repository),
    }
}

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Invalid(invalid) => ApiError::Invalid(invalid.0),
            StoreError::Taken(message) => ApiError::Conflict(message),
            StoreError::Secrets(e) => ApiError::Internal(e.to_string()),
            StoreError::Database(e) => ApiError::Database(e),
        }
    }
}

/// `GET /api/repositories`.
pub async fn list(
    State(state): State<ApiState>,
    user: CurrentUser,
    params: Result<Query<ListParams>, QueryRejection>,
) -> Result<Json<List>, ApiError> {
    if !user.can_read() {
        return Err(ApiError::Forbidden);
    }
    let Query(params) = params.map_err(|e| ApiError::Invalid(e.body_text()))?;
    let (all, customers) = user.visible_customers().bind();
    let repositories = store::list(&state.pool, all, &customers, params.customer_id).await?;
    Ok(Json(List {
        repositories: repositories.into_iter().map(View::from).collect(),
    }))
}

/// `GET /api/repositories/templates`: the vendors' repositories ready to
/// fill (ADR-0238).
pub async fn templates(user: CurrentUser) -> Result<Json<TemplateList>, ApiError> {
    if !user.can_read() {
        return Err(ApiError::Forbidden);
    }
    Ok(Json(TemplateList {
        templates: templates::all().to_vec(),
    }))
}

/// `GET /api/repositories/{id}`.
pub async fn detail(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<View>, ApiError> {
    Ok(Json(visible(&state, &user, &id).await?.into()))
}

/// `POST /api/repositories`: 201 with the repository, audited as
/// `repository.create`.
pub async fn create(
    State(state): State<ApiState>,
    user: CurrentUser,
    request: Result<Json<CreateRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<View>), ApiError> {
    let request = body(request)?;
    authorize_change(&user, Some(request.customer_id))?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM customers WHERE id = $1)")
        .bind(request.customer_id)
        .fetch_one(&state.pool)
        .await?;
    if !exists {
        return Err(ApiError::NotFound);
    }
    let key = request
        .key
        .check()
        .map_err(|invalid| ApiError::Invalid(invalid.0))?;
    if let Some(name) = &request.template {
        let template = templates::get(name)
            .ok_or_else(|| ApiError::Invalid(format!("no template is named `{name}`")))?;
        if template.credentials && request.credentials.is_none() {
            return Err(ApiError::Invalid(format!(
                "{} needs a login: give it as credentials",
                template.name.en
            )));
        }
        template
            .accepts(request.family, &key.fingerprint)
            .map_err(|invalid| ApiError::Invalid(invalid.0))?;
    }
    let new = New {
        customer_id: Some(request.customer_id),
        slug: request.slug.unwrap_or_else(|| slug_from(&request.name)),
        name: request.name,
        source: Source {
            family: request.family,
            url: request.url,
            suite: request.suite,
            components: request.components,
            architectures: request.architectures,
        },
        delivery: Delivery::Direct,
        key,
        credentials: request.credentials,
        template: request.template,
        mirror_id: None,
    };
    let mut tx = state.pool.begin().await?;
    let repository = store::create(&mut tx, &new, user.id).await?;
    tx.commit().await?;
    tracing::info!(user = %user.id, repository = %repository.id, slug = %repository.slug, "repository added");
    Ok((StatusCode::CREATED, Json(repository.into())))
}

/// `PATCH /api/repositories/{id}`: audited as `repository.update`.
pub async fn update(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<UpdateRequest>, JsonRejection>,
) -> Result<Json<View>, ApiError> {
    let request = body(request)?;
    let current = visible(&state, &user, &id).await?;
    authorize_change(&user, current.customer_id)?;
    let source = (request.url.is_some()
        || request.suite.is_some()
        || request.components.is_some()
        || request.architectures.is_some())
    .then(|| {
        let mut source = current.source();
        source.url = request.url.unwrap_or(source.url);
        source.suite = request.suite.unwrap_or(source.suite);
        source.components = request.components.unwrap_or(source.components);
        source.architectures = request.architectures.unwrap_or(source.architectures);
        source
    });
    let key = request
        .key
        .map(|key| key.check())
        .transpose()
        .map_err(|invalid| ApiError::Invalid(invalid.0))?;
    let changes = Changes {
        name: request.name,
        source,
        key,
        credentials: request.credentials,
    };
    let mut tx = state.pool.begin().await?;
    let updated = store::update(&mut tx, &current, &changes, user.id).await?;
    tx.commit().await?;
    Ok(Json(updated.into()))
}

/// `DELETE /api/repositories/{id}`: 204, audited as `repository.delete`.
pub async fn delete(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let current = visible(&state, &user, &id).await?;
    authorize_change(&user, current.customer_id)?;
    let mut tx = state.pool.begin().await?;
    store::delete(&mut tx, &current, user.id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/repositories/key`: reads a key, pasted or downloaded by
/// the central server, and answers its fingerprint for the person to
/// check. Changes nothing. Global administrators may download from any
/// address; other administrators from public ones, as for webhooks.
pub async fn read_key(
    State(_state): State<ApiState>,
    user: CurrentUser,
    request: Result<Json<KeyLookup>, JsonRejection>,
) -> Result<Json<KeyView>, ApiError> {
    if !user.is_administrator() {
        return Err(ApiError::Forbidden);
    }
    let data = match body(request)? {
        KeyLookup {
            armored: Some(armored),
            url: None,
        } => armored.into_bytes(),
        KeyLookup {
            armored: None,
            url: Some(url),
        } => {
            let global = require_global_admin(&user).is_ok();
            download(&url, global).await?
        }
        _ => {
            return Err(ApiError::Invalid(
                "give the key as `armored` or where to download it as `url`, not both".into(),
            ))
        }
    };
    let key = openpgp::parse(&data).map_err(|e| ApiError::Invalid(e.0))?;
    Ok(Json(key.into()))
}

/// The bytes at `url`, at most [`MAX_KEY_BYTES`]; private addresses only
/// for a global administrator.
async fn download(url: &str, global: bool) -> Result<Vec<u8>, ApiError> {
    validate_url(Family::Apt, url).map_err(|e| ApiError::Invalid(e.0))?;
    let client = if global {
        send::http_client()
    } else {
        send::refuse_private_address_in(url).map_err(|e| ApiError::Invalid(e.message))?;
        send::public_http_client()
    };
    let host = reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default();
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|e| ApiError::Invalid(send::request_error(&host, e).message))?;
    let status = response.status();
    if !status.is_success() {
        return Err(ApiError::Invalid(if status.is_redirection() {
            format!(
                "{host} answered {status}, a redirect, which is not followed: enter the final URL."
            )
        } else {
            format!("{host} answered {status}.")
        }));
    }
    let mut data = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| ApiError::Invalid(send::request_error(&host, e).message))?
    {
        if data.len() + chunk.len() > MAX_KEY_BYTES {
            return Err(ApiError::Invalid("the key is larger than 256 KiB".into()));
        }
        data.extend_from_slice(&chunk);
    }
    tracing::info!(%url, bytes = data.len(), "repository key downloaded");
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_tells_a_null_login_from_an_absent_one() {
        let kept: UpdateRequest = serde_json::from_str(r#"{"name": "x"}"#).unwrap();
        assert_eq!(kept.credentials, None);
        let removed: UpdateRequest = serde_json::from_str(r#"{"credentials": null}"#).unwrap();
        assert_eq!(removed.credentials, Some(None));
        let set: UpdateRequest =
            serde_json::from_str(r#"{"credentials": {"username": "u", "password": "p"}}"#).unwrap();
        assert!(matches!(set.credentials, Some(Some(_))));
        assert!(serde_json::from_str::<UpdateRequest>(r#"{"family": "dnf"}"#).is_err());
    }

    #[test]
    fn a_new_repository_takes_its_fields_and_nothing_else() {
        let request: CreateRequest = serde_json::from_value(serde_json::json!({
            "customer_id": Uuid::nil(),
            "name": "Docker CE",
            "family": "apt",
            "url": "https://download.docker.com/linux/debian",
            "suite": "bookworm",
            "components": ["stable"],
            "key": {"armored": "k", "fingerprint": "f"}
        }))
        .unwrap();
        assert_eq!(request.family, Family::Apt);
        assert!(request.credentials.is_none() && request.slug.is_none());
        assert!(serde_json::from_value::<CreateRequest>(serde_json::json!({
            "customer_id": Uuid::nil(), "name": "x", "family": "dnf", "url": "https://x",
            "key": {"armored": "k", "fingerprint": "f"}, "delivery": "mirror"
        }))
        .is_err());
    }
}
