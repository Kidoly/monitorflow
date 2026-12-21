//! Tags (ADR-0240) in the OpenAPI document: merged into it by
//! [`super::openapi::build`]; the router in `mod.rs` serves the routes.

#![allow(dead_code)] // The functions exist for their `#[utoipa::path]`.

use serde_json::{json, Value};
use utoipa::OpenApi;

use super::openapi::{Common, ErrorBody};
use super::openapi_core::ex;
use super::{sensors, server_tags, tag_rules, tags, thresholds};

#[derive(OpenApi)]
#[openapi(
    paths(
        list_tags, create_tag, get_tag, update_tag, remove_tag, preview_tags, set_server_tags,
        tag_sensor_configs, create_tag_sensor_config, tag_thresholds, create_tag_threshold,
        tag_sensors_effective, tag_thresholds_effective,
    ),
    components(schemas(ErrorBody)),
    modifiers(&Common),
)]
pub struct Doc;

pub(super) const TAG: &str = "8e9f0a1b-2c3d-4e5f-8a6b-7c8d9e0f1a2b";

fn rules() -> Value {
    json!([
        {"software": "postgresql*"},
        {"system": "linux", "hostname": "db-*", "site_id": ex::SITE}
    ])
}

fn request() -> Value {
    json!({
        "customer_id": ex::CUSTOMER, "name": "databases", "color": "blue",
        "description": "Every PostgreSQL server", "priority": 60, "rules": rules()
    })
}

fn tag() -> Value {
    json!({
        "id": TAG, "customer_id": ex::CUSTOMER, "customer_name": "acme",
        "name": "databases", "color": "blue", "description": "Every PostgreSQL server",
        "priority": 60,
        "rules": [
            {"system": null, "version": null, "site_id": null, "hostname": null,
             "software": "postgresql*", "service": null},
            {"system": "linux", "version": null, "site_id": ex::SITE, "hostname": "db-*",
             "software": null, "service": null}
        ],
        "server_count": 4, "can_change": true,
        "created_at": "2026-12-21T09:30:00Z", "updated_at": "2026-12-21T09:30:00Z"
    })
}

#[utoipa::path(get, path = "/api/v1/tags", tag = "servers",
    summary = "List tags",
    description = "The global tags, then those of the customers whose sites the key reads, by name. \
A tag's `rules` are given only where the key manages it, as a global tag's rules may name a site of any \
customer; `server_count` counts only the servers the key reads. With `customer_id`, only the tags that \
may go on that customer's servers: the global ones and its own.\n\n\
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
(`PUT /api/v1/servers/{id}/tags`), and its `rules` put it on every server one of them matches, now and as \
servers arrive or change: a rule sets one or more of `system` (`linux` for any Linux family, `debian`, \
`rhel`, `windows` or `device`), `version` (a pattern on the system and version the agent reports), \
`site_id`, `hostname`, `software` (a Linux package, a third-party app or a Windows program) and `service` \
(a service of the inventory or one discovery saw running), and matches when all of them hold. Patterns \
take `*` and `?`, match the whole value and ignore case. A customer's tag goes only on that customer's \
servers. A tag gives no right on a server.\n\n\
**Who**: a global administrator for a global tag; an administrator of the whole customer for its own. \
**Area**: `servers`. Audited as `tag.create`. **Not safe to repeat**: send `Idempotency-Key` to retry.",
    request_body(content = tags::TagRequest, example = json!(request())),
    responses(
        (status = 201, description = "The new tag, on the servers its rules match now",
            body = tags::TagView, example = json!(tag())),
        (status = 400, description = "A name missing or over 64 characters, an unknown colour, a \
priority over 100, a description over 500 characters, over 20 rules, a rule without a condition, listed \
twice, with an unknown system, an empty pattern or one over 256 characters, or a site of another customer: \
`invalid`", body = ErrorBody),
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
    description = "Replaces every field, as when creating one, and puts the tag on the servers its \
new rules match now, taking it off those they no longer match unless it was put there by hand. It stays \
with its customer: `customer_id` may be left out, or be its own.\n\n\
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
    description = "Removes the tag: it comes off every server, with its rules, checks and \
thresholds. Refused while something follows the tag or plans from it (an automation rule, a \
campaign, a silence not ended); the answer names them, to change, end or remove first. Script runs and campaign runs made \
already keep their servers.\n\n\
**Who**: as for creating it. **Area**: `servers`. Audited as `tag.delete`.",
    params(("id" = uuid::Uuid, Path, description = "The tag")),
    responses(
        (status = 204, description = "Removed"),
        (status = 403, description = "The key sees the tag but does not manage it: `forbidden`; or \
outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such tag, or one the key does not see: `not_found`",
            body = ErrorBody),
        (status = 409, description = "Something follows the tag, and `error` names it: `conflict`",
            body = ErrorBody),
    ))]
fn remove_tag() {}

#[utoipa::path(post, path = "/api/v1/tags/preview", tag = "servers",
    summary = "Preview the servers rules match",
    description = "The servers and devices the key reads that `rules` would put a tag on now, among \
those of `customer_id` when given: their number and the first 100 by site and name. Nothing is saved, so \
rules can be tried before a tag is made or changed.\n\n\
**Who**: as for making a tag of that customer, or a global one without `customer_id`. **Area**: \
`servers`. Safe to repeat.",
    request_body(content = tag_rules::PreviewRequest,
        example = json!({"customer_id": ex::CUSTOMER, "rules": rules()})),
    responses(
        (status = 200, description = "What the rules match", body = tag_rules::Preview,
            example = json!({"total": 1, "servers": [
                {"id": ex::SERVER, "hostname": "db-1", "site_id": ex::SITE, "site_name": "paris"}
            ]})),
        (status = 400, description = "No rule, or a rule as creating a tag refuses: `invalid`",
            body = ErrorBody),
        (status = 403, description = "As for creating a tag: `forbidden`; or outside the key's areas: \
`api_key_scope`", body = ErrorBody),
        (status = 404, description = "The customer does not exist or is outside the key's reach: \
`not_found`", body = ErrorBody),
    ))]
fn preview_tags() {}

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

/// A tag's row checking PostgreSQL every minute.
fn tag_sensor_config() -> Value {
    ex::merge(
        ex::sensor_config(),
        json!({
            "site_id": null, "tag_id": TAG, "kind": "systemd", "name": "services",
            "params": {"units": "postgresql.service"}
        }),
    )
}

/// A tag's row warning earlier on disk space.
fn tag_threshold() -> Value {
    ex::merge(
        ex::threshold(),
        json!({
            "site_id": null, "tag_id": TAG, "metric": "monitorflow_disk_used_ratio",
            "comparison": ">", "warning": 0.75, "critical": 0.9, "duration_s": 300
        }),
    )
}

#[utoipa::path(get, path = "/api/v1/tags/{id}/sensor_configs", tag = "sensors",
    summary = "List a tag's sensor rows",
    description = "The rows set on the tag (ADR-0240), which every server with the tag inherits over its \
site's rows, by name and instance, in full.\n\n\
**Who**: any role that sees the tag. **Area**: `alerts`.",
    params(("id" = uuid::Uuid, Path, description = "The tag")),
    responses(
        (status = 200, description = "The tag's rows", body = sensors::EntryList,
            example = json!({"entries": [tag_sensor_config()]})),
        (status = 404, description = "No such tag, or one the key does not see: `not_found`",
            body = ErrorBody),
    ))]
fn tag_sensor_configs() {}

#[utoipa::path(post, path = "/api/v1/tags/{id}/sensor_configs", tag = "sensors",
    summary = "Add a sensor row to a tag",
    description = "Adds a sensor to every server and device with the tag, now and as the tag comes and \
goes, or replaces the sensor of the same name and instance that their site or the built-in checks give; with \
`enabled: false`, removes it. A server's own row still wins over its tags'; between two tags of a server, the \
higher priority wins, then the first in alphabetical order. The body and its rules are those of a site's \
row (`POST /api/v1/sites/{id}/sensor_configs`): a tag's checks run on agents, never from a relay. A plugin \
check needs a plugin that every server the tag may go on can use. Audited as `sensor_config.create`.\n\n\
**Who**: those who manage the tag: a global administrator for a global tag, an administrator of the whole \
customer for its own. **Area**: `alerts`.",
    params(("id" = uuid::Uuid, Path, description = "The tag")),
    request_body(content = sensors::EntryRequest, example = json!({
        "kind": "systemd", "name": "services", "interval_ms": 30000,
        "params": {"units": "postgresql.service"}
    })),
    responses(
        (status = 201, description = "The new row", body = sensors::Entry,
            example = json!(tag_sensor_config())),
        (status = 400, description = "The row is not valid, and `error` says why: `invalid`",
            body = ErrorBody),
        (status = 403, description = "The key sees the tag but does not manage it: `forbidden`; or \
outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such tag, or one the key does not see: `not_found`",
            body = ErrorBody),
        (status = 409, description = "The tag has a row with this name and instance already: \
`conflict`", body = ErrorBody),
    ))]
fn create_tag_sensor_config() {}

#[utoipa::path(get, path = "/api/v1/tags/{id}/thresholds", tag = "thresholds",
    summary = "List a tag's threshold rows",
    description = "The rows set on the tag (ADR-0240), which every server with the tag inherits over its \
site's rows, by metric and instance (the row for every instance first), in full.\n\n\
**Who**: any role that sees the tag. **Area**: `alerts`.",
    params(("id" = uuid::Uuid, Path, description = "The tag")),
    responses(
        (status = 200, description = "The tag's rows", body = thresholds::EntryList,
            example = json!({"entries": [tag_threshold()]})),
        (status = 404, description = "No such tag, or one the key does not see: `not_found`",
            body = ErrorBody),
    ))]
fn tag_thresholds() {}

#[utoipa::path(post, path = "/api/v1/tags/{id}/thresholds", tag = "thresholds",
    summary = "Add a threshold row to a tag",
    description = "Sets a threshold for every server and device with the tag, now and as the tag comes \
and goes, replacing the one of the same metric, instance and kind that their site or the built-in \
thresholds give; with `enabled: false`, turns it off. A server's own row still wins over its tags'; between \
two tags of a server, the higher priority wins, then the first in alphabetical order. The body and its rules \
are those of a site's row (`POST /api/v1/sites/{id}/thresholds`). Audited as `threshold.create`.\n\n\
**Who**: those who manage the tag: a global administrator for a global tag, an administrator of the whole \
customer for its own. **Area**: `alerts`.",
    params(("id" = uuid::Uuid, Path, description = "The tag")),
    request_body(content = thresholds::EntryRequest, example = json!({
        "metric": "monitorflow_disk_used_ratio", "comparison": ">",
        "warning": 0.75, "critical": 0.9, "duration_s": 300
    })),
    responses(
        (status = 201, description = "The new row", body = thresholds::Entry,
            example = json!(tag_threshold())),
        (status = 400, description = "The row is not valid, and `error` says why: `invalid`",
            body = ErrorBody),
        (status = 403, description = "The key sees the tag but does not manage it: `forbidden`; or \
outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such tag, or one the key does not see: `not_found`",
            body = ErrorBody),
        (status = 409, description = "The tag has a row for this metric and instance already: \
`conflict`", body = ErrorBody),
    ))]
fn create_tag_threshold() {}

/// The built-in checks and the tag's PostgreSQL check.
fn tag_effective_sensors() -> Value {
    let builtin = |kind: &str| {
        json!({"origin": "default", "entry_id": null, "kind": kind, "name": kind,
               "instance": "", "interval_ms": 60000, "timeout_ms": null, "params": {}})
    };
    json!([
        builtin("cpu"), builtin("disk"), builtin("memory"),
        {"origin": "tag", "entry_id": ex::SENSOR_CONFIG, "tag": {"id": TAG, "name": "databases"},
         "kind": "systemd", "name": "services", "instance": "", "interval_ms": 30000,
         "timeout_ms": null, "params": {"units": "postgresql.service"}}
    ])
}

/// The built-in thresholds, the site's row of the example made the tag's.
fn tag_effective_thresholds() -> Value {
    let mut rows = ex::effective_thresholds();
    for row in rows.as_array_mut().into_iter().flatten() {
        if row["origin"] == "site" {
            row["origin"] = json!("tag");
            row["tag"] = json!({"id": TAG, "name": "databases"});
        }
    }
    rows
}

#[utoipa::path(get, path = "/api/v1/tags/{id}/sensors", tag = "sensors",
    summary = "Get a tag's effective sensors",
    description = "What the tag brings (ADR-0240): the built-in checks overlaid with the tag's rows, as a \
server with only this tag, on a site without rows, runs them. The tag's own have `origin` `tag`; a check \
the tag turns off is absent. A server's own rows and its site's still apply as usual.\n\n\
**Who**: any role that sees the tag. **Area**: `alerts`.",
    params(("id" = uuid::Uuid, Path, description = "The tag")),
    responses(
        (status = 200, description = "The tag's effective sensors", body = sensors::TagEffective,
            example = json!({"tag_id": TAG, "check_interval_ms": 60000, "sensors": tag_effective_sensors()})),
        (status = 404, description = "No such tag, or one the key does not see: `not_found`",
            body = ErrorBody),
    ))]
fn tag_sensors_effective() {}

#[utoipa::path(get, path = "/api/v1/tags/{id}/thresholds/effective", tag = "thresholds",
    summary = "Get a tag's effective thresholds",
    description = "What the tag brings (ADR-0240): the built-in thresholds overlaid with the tag's rows, \
muted ones included, as a server with only this tag, on a site without rows, gets them. The tag's own have \
`origin` `tag`.\n\n\
**Who**: any role that sees the tag. **Area**: `alerts`.",
    params(("id" = uuid::Uuid, Path, description = "The tag")),
    responses(
        (status = 200, description = "The tag's effective thresholds", body = thresholds::TagEffective,
            example = json!({"tag_id": TAG, "thresholds": tag_effective_thresholds()})),
        (status = 404, description = "No such tag, or one the key does not see: `not_found`",
            body = ErrorBody),
    ))]
fn tag_thresholds_effective() {}
