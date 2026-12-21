//! The Processes tab of a server (ADR-0241) in the OpenAPI document:
//! merged into it by [`super::openapi::build`]; the router in `mod.rs`
//! serves the routes.

#![allow(dead_code)] // The functions exist for their `#[utoipa::path]`.

use utoipa::OpenApi;

use super::openapi::{Common, ErrorBody};
use super::remote_processes;

#[derive(OpenApi)]
#[openapi(
    paths(list),
    components(schemas(ErrorBody)),
    modifiers(&Common),
)]
pub struct Doc;

/// What every route of the Processes tab says about who, how and the
/// session.
macro_rules! processes_doc {
    ($text:literal, $audit:literal) => {
        concat!(
            $text,
            "\n\nThe server must allow the tab itself: `command_kinds.remote_processes` is `accepted` \
where its administrator ran the installer with `MF_REMOTE_PROCESSES=read` or `change`, or \
`monitorflow-agent remote-access processes read`; `processes_off` otherwise. Ending a process also needs \
`command_kinds.process_change` `accepted` (`change`): `changes_off` where the server allows reading only. \
Each request uses this person's processes session on the server, opened at the first one through the \
agent's connection and sealed end to end, so relays cannot read it; a first request waits for the agent's \
command queue and answers `agent_busy` after 30 seconds.\n\n\
**Who**: the role `remote_access_settings.min_role` names on the server's site, as for terminals and \
files; never viewers. **Area**: `servers`. ",
            $audit
        )
    };
}

#[utoipa::path(get, path = "/api/v1/servers/{id}/processes", tag = "servers",
    summary = "List a server's processes",
    description = processes_doc!("Every process the agent's account sees, the busiest first, at most \
5,000 (`truncated` beyond): name, ID, parent, user, processor, memory, command line (cut at 4 KiB) and \
start. On Linux the agent reads `/proc` and sees every process and its command line, unless `/proc` is \
mounted with `hidepid` (`hidden`); on Windows the user and the command line of other accounts' processes \
are `null`. `cpu_percent` is the share of all the machine's processors used since this person's previous \
list of the server; the first list measures over one second. `can_end` says whether processes can be \
ended there.", "Not audited: the session's `remote_session.start` is."),
    params(("id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 200, description = "The processes", body = remote_processes::Processes,
            example = json!({"processes": [{"pid": 812, "parent_pid": 1, "name": "nginx", "user": "root",
                "cpu_percent": 12.5, "memory_bytes": 18_874_368,
                "command_line": "nginx: master process /usr/sbin/nginx -g daemon on;",
                "started_at_ms": 1_766_300_000_000_i64}],
                "truncated": false, "processors": 4, "memory_total_bytes": 8_589_934_592_i64,
                "hidden": false, "account": "monitorflow", "can_end": true})),
        (status = 403, description = "The role may not: `forbidden`", body = ErrorBody),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`", body = ErrorBody),
        (status = 409, description = "The server does not allow the tab (`processes_off`), or its agent is \
not connected (`agent_offline`)", body = ErrorBody),
        (status = 502, description = "The session ended, or the agent could not list: \
`tool_session_closed` or `tool_failed`", body = ErrorBody),
        (status = 503, description = "`agent_busy`", body = ErrorBody),
    ))]
fn list() {}
