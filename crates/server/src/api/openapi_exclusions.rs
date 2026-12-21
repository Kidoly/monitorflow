//! The OpenAPI description of package exclusions (ADR-0237). Merged into
//! the document by [`super::openapi::document`]; the router in `mod.rs`
//! serves the routes.

#![allow(dead_code)] // The functions exist for their `#[utoipa::path]`.

use utoipa::OpenApi;

use super::openapi::{Common, ErrorBody};
use super::update_exclusions;

#[derive(OpenApi)]
#[openapi(
    paths(site_exclusions, set_site_exclusions, server_exclusions, set_server_exclusions),
    modifiers(&Common),
)]
pub struct Doc;

/// What a rule is, shared by the descriptions.
const RULES: &str = "Each exclusion is `{\"manager\", \"pattern\"}`. `os`: a package of the \
distribution (apt, dnf) by name, or a pattern where `*` stands for any run of characters \
(`linux-image-*`, `kernel*`, `postgresql-16`), for Debian and RHEL family servers; or a Windows update by \
KB number or update ID, exact (`KB5034441`), for Windows servers. `winget`: a winget package ID, exact, \
compared without case. `flatpak`: an application ID or ref, `*` allowed; it matches a ref or its \
application ID. `snap`: a snap name, `*` allowed. At most 200, each once.";

#[utoipa::path(get, path = "/api/v1/sites/{id}/update-exclusions", tag = "updates",
    summary = "List a site's package exclusions",
    description = "The packages updates leave alone on every server of the site, by manager and pattern. \
They apply to single updates and to campaigns, with the server's own and the campaign's.\n\n\
**Who**: any role on the site. **Area**: `updates`.",
    params(("id" = uuid::Uuid, Path, description = "The site")),
    responses(
        (status = 200, description = "The site's exclusions", body = update_exclusions::SiteView,
            example = json!({"exclusions": [
                {"manager": "os", "pattern": "linux-image-*"},
                {"manager": "os", "pattern": "postgresql-16"}
            ]})),
        (status = 403, description = "Outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such site, or outside the key's reach: `not_found`",
            body = ErrorBody),
    ))]
fn site_exclusions() {}

#[utoipa::path(put, path = "/api/v1/sites/{id}/update-exclusions", tag = "updates",
    summary = "Set a site's package exclusions",
    description = "Replaces the site's exclusions with the list given; an empty list removes them all. \
An update, single or from a campaign, then leaves those packages alone on every server of the site: \
MonitorFlow applies them when it builds each command, and writes nothing on the servers for them. A \
server whose agent cannot apply them gets no update while one concerns it, with the reason. A change is \
audited as `site.update_exclusions` with what it `added` and `removed`. Safe to repeat.\n\n\
**Who**: an administrator of the site's customer. **Area**: `updates`.",
    params(("id" = uuid::Uuid, Path, description = "The site")),
    request_body(content = update_exclusions::Request, description = RULES, examples(
        ("kernel" = (summary = "Keep the kernel and PostgreSQL", value = json!({"exclusions": [
            {"manager": "os", "pattern": "linux-image-*"},
            {"manager": "os", "pattern": "kernel*"},
            {"manager": "os", "pattern": "postgresql-16"}
        ]}))),
        ("windows" = (summary = "Hold a Windows update and an app", value = json!({"exclusions": [
            {"manager": "os", "pattern": "KB5034441"},
            {"manager": "winget", "pattern": "Mozilla.Firefox"}
        ]}))),
        ("none" = (summary = "Remove them all", value = json!({"exclusions": []}))),
    )),
    responses(
        (status = 200, description = "The site's exclusions, by manager and pattern",
            body = update_exclusions::SiteView,
            example = json!({"exclusions": [
                {"manager": "os", "pattern": "kernel*"},
                {"manager": "os", "pattern": "linux-image-*"},
                {"manager": "os", "pattern": "postgresql-16"}
            ]})),
        (status = 400, description = "An unknown manager, a pattern its manager does not take, one \
twice or more than 200: `invalid`", body = ErrorBody),
        (status = 403, description = "The key may not administer the site's customer: `forbidden`; \
or outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such site, or outside the key's reach: `not_found`",
            body = ErrorBody),
    ))]
fn set_site_exclusions() {}

#[utoipa::path(get, path = "/api/v1/servers/{id}/update-exclusions", tag = "updates",
    summary = "List a server's package exclusions",
    description = "The server's own exclusions, and its site's, which apply to it as well; a campaign \
may add more. `/servers/{id}/packages` and `/servers/{id}/third-party` mark the packages they match \
`excluded`.\n\n\
**Who**: any role on the server's site. **Area**: `updates`.",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 200, description = "The server's exclusions and its site's",
            body = update_exclusions::ServerView,
            example = json!({
                "exclusions": [{"manager": "snap", "pattern": "core*"}],
                "site_exclusions": [{"manager": "os", "pattern": "linux-image-*"}]
            })),
        (status = 403, description = "Outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`",
            body = ErrorBody),
    ))]
fn server_exclusions() {}

#[utoipa::path(put, path = "/api/v1/servers/{id}/update-exclusions", tag = "updates",
    summary = "Set a server's package exclusions",
    description = "Replaces the server's own exclusions with the list given; an empty list removes \
them all. Its site's stay, changed on the site. Updates then leave those packages alone on the server, as \
for a site's. A change is audited as `server.update_exclusions` with what it `added` and `removed`. Safe \
to repeat.\n\n\
**Who**: an administrator of the server's customer. **Area**: `updates`.",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    request_body(content = update_exclusions::Request, description = RULES, examples(
        ("apps" = (summary = "Keep a Flatpak and the base snaps", value = json!({"exclusions": [
            {"manager": "flatpak", "pattern": "org.mozilla.firefox"},
            {"manager": "snap", "pattern": "core*"}
        ]}))),
        ("none" = (summary = "Remove them all", value = json!({"exclusions": []}))),
    )),
    responses(
        (status = 200, description = "The server's exclusions and its site's",
            body = update_exclusions::ServerView,
            example = json!({
                "exclusions": [
                    {"manager": "flatpak", "pattern": "org.mozilla.firefox"},
                    {"manager": "snap", "pattern": "core*"}
                ],
                "site_exclusions": [{"manager": "os", "pattern": "linux-image-*"}]
            })),
        (status = 400, description = "An unknown manager, a pattern its manager does not take, one \
twice or more than 200: `invalid`", body = ErrorBody),
        (status = 403, description = "The key may not administer the server's customer: \
`forbidden`; or outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`",
            body = ErrorBody),
    ))]
fn set_server_exclusions() {}
