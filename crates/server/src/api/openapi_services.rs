//! The Services tab of a server (ADR-0241) in the OpenAPI document:
//! merged into it by [`super::openapi::build`]; the router in `mod.rs`
//! serves the routes.

#![allow(dead_code)] // The functions exist for their `#[utoipa::path]`.

use utoipa::OpenApi;

use super::openapi::{Common, ErrorBody};
use super::remote_services;

#[derive(OpenApi)]
#[openapi(
    paths(list, act),
    components(schemas(ErrorBody)),
    modifiers(&Common),
)]
pub struct Doc;

/// What every route of the Services tab says about who, how and the
/// session.
macro_rules! services_doc {
    ($text:literal, $audit:literal) => {
        concat!(
            $text,
            "\n\nThe server must allow the tab itself: `command_kinds.remote_services` is `accepted` \
where its administrator ran the installer with `MF_REMOTE_SERVICES=read` or `change`, or \
`monitorflow-agent remote-access services read`; `services_off` otherwise. Changing a service also needs \
`command_kinds.service_change` `accepted` (`change`): `changes_off` where the server allows reading only. \
Each request uses this person's services session on the server, opened at the first one through the \
agent's connection and sealed end to end, so relays cannot read it; a first request waits for the agent's \
command queue and answers `agent_busy` after 30 seconds.\n\n\
**Who**: the role `remote_access_settings.min_role` names on the server's site, as for terminals and \
files; never viewers. **Area**: `servers`. ",
            $audit
        )
    };
}

#[utoipa::path(get, path = "/api/v1/servers/{id}/services", tag = "servers",
    summary = "List a server's services",
    description = services_doc!("Every service of the server, by name, at most 5,000 (`truncated` \
beyond): systemd's services on Linux, units that exist but never loaded included, templates left out; \
the Win32 services of the Service Control Manager on Windows, not drivers. `state` and `start` use the \
same words on both systems; `detail` and `start_detail` give systemd's own. `protected` marks the agent, \
its update service, Defender and the firewall, which can be started but not stopped, restarted or \
disabled. `can_change` says whether services can be changed there.", "Not audited: the session's \
`remote_session.start` is."),
    params(("id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 200, description = "The services", body = remote_services::Services,
            example = json!({"services": [{"name": "nginx.service",
                "description": "A high performance web server and a reverse proxy server",
                "state": "running", "detail": "active (running)", "start": "automatic",
                "start_detail": "enabled", "account": null, "pid": null, "protected": false}],
                "truncated": false, "account": "monitorflow", "can_change": true})),
        (status = 403, description = "The role may not: `forbidden`", body = ErrorBody),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`", body = ErrorBody),
        (status = 409, description = "The server does not allow the tab (`services_off`), it does not \
run systemd (`unsupported`), or its agent is not connected (`agent_offline`)", body = ErrorBody),
        (status = 502, description = "The session ended, or the agent could not list: \
`tool_session_closed` or `tool_failed`", body = ErrorBody),
        (status = 503, description = "`agent_busy`", body = ErrorBody),
    ))]
fn list() {}

#[utoipa::path(post, path = "/api/v1/servers/{id}/services/actions", tag = "servers",
    summary = "Start, stop, restart a service or change whether it starts at boot",
    description = services_doc!("`start`, `stop` or `restart` the service `name`, or `enable` (start \
at boot) or `disable` (not at boot) it. Linux: `systemctl <action> -- <unit>` as root, for a unit of \
systemd's grammar ending in `.service`, never a template. Windows: the Service Control Manager as \
LocalSystem; `restart` stops then starts, `enable` sets the start type to automatic and `disable` to \
manual. Each waits for the service at most 90 seconds. The central server signs the change for the \
server's agent, and the root helper (Linux) or the update service (Windows) checks it again before acting. \
Refused with `protected` for `stop`, `restart` and `disable` of the agent, its update service, Defender \
and the firewall.", "Audited as `remote_services.start`, `.stop`, `.restart`, `.enable` or `.disable` \
once the agent answers, with the service's name, what it was before and is after, and the outcome \
(`done`, the error's code, or `unknown` when the session ended before an answer)."),
    params(("id" = uuid::Uuid, Path, description = "The server")),
    request_body(content = remote_services::ActionRequest,
        example = json!({"name": "nginx.service", "action": "restart"})),
    responses(
        (status = 200, description = "Done", body = remote_services::ServiceChanged,
            example = json!({"message": "nginx.service restarted",
                "before": "active (running), enabled", "after": "active (running), enabled"})),
        (status = 400, description = "`invalid`", body = ErrorBody),
        (status = 403, description = "`forbidden` or `permission_denied`", body = ErrorBody),
        (status = 404, description = "No such server, or no such service: `not_found`", body = ErrorBody),
        (status = 409, description = "`services_off`, `changes_off`, `unsupported` (an agent, an update \
service or sudo rules older than the tab), `agent_offline` or `protected`", body = ErrorBody),
        (status = 502, description = "`tool_session_closed` or `tool_failed` (the service did not start \
or stop, with systemd's or Windows' reason)", body = ErrorBody),
        (status = 503, description = "`agent_busy`, or the update service is busy with updates (`busy`)",
            body = ErrorBody),
    ))]
fn act() {}
