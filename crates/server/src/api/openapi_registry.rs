//! The Registry tab of a Windows server (ADR-0241) in the OpenAPI
//! document: merged into it by [`super::openapi::build`]; the router in
//! `mod.rs` serves the routes.

#![allow(dead_code)] // The functions exist for their `#[utoipa::path]`.

use utoipa::OpenApi;

use super::openapi::{Common, ErrorBody};
use super::remote_registry;

#[derive(OpenApi)]
#[openapi(
    paths(read),
    components(schemas(ErrorBody)),
    modifiers(&Common),
)]
pub struct Doc;

/// What every route of the Registry tab says about who, how and the
/// session.
macro_rules! registry_doc {
    ($text:expr, $audit:expr) => {
        concat!(
            $text,
            "\n\nWindows servers only. The server must allow the tab itself: \
`command_kinds.remote_registry` is `accepted` where its administrator installed with \
`REMOTE_REGISTRY=read` or `change`, or ran `monitorflow-agent remote-access registry read`; \
`registry_off` otherwise, and on Linux servers, which have no registry. Changing the registry also needs \
`command_kinds.registry_change` `accepted` (`change`): `changes_off` where the server allows reading only. \
Each request uses this person's registry session on the server, opened at the first one through the \
agent's connection and sealed end to end, so relays cannot read it; a first request waits for the agent's \
command queue and answers `agent_busy` after 30 seconds.\n\n\
**Who**: the role `remote_access_settings.min_role` names on the server's site, as for terminals and \
files; never viewers. **Area**: `servers`. ",
            $audit
        )
    };
}

#[utoipa::path(get, path = "/api/v1/servers/{id}/registry", tag = "servers",
    summary = "Read a registry key of a Windows server",
    description = registry_doc!("The subkeys and values of `key`, read as the agent's account in the \
64-bit view of the registry; without `key`, the two roots the tab shows, `HKLM` and `HKU` (the others are \
views of these). `key` takes `HKLM\\SOFTWARE\\Example`, `HKEY_LOCAL_MACHINE\\SOFTWARE\\Example` or what \
the Registry Editor's address bar copies. At most 10,000 subkeys and values together and 6 MiB of names and data \
(`truncated` beyond); each value's data shows from at most 64 KiB (`cut` beyond). `HKLM\\SAM` and \
`HKLM\\SECURITY` are refused with `protected`; a key the agent's account may not read is \
`permission_denied`. `protected` on the key, and on each subkey, says what the tab never changes: \
Defender's, the firewall's and the protected services' keys, a key that holds one of them, and \
first-level keys.", "Not audited: the session's `remote_session.start` is."),
    params(("id" = uuid::Uuid, Path, description = "The server"), remote_registry::KeyParams),
    responses(
        (status = 200, description = "The key", body = remote_registry::Key,
            example = json!({"path": "HKLM\\SOFTWARE\\Example", "parent": "HKLM\\SOFTWARE",
                "subkeys": [{"name": "Settings", "path": "HKLM\\SOFTWARE\\Example\\Settings",
                    "protected": false}],
                "values": [{"name": "", "type": "REG_SZ", "data": "Example", "size": 16, "cut": false},
                    {"name": "InstallDir", "type": "REG_EXPAND_SZ",
                        "data": "%ProgramFiles%\\Example", "size": 46, "cut": false},
                    {"name": "Level", "type": "REG_DWORD", "data": "3", "size": 4, "cut": false}],
                "truncated": false, "account": "NT SERVICE\\MonitorFlowAgent", "can_change": true,
                "protected": false})),
        (status = 400, description = "`key` is not a key of `HKLM` or `HKU`: `invalid`", body = ErrorBody),
        (status = 403, description = "The role may not (`forbidden`), or the agent's account may not \
read the key (`permission_denied`)", body = ErrorBody),
        (status = 404, description = "No such server, outside the key's reach, or no such registry \
key: `not_found`", body = ErrorBody),
        (status = 409, description = "The server does not allow the tab or is not a Windows server \
(`registry_off`), its agent is older than the tab (`unsupported`) or not connected (`agent_offline`), or \
the key is `HKLM\\SAM` or `HKLM\\SECURITY` (`protected`)", body = ErrorBody),
        (status = 502, description = "The session ended, or the agent could not read: \
`tool_session_closed` or `tool_failed`", body = ErrorBody),
        (status = 503, description = "`agent_busy`", body = ErrorBody),
    ))]
fn read() {}
