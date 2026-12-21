//! Tags (ADR-0240) in the OpenAPI document: merged into it by
//! [`super::openapi::build`]; the router in `mod.rs` serves the routes.

#![allow(dead_code)] // The functions exist for their `#[utoipa::path]`.

use serde_json::{json, Value};
use utoipa::OpenApi;

use super::openapi::{Common, ErrorBody};
use super::openapi_core::ex;
use super::{server_tags, tags};

#[derive(OpenApi)]
#[openapi(
    paths(list_tags, create_tag, get_tag, update_tag, remove_tag, set_server_tags),
    components(schemas(ErrorBody)),
    modifiers(&Common),
)]
pub struct Doc;

const TAG: &str = "8e9f0a1b-2c3d-4e5f-8a6b-7c8d9e0f1a2b";

fn request() -> Value {
    json!({
        "customer_id": ex::CUSTOMER, "name": "databases", "color": "blue",
        "description": "Every PostgreSQL server", "priority": 60
    })
}

fn tag() -> Value {
    json!({
        "id": TAG, "customer_id": ex::CUSTOMER, "customer_name": "acme",
        "name": "databases", "color": "blue", "description": "Every PostgreSQL server",
        "priority": 60, "server_count": 4, "can_change": true,
        "created_at": "2026-12-21T09:30:00Z", "updated_at": "2026-12-21T09:30:00Z"
    })
}

#[utoipa::path(get, path = "/api/v1/tags", tag = "servers",
    summary = "List tags",
    description = "The global tags, then those of the customers whose sites the key reads, by name. \
`server_count` counts only the servers the key reads. With `customer_id`, only the tags that may go on \
that customer's servers: the global ones and its own.\n\n\
**Who**: any role. **Area**: `servers`. Unknown parameters are 400.",
    params(tags::ListParams),
    responses(
        (status = 200, description = "The tags", body = tags::TagList,
            example = json!({"tags": [tag()]})),
        (status = 400, description = "An unknown parameter: `invalid`", body = ErrorBody),
        (status = 404, description = "The customer of the filter does not exist or is outside the key's \
reach: `not_found`", body = ErrorBody),
    ))]
fn list_tags() {}

#[utoipa::path(post, path = "/api/v1/tags", tag = "servers",
    summary = "Create a tag",
    description = "A tag groups servers and devices across sites: the database servers, production, \
Windows Server 2022. It has a name, a colour (`gray`, `blue`, `teal`, `green`, `yellow`, `orange`, `red` or \
`purple`), a description and a priority from 0 to 100 (50 by default): when two tags of a server set the same \
check or threshold, the higher priority wins, then the first name.\n\n\
A tag belongs to a customer (`customer_id`), or is global without one. People put it on servers by hand \
(`PUT /api/v1/servers/{id}/tags`). A customer's tag goes only on that customer's servers. A tag gives no \
right on a server.\n\n\
**Who**: a global administrator for a global tag; an administrator of the whole customer for its own. \
**Area**: `servers`. Audited as `tag.create`. **Not safe to repeat**: send `Idempotency-Key` to retry.",
    request_body(content = tags::TagRequest, example = json!(request())),
    responses(
        (status = 201, description = "The new tag",
            body = tags::TagView, example = json!(tag())),
        (status = 400, description = "A name missing or over 64 characters, an unknown colour, a \
priority over 100 or a description over 500 characters: `invalid`", body = ErrorBody),
        (status = 403, description = "A global tag without global administration, or a customer the \
key does not administer as a whole: `forbidden`; or outside the key's areas: `api_key_scope`",
            body = ErrorBody),
        (status = 404, description = "The customer does not exist or is outside the key's reach: \
`not_found`", body = ErrorBody),
        (status = 409, description = "A tag its servers may carry already has that name, the \
customer's own or a global one: `conflict`", body = ErrorBody),
    ))]
fn create_tag() {}

#[utoipa::path(get, path = "/api/v1/tags/{id}", tag = "servers",
    summary = "Get a tag",
    description = "One tag, as the list gives it.\n\n\
**Who**: any role that sees it. **Area**: `servers`.",
    params(("id" = uuid::Uuid, Path, description = "The tag")),
    responses(
        (status = 200, description = "The tag", body = tags::TagView, example = json!(tag())),
        (status = 404, description = "No such tag, or one the key does not see: `not_found`",
            body = ErrorBody),
    ))]
fn get_tag() {}

#[utoipa::path(put, path = "/api/v1/tags/{id}", tag = "servers",
    summary = "Change a tag",
    description = "Replaces every field, as when creating one. It stays with its customer: \
`customer_id` may be left out, or be its own.\n\n\
**Who**: as for creating it. **Area**: `servers`. Audited as `tag.update`. Safe to repeat.",
    params(("id" = uuid::Uuid, Path, description = "The tag")),
    request_body(content = tags::TagRequest, example = json!(request())),
    responses(
        (status = 200, description = "Changed", body = tags::TagView, example = json!(tag())),
        (status = 400, description = "As when creating one, or another customer: `invalid`",
            body = ErrorBody),
        (status = 403, description = "The key sees the tag but does not manage it: `forbidden`; or \
outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such tag, or one the key does not see: `not_found`",
            body = ErrorBody),
        (status = 409, description = "Another tag its servers may carry has that name: `conflict`",
            body = ErrorBody),
    ))]
fn update_tag() {}

#[utoipa::path(delete, path = "/api/v1/tags/{id}", tag = "servers",
    summary = "Remove a tag",
    description = "Removes the tag: it comes off every server.\n\n\
**Who**: as for creating it. **Area**: `servers`. Audited as `tag.delete`.",
    params(("id" = uuid::Uuid, Path, description = "The tag")),
    responses(
        (status = 204, description = "Removed"),
        (status = 403, description = "The key sees the tag but does not manage it: `forbidden`; or \
outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such tag, or one the key does not see: `not_found`",
            body = ErrorBody),
    ))]
fn remove_tag() {}

#[utoipa::path(put, path = "/api/v1/servers/{id}/tags", tag = "servers",
    summary = "Set the tags put on a server by hand",
    description = "Replaces the tags put on the server or device by hand with `tag_ids`: global tags \
or its customer's. Tags its rules put stay, whatever the list says; a tag both put by hand and by a rule \
stays by its rule when left out. The answer lists every tag of the server, by name, with how each came.\n\n\
**Who**: operator or above on the server's site. **Area**: `servers`. Audited as `server.tags`. Safe to \
repeat.",
    params(("id" = uuid::Uuid, Path, description = "The server or device")),
    request_body(content = server_tags::ServerTagsRequest, example = json!({"tag_ids": [TAG]})),
    responses(
        (status = 200, description = "Its tags now", body = server_tags::ServerTagList,
            example = json!({"tags": [
                {"id": TAG, "name": "databases", "color": "blue", "by_hand": true, "by_rule": false}
            ]})),
        (status = 400, description = "A tag that does not exist, or one of another customer: \
`invalid`", body = ErrorBody),
        (status = 403, description = "The key reads the server but may not change it: `forbidden`; or \
outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, a removed one, or one the key does not read: \
`not_found`", body = ErrorBody),
    ))]
fn set_server_tags() {}
