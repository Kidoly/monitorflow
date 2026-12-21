//! The Registry tab of a Windows server (ADR-0241) in the OpenAPI
//! document: merged into it by [`super::openapi::build`]; the router in
//! `mod.rs` serves the routes.

#![allow(dead_code)] // The functions exist for their `#[utoipa::path]`.

use utoipa::OpenApi;

use super::openapi::{Common, ErrorBody};
use super::remote_registry;

#[derive(OpenApi)]
#[openapi(
    paths(read, set_value, delete_value, create_key, delete_key),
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

/// Who, what is checked, and the audit of every change of the registry.
macro_rules! change_doc {
    ($text:literal, $audit:literal) => {
        registry_doc!(concat!($text, " The change runs in the update service as LocalSystem, from a \
command the central server signs for the server's agent, and the update service checks it again before \
acting. Refused with `protected` under Defender's keys (and their `Policies` counterparts), the \
firewall's, `HKLM\\SAM`, `HKLM\\SECURITY` and the key of the agent, its update service, Defender and \
the firewall, whatever the spelling (`ControlSet001`, `Wow6432Node`, case)."), concat!($audit, " The \
data is cut at 1 KiB and redacted as AI context is; a value whose name says it holds a secret \
(`password`, `secret`, `token`, `credential`, `passphrase`, or `key` as a word) is written \
`[redacted]`. The outcome is `done`, the error's code, or `unknown` when the session ended before an \
answer."))
    };
}

#[utoipa::path(put, path = "/api/v1/servers/{id}/registry/values", tag = "servers",
    summary = "Set a registry value of a Windows server",
    description = change_doc!("Creates or replaces the value `name` (`\"\"` for the default value) of \
`key`, which exists, with `type` one of `REG_SZ`, `REG_EXPAND_SZ`, `REG_MULTI_SZ`, `REG_DWORD`, \
`REG_QWORD` or `REG_BINARY`, and `data` written as the key's list shows it: strings as they are, one \
line per string of a `REG_MULTI_SZ`, numbers in decimal or `0x` hex, bytes as hex pairs. At most 64 KiB \
once stored. The answer says what was there before.", "Audited as `remote_registry.set_value` with the \
key, the value's name, the type and data asked for, and once done what was there before and after."),
    params(("id" = uuid::Uuid, Path, description = "The server")),
    request_body(content = remote_registry::SetValue,
        example = json!({"key": "HKLM\\SOFTWARE\\Example", "name": "Level", "type": "REG_DWORD", "data": "3"})),
    responses(
        (status = 200, description = "Done", body = remote_registry::RegistryChanged,
            example = json!({"message": "Set Level in HKLM\\SOFTWARE\\Example",
                "before": {"type": "REG_DWORD", "data": "2"}, "after": {"type": "REG_DWORD", "data": "3"},
                "deleted": 0})),
        (status = 400, description = "`invalid`: a key outside `HKLM` and `HKU`, a type the tab does \
not write, data that does not fit its type, or a key that holds something deleted without `recursive`",
            body = ErrorBody),
        (status = 403, description = "`forbidden`, or Windows refused (`permission_denied`)", body = ErrorBody),
        (status = 404, description = "No such server, key or value: `not_found`", body = ErrorBody),
        (status = 409, description = "`registry_off`, `changes_off`, `unsupported` (an agent or \
update service older than the tab), `agent_offline` or `protected`",
            body = ErrorBody),
        (status = 502, description = "`tool_session_closed` or `tool_failed`", body = ErrorBody),
        (status = 503, description = "`agent_busy`, or the update service is busy with updates (`busy`)",
            body = ErrorBody),
    ))]
fn set_value() {}

#[utoipa::path(delete, path = "/api/v1/servers/{id}/registry/values", tag = "servers",
    summary = "Delete a registry value of a Windows server",
    description = change_doc!("Deletes the value `name` (`\"\"` or left out for the default value) \
of `key`. The answer says what it was.", "Audited as `remote_registry.delete_value` with the key, the \
value's name and, once done, what it was."),
    params(("id" = uuid::Uuid, Path, description = "The server"), remote_registry::ValueParams),
    responses(
        (status = 200, description = "Done", body = remote_registry::RegistryChanged,
            example = json!({"message": "Deleted the value Level in HKLM\\SOFTWARE\\Example",
                "before": {"type": "REG_DWORD", "data": "3"}, "after": null, "deleted": 0})),
        (status = 400, description = "`invalid`: a key outside `HKLM` and `HKU`, a type the tab does \
not write, data that does not fit its type, or a key that holds something deleted without `recursive`",
            body = ErrorBody),
        (status = 403, description = "`forbidden`, or Windows refused (`permission_denied`)", body = ErrorBody),
        (status = 404, description = "No such server, key or value: `not_found`", body = ErrorBody),
        (status = 409, description = "`registry_off`, `changes_off`, `unsupported` (an agent or \
update service older than the tab), `agent_offline` or `protected`",
            body = ErrorBody),
        (status = 502, description = "`tool_session_closed` or `tool_failed`", body = ErrorBody),
        (status = 503, description = "`agent_busy`, or the update service is busy with updates (`busy`)",
            body = ErrorBody),
    ))]
fn delete_value() {}

#[utoipa::path(post, path = "/api/v1/servers/{id}/registry/keys", tag = "servers",
    summary = "Create a registry key of a Windows server",
    description = change_doc!("Creates `key`, whose parent exists; `invalid` when it exists already.",
        "Audited as `remote_registry.create_key` with the key."),
    params(("id" = uuid::Uuid, Path, description = "The server")),
    request_body(content = remote_registry::CreateKey,
        example = json!({"key": "HKLM\\SOFTWARE\\Example\\Settings"})),
    responses(
        (status = 200, description = "Done", body = remote_registry::RegistryChanged,
            example = json!({"message": "Created HKLM\\SOFTWARE\\Example\\Settings",
                "before": null, "after": null, "deleted": 0})),
        (status = 400, description = "`invalid`: a key outside `HKLM` and `HKU`, a type the tab does \
not write, data that does not fit its type, or a key that holds something deleted without `recursive`",
            body = ErrorBody),
        (status = 403, description = "`forbidden`, or Windows refused (`permission_denied`)", body = ErrorBody),
        (status = 404, description = "No such server, key or value: `not_found`", body = ErrorBody),
        (status = 409, description = "`registry_off`, `changes_off`, `unsupported` (an agent or \
update service older than the tab), `agent_offline` or `protected`",
            body = ErrorBody),
        (status = 502, description = "`tool_session_closed` or `tool_failed`", body = ErrorBody),
        (status = 503, description = "`agent_busy`, or the update service is busy with updates (`busy`)",
            body = ErrorBody),
    ))]
fn create_key() {}

#[utoipa::path(delete, path = "/api/v1/servers/{id}/registry/keys", tag = "servers",
    summary = "Delete a registry key of a Windows server",
    description = change_doc!("Deletes `key`; with `recursive`, also every subkey and value it holds, \
whose number the answer gives, and without, a key that holds anything is refused with `invalid`. A key \
that holds a protected one and a first-level key (`HKLM\\SOFTWARE`) are never deleted.", "Audited as \
`remote_registry.delete_key` with the key, `recursive` and, once done, how many subkeys and values went."),
    params(("id" = uuid::Uuid, Path, description = "The server"), remote_registry::KeyDeleteParams),
    responses(
        (status = 200, description = "Done", body = remote_registry::RegistryChanged,
            example = json!({"message": "Deleted HKLM\\SOFTWARE\\Example and the 1 subkeys and 3 values it held",
                "before": null, "after": null, "deleted": 4})),
        (status = 400, description = "`invalid`: a key outside `HKLM` and `HKU`, a type the tab does \
not write, data that does not fit its type, or a key that holds something deleted without `recursive`",
            body = ErrorBody),
        (status = 403, description = "`forbidden`, or Windows refused (`permission_denied`)", body = ErrorBody),
        (status = 404, description = "No such server, key or value: `not_found`", body = ErrorBody),
        (status = 409, description = "`registry_off`, `changes_off`, `unsupported` (an agent or \
update service older than the tab), `agent_offline` or `protected`",
            body = ErrorBody),
        (status = 502, description = "`tool_session_closed` or `tool_failed`", body = ErrorBody),
        (status = 503, description = "`agent_busy`, or the update service is busy with updates (`busy`)",
            body = ErrorBody),
    ))]
fn delete_key() {}
