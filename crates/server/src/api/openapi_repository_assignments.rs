//! The OpenAPI description of repositories assigned to sites and servers
//! (ADR-0238). Merged into the document by [`super::openapi::document`];
//! the router in `mod.rs` serves the routes.

#![allow(dead_code)] // The functions exist for their `#[utoipa::path]`.

use serde_json::{json, Value};
use utoipa::OpenApi;

use super::openapi::{Common, ErrorBody};
use super::repository_assignments as assignments;

#[derive(OpenApi)]
#[openapi(
    paths(
        server_repositories,
        assign_server_repository,
        unassign_server_repository,
        apply_server_repositories,
        site_repositories,
        assign_site_repository,
        unassign_site_repository,
        apply_site_repositories,
    ),
    modifiers(&Common),
)]
pub struct Doc;

fn docker(more: Value) -> Value {
    let mut docker = json!({
        "repository_id": "0c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f",
        "name": "Docker CE",
        "delivery": "direct",
        "family": "apt",
        "url": "https://download.docker.com/linux/debian",
        "suite": "bookworm",
        "components": ["stable"],
        "key_fingerprint": "9DC858229FC7DD38854AE2D88D81803C0EBFCD88",
        "credentials": false
    });
    if let (Some(docker), Value::Object(more)) = (docker.as_object_mut(), more) {
        docker.extend(more);
    }
    docker
}

fn server(state: &str, code: Option<&str>, message: Option<&str>) -> Value {
    json!({
        "repositories": [docker(json!({
            "assigned_to": "server", "state": state, "code": code, "message": message
        }))],
        "leaving": []
    })
}

fn sending() -> Value {
    server(
        "pending",
        Some("sending"),
        Some("The change is on its way to the server."),
    )
}

fn site() -> Value {
    json!({"repositories": [docker(json!({"servers": [
        {"id": "4b5c6d7e-8f9a-4b0c-9d1e-2f3a4b5c6d7e", "hostname": "db-01",
         "state": "impossible", "code": "agent_too_old",
         "message": "The agent, or the relay it connects through, is too old to add repositories. Update it."},
        {"id": "3a4b5c6d-7e8f-4a9b-8c0d-1e2f3a4b5c6d", "hostname": "web-01",
         "state": "applied", "code": null, "message": null}
    ]}))]})
}

#[utoipa::path(get, path = "/api/v1/servers/{id}/repositories", tag = "repositories",
    summary = "List a server's repositories",
    description = "The package repositories the server gets next to those of its distribution: its own and \
its site's, by name, each with where it stands. `applied`: on the server. `pending`: on its way, or \
waiting for what `code` says. `failed`: the server could not use it and was put back as it was; `message` \
is its answer. `impossible`: the server cannot take it, with why. `leaving` lists those removed that are \
not off the server yet.\n\n\
**Who**: any role on the server's site. **Area**: `updates`.",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 200, description = "Its repositories", body = assignments::ServerView,
            example = json!(server("applied", None, None))),
        (status = 403, description = "Outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`",
            body = ErrorBody),
    ))]
fn server_repositories() {}

#[utoipa::path(post, path = "/api/v1/servers/{id}/repositories", tag = "repositories",
    summary = "Add a repository to a server",
    description = "Assigns a repository to the server and sends it: the agent writes the repository with \
its key and its login if it has one, checks that apt or dnf can use it, and puts the server's sources back \
as they were if not. `GET` then says where it stands. While an update campaign has the server's package \
sources, the repository waits for it to give them back; a repository downloaded directly is not used during \
a campaign pinned to snapshots. Audited as `repository.assign`.\n\n\
**Who**: an administrator of the server's customer. **Area**: `updates`.",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    request_body(content = assignments::Request,
        example = json!({"repository_id": "0c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f"})),
    responses(
        (status = 201, description = "The server's repositories", body = assignments::ServerView,
            example = json!(sending())),
        (status = 400, description = "The repository belongs to another customer: `invalid`",
            body = ErrorBody),
        (status = 403, description = "The key may not administer the server's customer: `forbidden`; or \
outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server or repository, or outside the key's reach: \
`not_found`", body = ErrorBody),
        (status = 409, description = "It has it already or has 16, or cannot take it: another package \
family, an agent too old, Windows. The message says which: `conflict`", body = ErrorBody,
            example = json!({"error": {"code": "conflict", "message":
                "This server doesn't use dnf, which this repository is for."}})),
    ))]
fn assign_server_repository() {}

#[utoipa::path(delete, path = "/api/v1/servers/{id}/repositories/{repository_id}", tag = "repositories",
    summary = "Remove a repository from a server",
    description = "The agent removes the repository's files, key and login; the packages installed from \
it stay. When it was the last one and the server uses its own package sources, they are back exactly as \
they were. A repository of its site is removed on the site. Audited as `repository.unassign`.\n\n\
**Who**: an administrator of the server's customer. **Area**: `updates`.",
    params(("id" = uuid::Uuid, Path, description = "The server"),
        ("repository_id" = uuid::Uuid, Path, description = "The repository")),
    responses(
        (status = 204, description = "No longer assigned; the server follows"),
        (status = 403, description = "The key may not administer the server's customer: `forbidden`; or \
outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, or the repository is not assigned to it: \
`not_found`", body = ErrorBody),
    ))]
fn unassign_server_repository() {}

#[utoipa::path(post, path = "/api/v1/servers/{id}/repositories/apply", tag = "repositories",
    summary = "Try a server's repositories again",
    description = "A change that failed is not sent again until something changes: this sends it again, \
once the cause is fixed on the vendor's or the server's side. Nothing is sent when there is nothing to \
change.\n\n\
**Who**: an administrator of the server's customer. **Area**: `updates`.",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 200, description = "The server's repositories", body = assignments::ServerView,
            example = json!(sending())),
        (status = 403, description = "The key may not administer the server's customer: `forbidden`; or \
outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`",
            body = ErrorBody),
    ))]
fn apply_server_repositories() {}

#[utoipa::path(get, path = "/api/v1/sites/{id}/repositories", tag = "repositories",
    summary = "List a site's repositories",
    description = "The package repositories every server of the site gets, by name, with where each stands \
on each server: the states of `GET /servers/{id}/repositories`. A server that cannot take one, such as a \
dnf server for an apt repository, is `impossible` and the others get it.\n\n\
**Who**: any role on the site. **Area**: `updates`.",
    params(("id" = uuid::Uuid, Path, description = "The site")),
    responses(
        (status = 200, description = "Its repositories", body = assignments::SiteView,
            example = json!(site())),
        (status = 403, description = "Outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such site, or outside the key's reach: `not_found`",
            body = ErrorBody),
    ))]
fn site_repositories() {}

#[utoipa::path(post, path = "/api/v1/sites/{id}/repositories", tag = "repositories",
    summary = "Add a repository to a site",
    description = "Assigns a repository to every server of the site, present and future, and sends it to \
those that can take it, as `POST /servers/{id}/repositories` does. Audited as `repository.assign`.\n\n\
**Who**: an administrator of the site's customer. **Area**: `updates`.",
    params(("id" = uuid::Uuid, Path, description = "The site")),
    request_body(content = assignments::Request,
        example = json!({"repository_id": "0c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f"})),
    responses(
        (status = 201, description = "The site's repositories", body = assignments::SiteView,
            example = json!(site())),
        (status = 400, description = "The repository belongs to another customer: `invalid`",
            body = ErrorBody),
        (status = 403, description = "The key may not administer the site's customer: `forbidden`; or \
outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such site or repository, or outside the key's reach: \
`not_found`", body = ErrorBody),
        (status = 409, description = "The site has it already or has 16: `conflict`", body = ErrorBody),
    ))]
fn assign_site_repository() {}

#[utoipa::path(delete, path = "/api/v1/sites/{id}/repositories/{repository_id}", tag = "repositories",
    summary = "Remove a repository from a site",
    description = "Every server of the site loses it, as with `DELETE /servers/{id}/repositories/{…}`, \
but for those it is also assigned to themselves. Audited as `repository.unassign`.\n\n\
**Who**: an administrator of the site's customer. **Area**: `updates`.",
    params(("id" = uuid::Uuid, Path, description = "The site"),
        ("repository_id" = uuid::Uuid, Path, description = "The repository")),
    responses(
        (status = 204, description = "No longer assigned; the servers follow"),
        (status = 403, description = "The key may not administer the site's customer: `forbidden`; or \
outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such site, or the repository is not assigned to it: \
`not_found`", body = ErrorBody),
    ))]
fn unassign_site_repository() {}

#[utoipa::path(post, path = "/api/v1/sites/{id}/repositories/apply", tag = "repositories",
    summary = "Try a site's repositories again",
    description = "Sends again what failed on servers of the site, as \
`POST /servers/{id}/repositories/apply` does for one.\n\n\
**Who**: an administrator of the site's customer. **Area**: `updates`.",
    params(("id" = uuid::Uuid, Path, description = "The site")),
    responses(
        (status = 200, description = "The site's repositories", body = assignments::SiteView,
            example = json!(site())),
        (status = 403, description = "The key may not administer the site's customer: `forbidden`; or \
outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such site, or outside the key's reach: `not_found`",
            body = ErrorBody),
    ))]
fn apply_site_repositories() {}
