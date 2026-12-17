//! Files of a server (ADR-0198) in the OpenAPI document: merged into it by
//! [`super::openapi::build`]; the router in `mod.rs` serves the routes.

#![allow(dead_code)] // The functions exist for their `#[utoipa::path]`.

use utoipa::OpenApi;

use super::openapi::{Common, ErrorBody};
use super::remote_files;

#[derive(OpenApi)]
#[openapi(
    paths(roots, list, preview, download, upload, rename, create_folder, delete),
    components(schemas(ErrorBody, FileBody)),
    modifiers(&Common),
)]
pub struct Doc;

/// A file's bytes.
#[derive(utoipa::ToSchema)]
#[schema(value_type = String, format = Binary)]
struct FileBody(Vec<u8>);

/// What every route of the Files tab says about who, how and the session.
macro_rules! files_doc {
    ($text:literal, $audit:literal) => {
        concat!(
            $text,
            "\n\nThe files are seen as the account terminals run as on the server: the agent's user, or \
the `terminal_user` its administrator chose; the central server cannot choose it. The server must allow \
files itself (`command_kinds.remote_files` is `accepted` where its administrator ran the installer with \
`MF_REMOTE_FILES=1`, or `monitorflow-agent remote-access files on`): `files_off` otherwise. Each request \
uses this person's files session on the server, opened at the first one through the agent's connection \
and sealed end to end, so relays cannot read or change it; a first request waits for the agent's command \
queue and answers `agent_busy` after 30 seconds. Paths are absolute: `/etc/nginx` on Linux, `C:\\Windows` \
on Windows (drive letter paths only); no `.` or `..` part, no trailing separator.\n\n\
**Who**: the role `remote_access_settings.min_role` names on the server's site, as for terminals; never \
viewers. **Area**: `servers`. ",
            $audit
        )
    };
}

#[utoipa::path(get, path = "/api/v1/servers/{id}/files/roots", tag = "servers",
    summary = "List a server's shortcuts and drives",
    description = files_doc!("Where to start: `/`, the account's home folder, `/etc` and `/var/log` on \
Linux, each local drive on Windows; the account the files are seen as, how paths are written, and the \
largest file one transfer moves.", "Not audited: the session's `remote_session.start` is."),
    params(("id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 200, description = "The shortcuts", body = remote_files::Roots,
            example = json!({"roots": [{"label": "/", "path": "/"}, {"label": "Home", "path": "/var/lib/monitorflow"},
                {"label": "/etc", "path": "/etc"}, {"label": "/var/log", "path": "/var/log"}],
                "account": "monitorflow", "system": "linux", "max_bytes": 1_073_741_824})),
        (status = 403, description = "The role may not: `forbidden`", body = ErrorBody),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`", body = ErrorBody),
        (status = 409, description = "The server does not allow files (`files_off`), or its agent is not \
connected (`agent_offline`)", body = ErrorBody),
        (status = 502, description = "The session ended, or the agent refused it: `files_session_closed`",
            body = ErrorBody),
        (status = 503, description = "The session did not open within 30 seconds: `agent_busy`", body = ErrorBody),
    ))]
fn roots() {}

#[utoipa::path(get, path = "/api/v1/servers/{id}/files", tag = "servers",
    summary = "List a folder of a server",
    description = files_doc!("A folder's entries, folders first then by name, with their size, time, \
rights (`rwxr-xr-x`, owner and group on Linux; `R`, `H`, `S` attributes on Windows) and where links point. \
At most 10,000: `truncated` says there were more. A name that is not UTF-8 is listed with `path` null and \
cannot be used here.", "Listings are not audited one by one: the session's entries say who browsed which \
server and when."),
    params(("id" = uuid::Uuid, Path, description = "The server"), remote_files::PathParams),
    responses(
        (status = 200, description = "The folder", body = remote_files::Listing,
            example = json!({"path": "/etc/nginx", "parent": "/etc", "truncated": false, "total": 2, "entries": [
                {"name": "sites-enabled", "path": "/etc/nginx/sites-enabled", "kind": "folder", "size": 0,
                 "modified_ms": 1_765_000_000_000_i64, "rights": "rwxr-xr-x", "owner": "root", "group": "root",
                 "link_target": null, "target_kind": null},
                {"name": "nginx.conf", "path": "/etc/nginx/nginx.conf", "kind": "file", "size": 1482,
                 "modified_ms": 1_765_000_000_000_i64, "rights": "rw-r--r--", "owner": "root", "group": "root",
                 "link_target": null, "target_kind": null}]})),
        (status = 400, description = "Not an absolute, plain path: `invalid`", body = ErrorBody),
        (status = 403, description = "The role may not (`forbidden`), or the account may not read it \
(`permission_denied`)", body = ErrorBody),
        (status = 404, description = "No such server or folder: `not_found`", body = ErrorBody),
        (status = 409, description = "`files_off`, `agent_offline`, or not a folder: `not_a_folder`", body = ErrorBody),
        (status = 502, description = "`files_session_closed`, or the agent failed: `files_failed`", body = ErrorBody),
        (status = 503, description = "`agent_busy`", body = ErrorBody),
    ))]
fn list() {}

#[utoipa::path(get, path = "/api/v1/servers/{id}/files/preview", tag = "servers",
    summary = "Read the start of a text file",
    description = files_doc!("The first 256 KiB of a regular file, as text, read-only. A file whose \
first 8 KiB hold a NUL byte is refused as `not_text`; download it instead.", "Audited as \
`remote_files.preview`, with the path and size, before the text is returned; never the text."),
    params(("id" = uuid::Uuid, Path, description = "The server"), remote_files::PathParams),
    responses(
        (status = 200, description = "The text", body = remote_files::Preview,
            example = json!({"path": "/etc/hostname", "text": "web-1\n", "size": 6, "truncated": false})),
        (status = 400, description = "`invalid`", body = ErrorBody),
        (status = 403, description = "`forbidden` or `permission_denied`", body = ErrorBody),
        (status = 404, description = "`not_found`", body = ErrorBody),
        (status = 409, description = "`files_off`, `agent_offline`, or not a regular file: `not_a_file`", body = ErrorBody),
        (status = 422, description = "Not text: `not_text`", body = ErrorBody),
        (status = 502, description = "`files_session_closed` or `files_failed`", body = ErrorBody),
        (status = 503, description = "`agent_busy`", body = ErrorBody),
    ))]
fn preview() {}

#[utoipa::path(get, path = "/api/v1/servers/{id}/files/content", tag = "servers",
    summary = "Download a file",
    description = files_doc!("The file, as `application/octet-stream` with `Content-Disposition: \
attachment` and, when the server reports its size, `Content-Length`. Regular files only, no larger than \
the largest transfer (`remote_access_settings.files_max_bytes`, 1 GiB by default): `too_large` otherwise. \
It streams at most 2 MiB a second; a body cut short means the file could not be read to its end.",
"Audited as `remote_files.download`, with the path and size, once the agent opened the file and before \
the first byte is sent; never the contents."),
    params(("id" = uuid::Uuid, Path, description = "The server"), remote_files::PathParams),
    responses(
        (status = 200, description = "The file", body = FileBody, content_type = "application/octet-stream"),
        (status = 400, description = "`invalid`", body = ErrorBody),
        (status = 403, description = "`forbidden` or `permission_denied`", body = ErrorBody),
        (status = 404, description = "`not_found`", body = ErrorBody),
        (status = 409, description = "`files_off`, `agent_offline`, or not a regular file: `not_a_file`", body = ErrorBody),
        (status = 413, description = "Larger than the largest transfer: `too_large`", body = ErrorBody),
        (status = 502, description = "`files_session_closed` or `files_failed`", body = ErrorBody),
        (status = 503, description = "`agent_busy`", body = ErrorBody),
    ))]
fn download() {}

#[utoipa::path(put, path = "/api/v1/servers/{id}/files/content", tag = "servers",
    summary = "Send a file to a server",
    description = files_doc!("The raw body is the file, `Content-Length` required, no larger than the \
largest transfer (`too_large`, before anything reaches the server). It is written beside the target \
under a temporary name and renamed into place once whole, so a cut transfer leaves nothing; a file of \
that name is replaced only with `overwrite=true` (`exists` otherwise, and the replaced file keeps its \
mode on Linux). `Idempotency-Key` is ignored here: the body is not kept.", "Audited as \
`remote_files.upload`, with the path and size, before the file is put in place: a file the audit log \
does not name never lands."),
    params(("id" = uuid::Uuid, Path, description = "The server"), remote_files::UploadParams),
    request_body(content = FileBody, content_type = "application/octet-stream"),
    responses(
        (status = 201, description = "In place", body = remote_files::Done, example = json!({"size": 1482, "entries": 1})),
        (status = 400, description = "`invalid`, or a body shorter or longer than its `Content-Length`", body = ErrorBody),
        (status = 403, description = "`forbidden` or `permission_denied`", body = ErrorBody),
        (status = 404, description = "No such server or folder: `not_found`", body = ErrorBody),
        (status = 409, description = "`files_off`, `agent_offline`, `exists`, or a folder there: `not_a_file`", body = ErrorBody),
        (status = 411, description = "No `Content-Length`: `invalid`", body = ErrorBody),
        (status = 413, description = "Larger than the largest transfer: `too_large`", body = ErrorBody),
        (status = 502, description = "`files_session_closed` or `files_failed`", body = ErrorBody),
        (status = 503, description = "`agent_busy`", body = ErrorBody),
    ))]
fn upload() {}

#[utoipa::path(post, path = "/api/v1/servers/{id}/files/move", tag = "servers",
    summary = "Rename or move a file or folder",
    description = files_doc!("Renames `from` to `to` in the same folder, or moves it to another. An \
entry at `to` is replaced only with `overwrite`. To another file system, files no larger than the largest \
transfer are copied then removed; folders are refused (`cross_device`).", "Audited as \
`remote_files.rename` (same folder) or `remote_files.move`, with both paths and the outcome, refusals \
included."),
    params(("id" = uuid::Uuid, Path, description = "The server")),
    request_body(content = remote_files::MoveRequest,
        example = json!({"from": "/etc/nginx/old.conf", "to": "/etc/nginx/conf.d/old.conf", "overwrite": false})),
    responses(
        (status = 200, description = "Moved", body = remote_files::Done, example = json!({"size": 812, "entries": 1})),
        (status = 400, description = "`invalid`", body = ErrorBody),
        (status = 403, description = "`forbidden` or `permission_denied`", body = ErrorBody),
        (status = 404, description = "`not_found`", body = ErrorBody),
        (status = 409, description = "`files_off`, `agent_offline`, `exists` or `cross_device`", body = ErrorBody),
        (status = 413, description = "A file too large to copy to another file system: `too_large`", body = ErrorBody),
        (status = 502, description = "`files_session_closed` or `files_failed`", body = ErrorBody),
        (status = 503, description = "`agent_busy`", body = ErrorBody),
    ))]
fn rename() {}

#[utoipa::path(post, path = "/api/v1/servers/{id}/files/folders", tag = "servers",
    summary = "Create a folder on a server",
    description = files_doc!("One folder, whose parent exists.", "Audited as \
`remote_files.create_folder`, with the path and the outcome."),
    params(("id" = uuid::Uuid, Path, description = "The server")),
    request_body(content = remote_files::FolderRequest, example = json!({"path": "/srv/backups/2026"})),
    responses(
        (status = 201, description = "Created", body = remote_files::Done, example = json!({"size": 0, "entries": 0})),
        (status = 400, description = "`invalid`", body = ErrorBody),
        (status = 403, description = "`forbidden` or `permission_denied`", body = ErrorBody),
        (status = 404, description = "No such server, or no parent folder: `not_found`", body = ErrorBody),
        (status = 409, description = "`files_off`, `agent_offline` or `exists`", body = ErrorBody),
        (status = 502, description = "`files_session_closed` or `files_failed`", body = ErrorBody),
        (status = 503, description = "`agent_busy`", body = ErrorBody),
    ))]
fn create_folder() {}

#[utoipa::path(delete, path = "/api/v1/servers/{id}/files", tag = "servers",
    summary = "Delete a file or folder on a server",
    description = files_doc!("A file, a link (not what it points to) or an empty folder; a folder with \
contents only with `recursive=true` (`not_empty` otherwise), removed without following links. Roots \
cannot be deleted.", "Audited as `remote_files.delete`, with the path, the entries and bytes removed, and \
the outcome."),
    params(("id" = uuid::Uuid, Path, description = "The server"), remote_files::DeleteParams),
    responses(
        (status = 200, description = "Deleted", body = remote_files::Done, example = json!({"size": 48213, "entries": 12})),
        (status = 400, description = "`invalid`", body = ErrorBody),
        (status = 403, description = "`forbidden` or `permission_denied`", body = ErrorBody),
        (status = 404, description = "`not_found`", body = ErrorBody),
        (status = 409, description = "`files_off`, `agent_offline` or `not_empty`", body = ErrorBody),
        (status = 502, description = "`files_session_closed` or `files_failed`", body = ErrorBody),
        (status = 503, description = "`agent_busy`", body = ErrorBody),
    ))]
fn delete() {}
