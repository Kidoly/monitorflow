//! The Files tab of a server's page (ADR-0198): browse its folders,
//! download and send files, rename, move, create folders and delete,
//! through the agent's connection, as the account terminals run as.
//!
//! Plain HTTP, the same for the page and API clients: each request opens
//! or reuses this instance's files session of the person on the server
//! ([`crate::remote::files`]), which checks the paths, enforces the
//! largest transfer and writes the audit log. These handlers decide who
//! may: the same role as for terminals (`remote_access_settings.min_role`),
//! never viewers, on servers whose agent reports `remote_files` accepted.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::StreamExt;
use monitorflow_common::command::REMOTE_FILES;
use monitorflow_common::proto::v1::{FileDone, FileEntry, FileListing, FilePreview, FileRoots};
use monitorflow_common::remote_files::{code, file_name, System};
use monitorflow_common::tls::PeerRole;
use serde::{Deserialize, Serialize};

use super::access::authorize;
use super::auth::CurrentUser;
use super::remote_sessions::{may_open, settings};
use super::sensors::{body, parse_id};
use super::{ApiError, ApiState};
use crate::remote::files::{error_code, FilesError, FilesSession, Opener};

/// The shortcuts of the page, and what the session works with.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Roots {
    /// `/`, the home folder, `/etc` and `/var/log` on Linux; each local
    /// drive on Windows.
    pub roots: Vec<Root>,
    /// The account the files are seen as: `monitorflow`, the
    /// `terminal_user` the host chose, or `NT SERVICE\MonitorFlowAgent`.
    pub account: String,
    /// `linux` or `windows`: how paths are written.
    pub system: String,
    /// The largest file one transfer moves, in bytes.
    pub max_bytes: u64,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Root {
    /// `/`, `Home`, `/etc`, `C:`.
    pub label: String,
    pub path: String,
}

/// A folder's entries, folders first.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Listing {
    pub path: String,
    /// The folder holding it; `null` at a root.
    pub parent: Option<String>,
    pub entries: Vec<Entry>,
    /// More than 10,000 entries: `total` counts them all.
    pub truncated: bool,
    pub total: u64,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Entry {
    pub name: String,
    /// The entry's full path; `null` when its name is not UTF-8, which
    /// cannot be opened or changed here.
    pub path: Option<String>,
    /// `file`, `folder`, `link` or `other` (devices, pipes, sockets).
    pub kind: String,
    /// Bytes, for files.
    pub size: u64,
    /// Unix milliseconds; `null` when unknown.
    pub modified_ms: Option<i64>,
    /// Linux: `rwxr-xr-x`, as `ls` shows it. Windows: `R`, `H` and `S`
    /// for read-only, hidden and system, `-` for each unset.
    pub rights: String,
    /// Linux only; `null` on Windows.
    pub owner: Option<String>,
    pub group: Option<String>,
    /// Links: where they point, and what is there (`file`, `folder`,
    /// `other`, or `null` when nothing is).
    pub link_target: Option<String>,
    pub target_kind: Option<String>,
}

/// The start of a text file.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Preview {
    pub path: String,
    /// At most 256 KiB; invalid UTF-8 replaced with U+FFFD.
    pub text: String,
    /// The file's size in bytes.
    pub size: u64,
    /// The file is longer than `text`.
    pub truncated: bool,
}

/// What an operation did.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Done {
    /// Bytes moved, sent or removed.
    pub size: u64,
    /// Files, links and folders removed by a deletion; 1 otherwise.
    pub entries: u64,
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[serde(deny_unknown_fields)]
pub struct PathParams {
    /// An absolute path: `/etc/nginx`, `C:\Windows`.
    pub path: String,
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[serde(deny_unknown_fields)]
pub struct UploadParams {
    /// The file to write, in a folder that exists.
    pub path: String,
    /// Replace a file of that name; refused with `exists` otherwise.
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[serde(deny_unknown_fields)]
pub struct DeleteParams {
    pub path: String,
    /// A folder with everything in it; refused with `not_empty` otherwise.
    #[serde(default)]
    pub recursive: bool,
}

/// Body of `POST /api/servers/{id}/files/move`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveRequest {
    pub from: String,
    /// The new path: in the same folder to rename, in another to move.
    pub to: String,
    #[serde(default)]
    pub overwrite: bool,
}

/// Body of `POST /api/servers/{id}/files/folders`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FolderRequest {
    /// The new folder; its parent must exist.
    pub path: String,
}

/// The error of a failed files operation, with its stable code.
pub fn files_error(error: FilesError) -> ApiError {
    let files = |status, code, message| ApiError::Files {
        status,
        code,
        message,
    };
    match error {
        FilesError::Invalid(message) => ApiError::Invalid(message),
        FilesError::TooLarge(message) => files(StatusCode::PAYLOAD_TOO_LARGE, "too_large", message),
        FilesError::AgentBusy => files(
            StatusCode::SERVICE_UNAVAILABLE,
            "agent_busy",
            FilesError::AgentBusy.to_string(),
        ),
        FilesError::Closed(reason) => {
            files(StatusCode::BAD_GATEWAY, "files_session_closed", reason)
        }
        FilesError::Database => ApiError::Internal("files session: database".into()),
        FilesError::Agent(error) => {
            let (status, code) = agent_code(error_code(&error));
            files(status, code, error.message)
        }
    }
}

/// The status and API code of an agent's `FileError` code.
pub fn agent_code(agent: &str) -> (StatusCode, &'static str) {
    match agent {
        code::INVALID => (StatusCode::BAD_REQUEST, "invalid"),
        code::NOT_FOUND => (StatusCode::NOT_FOUND, "not_found"),
        code::EXISTS => (StatusCode::CONFLICT, "exists"),
        code::PERMISSION_DENIED => (StatusCode::FORBIDDEN, "permission_denied"),
        code::NOT_TEXT => (StatusCode::UNPROCESSABLE_ENTITY, "not_text"),
        code::TOO_LARGE => (StatusCode::PAYLOAD_TOO_LARGE, "too_large"),
        code::CROSS_DEVICE => (StatusCode::CONFLICT, "cross_device"),
        code::NOT_A_FILE => (StatusCode::CONFLICT, "not_a_file"),
        code::NOT_A_FOLDER => (StatusCode::CONFLICT, "not_a_folder"),
        code::NOT_EMPTY => (StatusCode::CONFLICT, "not_empty"),
        _ => (StatusCode::BAD_GATEWAY, "files_failed"),
    }
}

#[derive(sqlx::FromRow)]
struct Host {
    site_id: uuid::Uuid,
    peer_id: String,
    hostname: String,
    os_family: String,
    revoked: bool,
    acceptance: Option<String>,
}

/// Why the agent would refuse, by what it reported (ADR-0076).
fn refusal(host: &Host) -> Option<ApiError> {
    let off = |message: &str| ApiError::Files {
        status: StatusCode::CONFLICT,
        code: "files_off",
        message: message.into(),
    };
    if host.revoked {
        return Some(ApiError::Conflict("the server is removed".into()));
    }
    match host.acceptance.as_deref() {
        Some("accepted") => None,
        None => Some(off(
            "this server's agent cannot transfer files yet; it updates by itself",
        )),
        Some(_) => Some(off(not_allowed(&host.os_family))),
    }
}

/// Why files are refused where the host did not allow them, with the line
/// that allows them there.
pub fn not_allowed(os_family: &str) -> &'static str {
    if os_family == "windows" {
        "this server does not allow file transfers; to allow them, run \
         `monitorflow-agent.exe remote-access files on` there as an administrator, then restart \
         the MonitorFlowAgent service"
    } else {
        "this server does not allow file transfers; to allow them, run the installer there with \
         MF_REMOTE_FILES=1"
    }
}

/// This person's files session on server `id`, once they may use it.
async fn session(
    state: &ApiState,
    user: &CurrentUser,
    id: &str,
) -> Result<Arc<FilesSession>, ApiError> {
    let id = parse_id(id)?;
    let host: Option<Host> = sqlx::query_as(
        "SELECT site_id, peer_id, hostname, os_family, revoked_at IS NOT NULL AS revoked,
                command_kinds->>$2 AS acceptance
         FROM servers WHERE id = $1 AND kind = 'agent'",
    )
    .bind(id)
    .bind(REMOTE_FILES)
    .fetch_optional(&state.pool)
    .await?;
    let site = authorize(user, host.as_ref().map(|h| h.site_id), false)?;
    let host = host.ok_or(ApiError::NotFound)?;
    let settings = settings(&state.pool).await?;
    if !may_open(user, site, &settings) {
        return Err(ApiError::Forbidden);
    }
    if let Some(refusal) = refusal(&host) {
        return Err(refusal);
    }
    let hub = state.remote.as_ref().ok_or_else(|| {
        ApiError::Conflict("this central server does not run remote sessions".into())
    })?;
    if state
        .registry
        .live(PeerRole::Agent, &host.peer_id)
        .is_none()
    {
        return Err(ApiError::Files {
            status: StatusCode::CONFLICT,
            code: "agent_offline",
            message: "the server's agent is not connected now; try again once it is".into(),
        });
    }
    let opener = Opener {
        server_id: id,
        peer_id: host.peer_id,
        hostname: host.hostname,
        system: if host.os_family == "windows" {
            System::Windows
        } else {
            System::Linux
        },
        user_id: user.id,
        username: user.username.clone(),
        idle_timeout_seconds: settings.idle_timeout_minutes * 60,
        max_bytes: settings.files_max_bytes as u64,
    };
    hub.files(opener).await.map_err(files_error)
}

fn query<T>(params: Result<Query<T>, QueryRejection>) -> Result<T, ApiError> {
    params
        .map(|Query(params)| params)
        .map_err(|e| ApiError::Invalid(e.body_text()))
}

fn done(done: FileDone) -> Json<Done> {
    Json(Done {
        size: done.size,
        entries: done.entries,
    })
}

fn listing(listing: FileListing, system: System) -> Listing {
    let some = |s: String| (!s.is_empty()).then_some(s);
    let entries = listing
        .entries
        .into_iter()
        .map(|e: FileEntry| Entry {
            path: (!e.name_unreadable)
                .then(|| monitorflow_common::remote_files::join(&listing.path, &e.name, system)),
            name: e.name,
            kind: e.kind,
            size: e.size,
            modified_ms: (e.modified_ms != 0).then_some(e.modified_ms),
            rights: e.rights,
            owner: some(e.owner),
            group: some(e.group),
            link_target: some(e.link_target),
            target_kind: some(e.target_kind),
        })
        .collect();
    Listing {
        parent: monitorflow_common::remote_files::parent(&listing.path, system).map(str::to_owned),
        path: listing.path,
        entries,
        truncated: listing.truncated,
        total: listing.total,
    }
}

/// `GET /api/servers/{id}/files/roots`.
pub async fn roots(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<Roots>, ApiError> {
    let files = session(&state, &user, &id).await?;
    let roots: FileRoots = files.roots().await.map_err(files_error)?;
    Ok(Json(Roots {
        roots: roots
            .roots
            .into_iter()
            .map(|r| Root {
                label: r.label,
                path: r.path,
            })
            .collect(),
        account: roots.account,
        system: files.system().name().into(),
        max_bytes: files.max_bytes(),
    }))
}

/// `GET /api/servers/{id}/files?path=`.
pub async fn list(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    params: Result<Query<PathParams>, QueryRejection>,
) -> Result<Json<Listing>, ApiError> {
    let params = query(params)?;
    let files = session(&state, &user, &id).await?;
    let found = files.list(&params.path).await.map_err(files_error)?;
    Ok(Json(listing(found, files.system())))
}

/// `GET /api/servers/{id}/files/preview?path=`.
pub async fn preview(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    params: Result<Query<PathParams>, QueryRejection>,
) -> Result<Json<Preview>, ApiError> {
    let params = query(params)?;
    let files = session(&state, &user, &id).await?;
    let found: FilePreview = files.preview(&params.path).await.map_err(files_error)?;
    Ok(Json(Preview {
        path: params.path,
        text: found.text,
        size: found.size,
        truncated: found.truncated,
    }))
}

/// `Content-Disposition` for a file name: ASCII in `filename`, the name
/// itself in `filename*` (RFC 6266).
fn disposition(name: &str) -> HeaderValue {
    let ascii: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let encoded: String = name
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    HeaderValue::from_str(&format!(
        "attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}"
    ))
    .unwrap_or_else(|_| HeaderValue::from_static("attachment"))
}

/// `GET /api/servers/{id}/files/content?path=`: the file, streamed.
pub async fn download(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    params: Result<Query<PathParams>, QueryRejection>,
) -> Result<Response, ApiError> {
    let params = query(params)?;
    let files = session(&state, &user, &id).await?;
    let download = files.download(&params.path).await.map_err(files_error)?;
    let size = download.start().size;
    let name = file_name(&params.path, files.system()).to_owned();
    let stream = futures_util::stream::unfold(download, |mut download| async move {
        match download.chunk().await {
            Ok(Some(bytes)) => Some((Ok::<_, std::io::Error>(Bytes::from(bytes)), download)),
            Ok(None) => None,
            // Cuts the answer short: the client sees an incomplete body.
            Err(error) => Some((Err(std::io::Error::other(error.to_string())), download)),
        }
    })
    // Nothing after an error.
    .scan(false, |failed, item| {
        let stop = *failed;
        *failed |= item.is_err();
        futures_util::future::ready((!stop).then_some(item))
    });
    let mut response = Body::from_stream(stream).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(header::CONTENT_DISPOSITION, disposition(&name));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // Files that report a size are sent with it; those of /proc are not.
    if size > 0 {
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
    }
    Ok(response)
}

/// `PUT /api/servers/{id}/files/content?path=&overwrite=`: the raw body
/// is the file; `Content-Length` is required.
pub async fn upload(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    params: Result<Query<UploadParams>, QueryRejection>,
    headers: HeaderMap,
    file: Body,
) -> Result<(StatusCode, Json<Done>), ApiError> {
    let params = query(params)?;
    // Who may comes first: a refusal says nothing of the body.
    let files = session(&state, &user, &id).await?;
    let size: u64 = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .ok_or(ApiError::Files {
            status: StatusCode::LENGTH_REQUIRED,
            code: "invalid",
            message: "send the file's size as Content-Length".into(),
        })?;
    let mut upload = files
        .upload(&params.path, size, params.overwrite)
        .await
        .map_err(files_error)?;
    let mut body = file.into_data_stream();
    while let Some(part) = body.next().await {
        let part = part.map_err(|e| ApiError::Invalid(format!("the body was cut: {e}")))?;
        upload.write(&part).await.map_err(files_error)?;
    }
    let finished = upload.finish().await.map_err(files_error)?;
    Ok((StatusCode::CREATED, done(finished)))
}

/// `POST /api/servers/{id}/files/move`.
pub async fn rename(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<MoveRequest>, JsonRejection>,
) -> Result<Json<Done>, ApiError> {
    let request = body(request)?;
    let files = session(&state, &user, &id).await?;
    let moved = files
        .rename(&request.from, &request.to, request.overwrite)
        .await
        .map_err(files_error)?;
    Ok(done(moved))
}

/// `POST /api/servers/{id}/files/folders`.
pub async fn create_folder(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<FolderRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Done>), ApiError> {
    let request = body(request)?;
    let files = session(&state, &user, &id).await?;
    let created = files
        .create_folder(&request.path)
        .await
        .map_err(files_error)?;
    Ok((StatusCode::CREATED, done(created)))
}

/// `DELETE /api/servers/{id}/files?path=&recursive=`.
pub async fn delete(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    params: Result<Query<DeleteParams>, QueryRejection>,
) -> Result<Json<Done>, ApiError> {
    let params = query(params)?;
    let files = session(&state, &user, &id).await?;
    let deleted = files
        .delete(&params.path, params.recursive)
        .await
        .map_err(files_error)?;
    Ok(done(deleted))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_reach_the_browser_safely() {
        let plain = disposition("nginx.conf");
        assert_eq!(
            plain,
            "attachment; filename=\"nginx.conf\"; filename*=UTF-8''nginx.conf"
        );
        let odd = disposition("rapport \"été\".txt");
        let odd = odd.to_str().unwrap();
        assert!(odd.contains("filename=\"rapport __t__.txt\""), "{odd}");
        assert!(
            odd.contains("filename*=UTF-8''rapport%20%22%C3%A9t%C3%A9%22.txt"),
            "{odd}"
        );
    }

    #[test]
    fn agent_codes_become_api_codes() {
        assert_eq!(
            agent_code(code::NOT_FOUND),
            (StatusCode::NOT_FOUND, "not_found")
        );
        assert_eq!(agent_code(code::EXISTS).1, "exists");
        assert_eq!(agent_code("anything else").1, "files_failed");
        let error = files_error(FilesError::TooLarge("big".into()));
        assert_eq!(
            (error.status(), error.code()),
            (StatusCode::PAYLOAD_TOO_LARGE, "too_large")
        );
    }

    #[test]
    fn refusals_name_the_line_that_allows_files() {
        let host = |acceptance: Option<&str>, os: &str| Host {
            site_id: uuid::Uuid::nil(),
            peer_id: "web".into(),
            hostname: "web".into(),
            os_family: os.into(),
            revoked: false,
            acceptance: acceptance.map(Into::into),
        };
        assert!(refusal(&host(Some("accepted"), "debian")).is_none());
        let off = refusal(&host(Some("off"), "debian")).unwrap();
        assert_eq!(off.code(), "files_off");
        assert!(off.to_string().contains("MF_REMOTE_FILES=1"));
        let windows = refusal(&host(Some("off"), "windows")).unwrap();
        assert!(windows.to_string().contains("remote-access files on"));
        assert!(refusal(&host(None, "debian"))
            .unwrap()
            .to_string()
            .contains("updates by itself"));
    }
}
