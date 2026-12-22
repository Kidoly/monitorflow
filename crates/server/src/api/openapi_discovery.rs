//! The OpenAPI description of how often agents look at what runs, per
//! site, and "Scan now" per server (ADR-0232). Merged into the document by
//! [`super::openapi::build`]; the router in `mod.rs` serves the routes.

#![allow(dead_code)] // The functions exist for their `#[utoipa::path]`.

use serde_json::json;
use utoipa::OpenApi;

use super::discovery_settings;
use super::openapi::{Common, ErrorBody};

#[derive(OpenApi)]
#[openapi(
    paths(site_discovery_interval, set_site_discovery_interval, server_discovery, scan_server),
    components(schemas(discovery_settings::DiscoveryScan)),
    modifiers(&Common),
)]
pub struct Doc;

fn state() -> serde_json::Value {
    json!({
        "interval_s": 300,
        "takes_settings": true,
        "scan": {"requested_at": "2026-12-21T09:14:02Z", "answered_at": null, "waiting": true},
    })
}

#[utoipa::path(get, path = "/api/v1/sites/{id}/discovery-interval", tag = "sensors",
    summary = "Read how often a site's agents look at what runs",
    description = "Seconds between two looks of the site's agents at what runs on their machine (services, \
listening ports, mounted file systems), from which checks are recommended. 300 until someone sets it.\n\n\
**Who**: any role on the site. **Area**: `servers`.",
    params(("id" = uuid::Uuid, Path, description = "The site")),
    responses(
        (status = 200, description = "The interval", body = discovery_settings::DiscoveryInterval,
            example = json!({"interval_s": 300})),
        (status = 403, description = "Outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such site, or outside the key's reach: `not_found`",
            body = ErrorBody),
    ))]
fn site_discovery_interval() {}

#[utoipa::path(put, path = "/api/v1/sites/{id}/discovery-interval", tag = "sensors",
    summary = "Set how often a site's agents look at what runs",
    description = "Sets how often the site's agents look at what runs on their machine, from 60 seconds to \
86400 (24 hours). Connected agents get it within seconds, counted from their last look; agents too old to \
take it keep looking every 5 minutes (`GET /api/v1/servers/{id}/discovery` says which). Audited as \
`site.discovery_interval` with the old and new values when it changes. Safe to repeat.\n\n\
**Who**: operator or above (\"Read and change\") on the site. **Area**: `servers`.",
    params(("id" = uuid::Uuid, Path, description = "The site")),
    request_body(content = discovery_settings::DiscoveryInterval, examples(
        ("hourly" = (summary = "Every hour", value = json!({"interval_s": 3600}))),
        ("default" = (summary = "Back to every 5 minutes", value = json!({"interval_s": 300}))),
    )),
    responses(
        (status = 200, description = "The interval as set", body = discovery_settings::DiscoveryInterval,
            example = json!({"interval_s": 3600})),
        (status = 400, description = "Under 60 seconds or over 24 hours, or not the expected JSON: \
`invalid`", body = ErrorBody),
        (status = 403, description = "The key may only read the site: `forbidden`; or outside the \
key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such site, or outside the key's reach: `not_found`",
            body = ErrorBody),
    ))]
fn set_site_discovery_interval() {}

#[utoipa::path(get, path = "/api/v1/servers/{id}/discovery", tag = "sensors",
    summary = "Read how a server's agent looks at what runs",
    description = "The interval of the server's site, whether its agent takes it and \"Scan now\" \
(`takes_settings`: false for agents too old, which look every 5 minutes, and for servers without an agent), \
and the server's last scan: when it was asked, when the agent answered, and whether it still waits. A scan \
waits until the agent's report comes, or 10 minutes.\n\n\
**Who**: any role on the server's site. **Area**: `servers`.",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 200, description = "The server's discovery", body = discovery_settings::DiscoveryState,
            example = json!(state())),
        (status = 403, description = "Outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`",
            body = ErrorBody),
    ))]
fn server_discovery() {}

#[utoipa::path(post, path = "/api/v1/servers/{id}/discovery/scan", tag = "sensors",
    summary = "Ask a server's agent to look at what runs now",
    description = "The agent looks at once (or 10 seconds after its last look) and sends what it sees, \
even when nothing changed, so `GET /api/v1/servers/{id}/recommendations` follows within seconds. The answer \
is the server's discovery with the new scan waiting; `scan.answered_at` is set when the report came. Each \
call asks for a new scan, which replaces the last. Audited as `discovery.scan`.\n\n\
**Who**: operator or above (\"Read and change\") on the server's site. **Area**: `servers`.",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 202, description = "Asked", body = discovery_settings::DiscoveryState, example = json!(state())),
        (status = 403, description = "The key may only read the server's site: `forbidden`; or outside \
the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`",
            body = ErrorBody),
        (status = 409, description = "`conflict`: the server's agent is too old to take it, or there is \
no agent, or it is not connected", body = ErrorBody),
    ))]
fn scan_server() {}
