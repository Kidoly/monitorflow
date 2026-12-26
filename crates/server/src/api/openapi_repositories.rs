//! The OpenAPI description of package repositories (ADR-0238). Merged
//! into the document by [`super::openapi::build`]; the router in `mod.rs`
//! serves the routes.

#![allow(dead_code)] // The functions exist for their `#[utoipa::path]`.

use serde_json::json;
use utoipa::OpenApi;

use super::openapi::{Common, ErrorBody};
use super::repositories;

#[derive(OpenApi)]
#[openapi(
    paths(
        list_repositories, create_repository, read_repository_key, list_repository_templates,
        repository,
        update_repository, delete_repository,
    ),
    modifiers(&Common),
    tags(
        (name = "repositories", description = "Package repositories of any kind: an apt source or a dnf \
repository that servers install from next to their distribution, such as a vendor's (Docker, PostgreSQL, \
Proxmox) or a distribution MonitorFlow's mirrors do not carry. Each has its signing key, whose fingerprint \
a person checks against the vendor's before saving it, and an optional login, which is sealed and never \
returned. A direct repository belongs to one customer: servers download from it themselves, and the \
customer's administrators manage it. A repository copied by a mirror of this install is shared by every \
customer and managed by global administrators. Through an API key, these routes are in the \"updates\" \
area."),
    )
)]
pub(super) struct Doc;

fn key() -> serde_json::Value {
    json!({
        "fingerprint": "9DC858229FC7DD38854AE2D88D81803C0EBFCD88",
        "user_ids": ["Docker Release (CE deb) <docker@docker.com>"],
        "armored": "-----BEGIN PGP PUBLIC KEY BLOCK-----\n\nmQINBFit2ioBEADhWpZ8/wvZ6hUTiXOwQHXMAlaFHcPH9hAtr4F1y2+OYdbtMuth\n…\n-----END PGP PUBLIC KEY BLOCK-----\n"
    })
}

fn docker() -> serde_json::Value {
    json!({
        "id": "0c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f",
        "customer_id": "6f7a8b9c-0d1e-4f2a-8b3c-4d5e6f7a8b9c",
        "name": "Docker CE",
        "slug": "docker-ce",
        "delivery": "direct",
        "family": "apt",
        "url": "https://download.docker.com/linux/debian",
        "suite": "bookworm",
        "components": ["stable"],
        "architectures": [],
        "key": key(),
        "credentials": false,
        "template": "docker-ce-debian",
        "mirror_id": null,
        "created_at": "2026-12-21T09:00:00Z",
        "updated_at": "2026-12-21T09:00:00Z"
    })
}

/// List repositories
///
/// The repositories shared by every customer and those of the customers
/// the caller sees, by name. Logins are never returned, only whether a
/// repository has one.
///
/// Any role. Through an API key: the "updates" area.
#[utoipa::path(get, path = "/api/v1/repositories", tag = "repositories",
    params(repositories::ListParams),
    responses(
        (status = 200, description = "The repositories", body = repositories::List,
            example = json!({ "repositories": [docker()] })),
        (status = 400, body = ErrorBody, description = "An unknown parameter: `invalid`"),
        (status = 403, body = ErrorBody, description = "No role: `forbidden`; a key outside the \
\"updates\" area: `api_key_scope`"),
    ))]
fn list_repositories() {}

/// Add a repository
///
/// `delivery` `direct` (the default): a repository one customer's servers
/// download from themselves, managed by that customer's administrators.
/// `delivery` `mirror`: a mirror of this install copies it, named after
/// its short name and trusting its key alone, and it is shared by every
/// customer, managed by global administrators; `mode` is `on_demand` (the
/// default) or `full`. A mirror copies one tree: no dnf variables in the
/// URL and no flat apt repository. A login needs an https URL; through a
/// mirror, only the central server sends it, on demand only (`full` would
/// leave it in aptly's and reposync's files). `key`
/// is the key as `POST /api/v1/repositories/key` answered it, with the
/// fingerprint the person checked against the vendor's: the repository is
/// refused when the key has another one. With `template`, the key must
/// also be the one the template's vendor documents, and a login is needed
/// when the template says so. The short name, made from the name when
/// absent, names its files on servers and never changes.
/// Audited as `repository.create`, with the key's fingerprint and never
/// the login.
///
/// Administrators of the customer, or global ones; global administrators
/// for a mirror's. Through an API key: access "Administer" and the
/// "updates" area.
#[utoipa::path(post, path = "/api/v1/repositories", tag = "repositories",
    request_body(content = repositories::CreateRequest, example = json!({
        "customer_id": "6f7a8b9c-0d1e-4f2a-8b3c-4d5e6f7a8b9c",
        "name": "Docker CE",
        "family": "apt",
        "url": "https://download.docker.com/linux/debian",
        "suite": "bookworm",
        "components": ["stable"],
        "key": {
            "armored": "-----BEGIN PGP PUBLIC KEY BLOCK-----\n…\n-----END PGP PUBLIC KEY BLOCK-----\n",
            "fingerprint": "9DC8 5822 9FC7 DD38 854A  E2D8 8D81 803C 0EBF CD88"
        },
        "template": "docker-ce-debian"
    })),
    responses(
        (status = 201, description = "The repository", body = repositories::View, example = json!(docker())),
        (status = 400, body = ErrorBody, description = "A field fails its check, the key does not \
have the fingerprint confirmed or is not the template's, or the template's login is missing: \
`invalid`"),
        (status = 403, body = ErrorBody, description = "Not an administrator of the customer, or not \
a global administrator for a mirror's: `forbidden`"),
        (status = 404, body = ErrorBody, description = "No such customer: `not_found`"),
        (status = 409, body = ErrorBody, description = "Its short name is taken, by another repository \
of the customer or by a mirror: `name_taken`; or the mirror tools are not available: `conflict`"),
    ))]
fn create_repository() {}

/// Read a repository key
///
/// Reads an OpenPGP public key, pasted as `armored` or downloaded by the
/// central server from `url` (armored or binary, at most 256 KiB, no
/// redirect followed), and answers its fingerprint and user IDs for a
/// person to check against the vendor's documentation. Changes nothing.
/// With `template`, the central server downloads the key from the
/// template's vendor, following its redirects, and answers it only when it
/// has the template's fingerprint, alone when the file holds several.
/// Only global administrators may have it downloaded from a private
/// address.
///
/// Any administrator. Through an API key: access "Administer" and the
/// "updates" area.
#[utoipa::path(post, path = "/api/v1/repositories/key", tag = "repositories",
    request_body(content = repositories::KeyLookup, example = json!({
        "url": "https://download.docker.com/linux/debian/gpg"
    })),
    responses(
        (status = 200, description = "The key", body = repositories::KeyView, example = json!(key())),
        (status = 400, body = ErrorBody, description = "Not exactly one of `armored`, `url` and \
`template`, a URL that cannot be downloaded, or what it holds is not one public key or not the \
template's: `invalid`"),
        (status = 403, body = ErrorBody, description = "Not an administrator: `forbidden`"),
    ))]
fn read_repository_key() {}

/// List repository templates
///
/// Vendors' repositories ready to fill, such as Docker CE, PostgreSQL
/// (PGDG) or EPEL. Each gives the URL, the components, where the vendor
/// publishes its key, that key's fingerprint, and in `releases` the
/// distributions it serves with the URL and suite of each. The templates
/// of one `product` differ by the distributions they serve.
///
/// Read the key with `POST /api/v1/repositories/key` and `template`, then
/// add the repository with `template` set and the `url` and `suite` of the
/// distribution chosen: it is refused unless the key is the template's.
/// `fingerprint_published` is false when the vendor publishes no
/// fingerprint: it was then read from the vendor's key, which signs the
/// repository. For a mirror, replace the variables of a dnf URL:
/// `$releasever` with the release's `releasever`, `$basearch` with an
/// architecture. A template needing a login says so in `credentials`, and
/// `note` says what to give.
///
/// Any role. Through an API key: the "updates" area.
#[utoipa::path(get, path = "/api/v1/repositories/templates", tag = "repositories",
    responses(
        (status = 200, description = "The templates", body = repositories::TemplateList,
            example = json!({ "templates": [{
                "key": "docker-ce-debian",
                "vendor": "Docker",
                "product": { "en": "Docker CE", "fr": "Docker CE" },
                "about": { "en": "Containers", "fr": "Conteneurs" },
                "name": { "en": "Docker CE for Debian", "fr": "Docker CE pour Debian" },
                "docs": "https://docs.docker.com/engine/install/debian/",
                "family": "apt",
                "url": "https://download.docker.com/linux/debian",
                "suites": ["trixie", "bookworm"],
                "components": ["stable"],
                "architectures": [],
                "releases": [{ "id": "debian-13", "name": "Debian 13",
                    "url": "https://download.docker.com/linux/debian", "suite": "trixie", "releasever": "" }],
                "key_url": "https://download.docker.com/linux/debian/gpg",
                "fingerprint": "9DC858229FC7DD38854AE2D88D81803C0EBFCD88",
                "fingerprint_published": true,
                "credentials": false,
                "note": null
            }] })),
        (status = 403, body = ErrorBody, description = "No role: `forbidden`"),
    ))]
fn list_repository_templates() {}

/// Read a repository
///
/// Never the login, only whether there is one.
///
/// Any role that sees its customer; anyone for a shared one. Through an
/// API key: the "updates" area.
#[utoipa::path(get, path = "/api/v1/repositories/{id}", tag = "repositories",
    params(("id" = uuid::Uuid, Path, description = "The repository")),
    responses(
        (status = 200, description = "The repository", body = repositories::View, example = json!(docker())),
        (status = 404, body = ErrorBody, description = "No such repository, or not visible: `not_found`"),
    ))]
fn repository() {}

/// Change a repository
///
/// Only the fields given change. A new key needs the fingerprint the
/// person confirmed, as when adding. `credentials` set to `null` removes
/// the login; absent, it stays. The customer, the short name, the family
/// and the delivery never change, nor the source and key of a repository
/// a mirror copies (add another one); its login may change, as when a
/// subscription is renewed, and the next download uses it. Audited as
/// `repository.update`, with the names of the fields that changed.
///
/// Administrators of its customer; global administrators for a shared
/// one. Through an API key: access "Administer" and the "updates" area.
#[utoipa::path(patch, path = "/api/v1/repositories/{id}", tag = "repositories",
    params(("id" = uuid::Uuid, Path, description = "The repository")),
    request_body(content = repositories::UpdateRequest, example = json!({
        "suite": "trixie",
        "credentials": null
    })),
    responses(
        (status = 200, description = "The repository", body = repositories::View, example = json!(docker())),
        (status = 400, body = ErrorBody, description = "A field fails its check: `invalid`"),
        (status = 403, body = ErrorBody, description = "Not allowed to change it: `forbidden`"),
        (status = 404, body = ErrorBody, description = "No such repository, or not visible: `not_found`"),
    ))]
fn update_repository() {}

/// Remove a repository
///
/// Audited as `repository.delete`. A mirror's repository takes its mirror
/// with it, removed in the background (`mirror.delete`), unless a
/// campaign or a relay still uses the mirror. One assigned to a site or a
/// server is removed there first.
///
/// Administrators of its customer; global administrators for a shared
/// one. Through an API key: access "Administer" and the "updates" area.
#[utoipa::path(delete, path = "/api/v1/repositories/{id}", tag = "repositories",
    params(("id" = uuid::Uuid, Path, description = "The repository")),
    responses(
        (status = 204, description = "Removed"),
        (status = 403, body = ErrorBody, description = "Not allowed to remove it: `forbidden`"),
        (status = 404, body = ErrorBody, description = "No such repository, or not visible: `not_found`"),
        (status = 409, body = ErrorBody, description = "Assigned to a site or a server, or its mirror \
is still used, by what: `conflict`"),
    ))]
fn delete_repository() {}
