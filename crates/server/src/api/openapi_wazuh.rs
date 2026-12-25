//! Wazuh in the OpenAPI document (ADR-0247): merged into it by
//! [`super::openapi::build`].

#![allow(dead_code)] // The functions exist for their `#[utoipa::path]`.

use serde_json::{json, Value};
use utoipa::OpenApi;

use super::openapi::{Common, ErrorBody};
use super::{wazuh, wazuh_servers};

#[derive(OpenApi)]
#[openapi(
    paths(get_wazuh_connection, put_wazuh_connection, delete_wazuh_connection, test_wazuh_connection,
          list_wazuh_servers, list_wazuh_agents, put_wazuh_link, delete_wazuh_link, confirm_wazuh_links,
          get_server_wazuh, list_server_wazuh_vulnerabilities, list_server_wazuh_alerts),
    components(schemas(ErrorBody)),
    modifiers(&Common),
    tags((name = "wazuh", description = "Wazuh beside monitoring: MonitorFlow reads a Wazuh deployment, \
4.x or 5.x, and never writes to it. One connection per installation, managed by global administrators (a \
key with every reach), since one Wazuh serves every customer: the server API (port 55000) with an account \
whose role has the policy `agents_read_agents`, and optionally the indexer (port 9200) with an account that \
may read `wazuh-alerts-*` and `wazuh-states-vulnerabilities-*` (4.x) or `wazuh-findings-v5-*` and \
`wazuh-states-vulnerabilities*` (5.x). Passwords are write-only: they are sealed at rest and never \
answered. Certificates are always checked, by the central server's authorities or by a SHA-256 fingerprint \
the test shows and the connection keeps.\n\n\
Every two minutes MonitorFlow lists the agents, matches each to a server, and writes gauges about the server: \
`monitorflow_wazuh_agent_connected` (0 or 1, once the agent was seen connected and while the server runs), \
`monitorflow_wazuh_alerts` (instances `high`, levels 12 to 14 or `high`, and `critical`, level 15 or \
`critical`: alerts of the last hour, without those of the vulnerability detector) and \
`monitorflow_wazuh_vulnerabilities` (instances `critical`, `high`, `medium`, `low`). Built-in thresholds open \
incidents on the first two; change them like any other."))
)]
pub(super) struct Doc;

const PRINT: &str = "5A:0F:3C:91:7E:22:B8:46:D1:09:EF:73:2C:A4:58:9B:10:67:FD:3E:84:C5:2A:7D:B3:16:E9:40:8F:D2:6B:35";

fn connection() -> Value {
    json!({
        "enabled": true,
        "api": {
            "url": "https://wazuh.example.com:55000",
            "user": "monitorflow",
            "fingerprint": PRINT,
            "password_error": null,
            "last_success_at": "2026-12-24T09:30:00Z",
            "error": null,
            "error_reason": null,
            "failing_since": null,
        },
        "indexer": {
            "url": "https://wazuh.example.com:9200",
            "user": "monitorflow",
            "fingerprint": null,
            "password_error": null,
            "last_success_at": "2026-12-24T09:00:00Z",
            "error": "no answer from wazuh.example.com in time",
            "error_reason": "timeout",
            "failing_since": "2026-12-24T09:02:00Z",
        },
        "dashboard_url": "https://wazuh.example.com",
        "version": "4.14.12",
        "outage_since": null,
        "created_at": "2026-12-23T14:00:00Z",
        "updated_at": "2026-12-23T14:00:00Z",
    })
}

fn request() -> Value {
    json!({
        "api": {
            "url": "https://wazuh.example.com:55000",
            "user": "monitorflow",
            "password": "the account's password",
            "fingerprint": PRINT,
        },
        "indexer": {
            "url": "https://wazuh.example.com:9200",
            "user": "monitorflow",
            "password": "the other account's password",
        },
        "dashboard_url": "https://wazuh.example.com",
        "enabled": true,
    })
}

/// Read the Wazuh connection
///
/// The connection without its passwords, with how each service last
/// answered, or `null` when none is set up. Global administrators only.
#[utoipa::path(get, path = "/api/v1/wazuh/connection", tag = "wazuh",
    responses(
        (status = 200, description = "The connection, or `null`", body = wazuh::ConnectionState, example = json!({
            "connection": connection(),
        })),
        (status = 403, description = "Not a global administrator: `forbidden`; `api_key_scope`", body = ErrorBody),
    ))]
fn get_wazuh_connection() {}

/// Set up or change the Wazuh connection
///
/// Replaces every setting; an `indexer` left out is removed. Saving tests
/// nothing: test first with the same body. An empty or absent `password`
/// keeps the stored one, only for the same address. A new address of the
/// server API forgets the agents and the matches no person made. Audited
/// as `wazuh.connection.create` or `wazuh.connection.update`, without the
/// passwords. Safe to repeat.
#[utoipa::path(put, path = "/api/v1/wazuh/connection", tag = "wazuh",
    request_body(content = wazuh::ConnectionRequest, example = json!(request())),
    responses(
        (status = 200, description = "Saved", body = wazuh::ConnectionView, example = json!(connection())),
        (status = 400, description = "`invalid`: an address that is not https or holds a user or a path, a missing user, a missing password for a new address, something that is not a SHA-256 fingerprint", body = ErrorBody),
        (status = 403, description = "Not a global administrator: `forbidden`; `api_key_scope`", body = ErrorBody),
    ))]
fn put_wazuh_connection() {}

/// Remove the Wazuh connection
///
/// MonitorFlow stops reading Wazuh and forgets its agents and every match.
/// Audited as `wazuh.connection.delete`.
#[utoipa::path(delete, path = "/api/v1/wazuh/connection", tag = "wazuh",
    responses(
        (status = 204, description = "Removed"),
        (status = 403, description = "Not a global administrator: `forbidden`; `api_key_scope`", body = ErrorBody),
        (status = 404, description = "`not_found`: no connection is set up", body = ErrorBody),
    ))]
fn delete_wazuh_connection() {}

/// Test the Wazuh connection
///
/// Signs in to the server API and lists its agents, then searches the
/// indexer, read-only. The body's values are tested, so a form can be
/// tested before it is saved; a password left out is the stored one, for
/// the same address. `{}` tests the stored connection and records the
/// outcome on it. A failure is answered with 200 and its `reason`. On
/// `certificate`, nothing was sent to the service: compare the fingerprint
/// answered with the one read on the Wazuh server, then send it back as
/// `fingerprint`.
#[utoipa::path(post, path = "/api/v1/wazuh/connection/test", tag = "wazuh",
    request_body(content = wazuh::ConnectionRequest, example = json!(request())),
    responses(
        (status = 200, description = "How each service answered", body = wazuh::TestResult, example = json!({
            "api": {
                "ok": true,
                "reason": null,
                "error": null,
                "certificate": {
                    "fingerprint": PRINT,
                    "subject": "wazuh.com",
                    "expires_at": 1_829_800_000,
                    "trusted": false,
                },
            },
            "indexer": {
                "ok": false,
                "reason": "login",
                "error": "wazuh.example.com answered 401 to a search",
                "certificate": null,
            },
            "version": "4.14.12",
            "agents": 42,
        })),
        (status = 400, description = "`invalid`: as when saving", body = ErrorBody),
        (status = 403, description = "Not a global administrator: `forbidden`; `api_key_scope`", body = ErrorBody),
        (status = 409, description = "`conflict`: `{}` was sent and no connection is set up", body = ErrorBody),
    ))]
fn test_wazuh_connection() {}

fn coverage() -> Value {
    json!({
        "server_id": "0d3f6a52-8c1b-4e7d-9a20-5b6c7d8e9f01",
        "hostname": "web-01",
        "site_id": "9a3c1e52-6b7d-4f8e-a1b2-c3d4e5f60718",
        "site_name": "paris",
        "customer_id": "4f7d1c2e-0a5b-4c3d-9e8f-1a2b3c4d5e6f",
        "customer_name": "Example Industries",
        "state": "connected",
        "chosen": false,
        "agent": {
            "id": "001",
            "name": "web-01",
            "version": "4.14.12",
            "last_keep_alive": "2026-12-24T09:29:51Z",
        },
        "candidate": null,
        "vulnerabilities": {"critical": 2, "high": 17, "medium": 64, "low": 9},
        "alerts": {"critical": 0, "high": 1},
    })
}

/// `more` with how fresh Wazuh's data is.
fn reading(more: Value) -> Value {
    let mut body = json!({
        "enabled": true,
        "read_at": "2026-12-24T09:30:00Z",
        "failing_since": null,
        "indexer": true,
        "indexer_failing_since": null,
        "outage_since": null,
        "dashboard_url": "https://wazuh.example.com",
    });
    if let (Some(body), Value::Object(more)) = (body.as_object_mut(), more) {
        body.extend(more);
    }
    body
}

/// List servers and what Wazuh says of them
///
/// Every server with an agent of MonitorFlow, by name: whether its Wazuh
/// agent is connected, disconnected or was never connected, or why none is
/// known, with its vulnerabilities by severity and its serious alerts of
/// the last hour. Read from MonitorFlow, as of `read_at`. Nothing of an
/// agent is shown before its match is sure.
///
/// **Who**: any role, for the sites it covers. **Area**: `servers`.
#[utoipa::path(get, path = "/api/v1/wazuh/servers", tag = "wazuh",
    responses(
        (status = 200, description = "The servers", body = wazuh_servers::ServerList, example = json!(reading(json!({
            "servers": [coverage()],
        })))),
        (status = 403, description = "`forbidden`: no role; `api_key_scope`", body = ErrorBody),
    ))]
fn list_wazuh_servers() {}

/// List Wazuh's agents
///
/// Every agent the connection's account sees, by name, with the server it
/// is on. Read from MonitorFlow. Global administrators only, as it names
/// every customer's machines.
#[utoipa::path(get, path = "/api/v1/wazuh/agents", tag = "wazuh",
    responses(
        (status = 200, description = "The agents", body = wazuh_servers::AgentList, example = json!({
            "agents": [{
                "id": "001",
                "name": "web-01",
                "addresses": ["192.0.2.4"],
                "status": "active",
                "version": "4.14.12",
                "platform": "debian",
                "last_keep_alive": "2026-12-24T09:29:51Z",
                "server_id": "0d3f6a52-8c1b-4e7d-9a20-5b6c7d8e9f01",
                "server_name": "web-01",
            }],
        })),
        (status = 403, description = "Not a global administrator: `forbidden`; `api_key_scope`", body = ErrorBody),
    ))]
fn list_wazuh_agents() {}

/// Choose a server's Wazuh agent
///
/// `linked` with an `agent_id`, `none` when no agent of Wazuh is this
/// server's, or `excluded` when none is expected on it. What a person
/// chose wins over names and addresses, and follows an agent reinstalled
/// under the same name. An agent matched automatically to another server
/// moves here. Global administrators only. Audited as
/// `wazuh.link.update`. Safe to repeat.
#[utoipa::path(put, path = "/api/v1/wazuh/links/{server_id}", tag = "wazuh",
    params(("server_id" = uuid::Uuid, Path, description = "The server")),
    request_body(content = wazuh_servers::LinkRequest, examples(
        ("linked" = (summary = "This agent", value = json!({"state": "linked", "agent_id": "001"}))),
        ("excluded" = (summary = "No agent expected", value = json!({"state": "excluded"}))),
    )),
    responses(
        (status = 200, description = "The server as it stands now", body = wazuh_servers::ServerView, example = json!(coverage())),
        (status = 400, description = "`invalid`: another `state`, a missing `agent_id`, or an agent Wazuh does not have", body = ErrorBody),
        (status = 403, description = "Not a global administrator: `forbidden`; `api_key_scope`", body = ErrorBody),
        (status = 404, description = "`not_found`: no such server, or a device", body = ErrorBody),
        (status = 409, description = "`conflict`: no connection is set up, or the agent was chosen for another server", body = ErrorBody),
    ))]
fn put_wazuh_link() {}

/// Match a server's agent automatically again
///
/// Forgets what a person chose. Global administrators only. Audited as
/// `wazuh.link.delete`.
#[utoipa::path(delete, path = "/api/v1/wazuh/links/{server_id}", tag = "wazuh",
    params(("server_id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 204, description = "Matched by name and address again"),
        (status = 403, description = "Not a global administrator: `forbidden`; `api_key_scope`", body = ErrorBody),
        (status = 404, description = "`not_found`: no such server, or no person had chosen", body = ErrorBody),
        (status = 409, description = "`conflict`: no connection is set up", body = ErrorBody),
    ))]
fn delete_wazuh_link() {}

/// Confirm probable agents
///
/// With several customers, an agent of the same name whose address the
/// server does not report is only probably its own: `to_confirm`, and
/// nothing of it is shown. This confirms the `candidate` of each server.
/// Global administrators only. Audited as `wazuh.link.confirm`.
#[utoipa::path(post, path = "/api/v1/wazuh/links/confirm", tag = "wazuh",
    request_body(content = wazuh_servers::ConfirmRequest, example = json!({
        "server_ids": ["0d3f6a52-8c1b-4e7d-9a20-5b6c7d8e9f01"],
    })),
    responses(
        (status = 200, description = "How many were confirmed", body = wazuh_servers::Confirmed, example = json!({"confirmed": 1})),
        (status = 400, description = "`invalid`: more than 5,000 servers", body = ErrorBody),
        (status = 403, description = "Not a global administrator: `forbidden`; `api_key_scope`", body = ErrorBody),
        (status = 409, description = "`conflict`: no connection is set up", body = ErrorBody),
    ))]
fn confirm_wazuh_links() {}

/// Read a server's Wazuh agent
///
/// The same as in the list of servers, for one. `server` is `null` when
/// Wazuh is not connected, and for a device.
///
/// **Who**: any role on the server's site. **Area**: `servers`.
#[utoipa::path(get, path = "/api/v1/servers/{id}/wazuh", tag = "wazuh",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 200, description = "Its agent and counts", body = wazuh_servers::ServerState, example = json!(reading(json!({
            "server": coverage(),
        })))),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`", body = ErrorBody),
    ))]
fn get_server_wazuh() {}

/// List a server's worst vulnerabilities
///
/// The 50 worst, by severity then CVSS score, read from the Wazuh indexer
/// now; `total` says how many there are. Never stored by MonitorFlow.
///
/// **Who**: any role on the server's site. **Area**: `servers`.
#[utoipa::path(get, path = "/api/v1/servers/{id}/wazuh/vulnerabilities", tag = "wazuh",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 200, description = "Its vulnerabilities", body = wazuh_servers::VulnerabilityList, example = json!({
            "vulnerabilities": [{
                "id": "CVE-2022-1271",
                "severity": "high",
                "score": 8.8,
                "package": "gzip",
                "version": "1.10-4",
                "condition": "Package less than 1.10-4+deb11u1",
                "detected_at": "2026-12-24T05:06:13.548Z",
                "published_at": "2022-08-31T16:15:09Z",
                "reference": "https://cti.wazuh.com/vulnerabilities/cves/CVE-2022-1271",
            }],
            "total": 1,
        })),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`", body = ErrorBody),
        (status = 409, description = "`conflict`: Wazuh or its indexer is not connected, or no agent is known for this server", body = ErrorBody),
        (status = 502, description = "`wazuh_unavailable`: the indexer refused or did not answer", body = ErrorBody),
    ))]
fn list_server_wazuh_vulnerabilities() {}

/// List a server's latest serious alerts
///
/// The latest 50 high and critical alerts of the last 7 days, newest
/// first, read from the Wazuh indexer now, without the original log lines.
/// Alerts of the vulnerability detector are left out: see the
/// vulnerabilities. Never stored by MonitorFlow.
///
/// **Who**: any role on the server's site. **Area**: `servers`.
#[utoipa::path(get, path = "/api/v1/servers/{id}/wazuh/alerts", tag = "wazuh",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 200, description = "Its alerts", body = wazuh_servers::AlertList, example = json!({
            "alerts": [{
                "at": "2026-12-24T08:12:40.101Z",
                "severity": "high",
                "level": 12,
                "title": "Multiple authentication failures followed by a success",
                "rule_id": "40112",
                "techniques": ["T1078", "T1110"],
            }],
            "total": 1,
            "days": 7,
        })),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`", body = ErrorBody),
        (status = 409, description = "`conflict`: Wazuh or its indexer is not connected, or no agent is known for this server", body = ErrorBody),
        (status = 502, description = "`wazuh_unavailable`: the indexer refused or did not answer", body = ErrorBody),
    ))]
fn list_server_wazuh_alerts() {}
