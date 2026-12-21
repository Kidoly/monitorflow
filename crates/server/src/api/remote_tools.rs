//! The Processes, Services and Registry tabs of a server's page
//! (ADR-0241): who may use them, and the session they go through.
//!
//! Plain HTTP, the same for the page and API clients: each request opens
//! or reuses this instance's session of the person on the server for the
//! tool ([`crate::remote::tools`]), which signs changes and writes their
//! audit entries. These handlers decide who may: the role
//! `remote_access_settings.min_role` names on the server's site, as for
//! terminals and files, never viewers, on servers whose agent reports the
//! tool's session kind accepted, and its change kind too for a change.

use std::sync::Arc;

use axum::http::StatusCode;
use monitorflow_common::remote_tools::{code, Tool};
use monitorflow_common::tls::PeerRole;

use super::access::authorize;
use super::auth::CurrentUser;
use super::remote_sessions::{may_open, settings};
use super::sensors::parse_id;
use super::{ApiError, ApiState};
use crate::remote::tools::{error_code, Opener, ToolSession, ToolsError};

/// A tab's error, with its status and stable code.
pub fn coded(status: StatusCode, code: &'static str, message: impl Into<String>) -> ApiError {
    ApiError::Files {
        status,
        code,
        message: message.into(),
    }
}

/// The error of a failed call, with its stable code.
pub fn tools_error(error: ToolsError) -> ApiError {
    match error {
        ToolsError::Invalid(message) => ApiError::Invalid(message),
        ToolsError::AgentBusy => coded(
            StatusCode::SERVICE_UNAVAILABLE,
            "agent_busy",
            ToolsError::AgentBusy.to_string(),
        ),
        ToolsError::Closed(reason) | ToolsError::NoAnswer(reason) => {
            coded(StatusCode::BAD_GATEWAY, "tool_session_closed", reason)
        }
        ToolsError::Agent(error) => {
            let (status, code) = agent_code(error_code(&error));
            coded(status, code, error.message)
        }
        ToolsError::Sign => ApiError::Internal("tool session: cannot sign".into()),
        ToolsError::Database => ApiError::Internal("tool session: database".into()),
    }
}

/// The status and API code of an agent's `ToolError` code.
pub fn agent_code(agent: &str) -> (StatusCode, &'static str) {
    match agent {
        code::INVALID => (StatusCode::BAD_REQUEST, "invalid"),
        code::NOT_FOUND => (StatusCode::NOT_FOUND, "not_found"),
        code::PROTECTED => (StatusCode::CONFLICT, "protected"),
        code::CHANGED => (StatusCode::CONFLICT, "changed"),
        code::PERMISSION_DENIED => (StatusCode::FORBIDDEN, "permission_denied"),
        code::CHANGES_OFF => (StatusCode::CONFLICT, "changes_off"),
        code::BUSY => (StatusCode::SERVICE_UNAVAILABLE, "busy"),
        code::UNSUPPORTED => (StatusCode::CONFLICT, "unsupported"),
        _ => (StatusCode::BAD_GATEWAY, "tool_failed"),
    }
}

/// The code of a tab the host did not allow.
pub fn off_code(tool: Tool) -> &'static str {
    match tool {
        Tool::Processes => "processes_off",
        Tool::Services => "services_off",
        Tool::Registry => "registry_off",
    }
}

/// The tab's name on screen.
fn tab(tool: Tool) -> &'static str {
    match tool {
        Tool::Processes => "Processes",
        Tool::Services => "Services",
        Tool::Registry => "Registry",
    }
}

#[derive(Debug, sqlx::FromRow)]
pub struct Host {
    pub site_id: uuid::Uuid,
    pub peer_id: String,
    pub hostname: String,
    pub os_family: String,
    pub revoked: bool,
    /// What the agent reports for the tool's session kind and its change
    /// kind (ADR-0076).
    pub reading: Option<String>,
    pub changing: Option<String>,
}

impl Host {
    pub fn windows(&self) -> bool {
        self.os_family == "windows"
    }

    /// Whether the agent takes the tool's changes.
    pub fn changes(&self) -> bool {
        self.changing.as_deref() == Some("accepted")
    }
}

/// Why the agent would refuse the tool, or its changes when `change`.
pub fn refusal(host: &Host, tool: Tool, change: bool) -> Option<ApiError> {
    if host.revoked {
        return Some(ApiError::Conflict("the server is removed".into()));
    }
    if tool == Tool::Registry && !host.windows() {
        return Some(coded(
            StatusCode::CONFLICT,
            off_code(tool),
            "the Registry tab is for Windows servers only",
        ));
    }
    let off = |message: String| coded(StatusCode::CONFLICT, off_code(tool), message);
    match host.reading.as_deref() {
        Some("accepted") => {}
        None => {
            return Some(off(format!(
                "this server's agent has no {} tab yet; it updates by itself",
                tab(tool)
            )))
        }
        Some(_) => return Some(off(not_allowed(tool, host.windows()))),
    }
    if !change {
        return None;
    }
    match host.changing.as_deref() {
        Some("accepted") => None,
        Some("off") => Some(coded(
            StatusCode::CONFLICT,
            "changes_off",
            changes_not_allowed(tool, host.windows()),
        )),
        _ if host.windows() => Some(coded(
            StatusCode::CONFLICT,
            "unsupported",
            "this server's agent cannot change this yet; it updates by itself",
        )),
        _ => Some(coded(
            StatusCode::CONFLICT,
            "unsupported",
            "this server's sudo rules predate this tab; run the agent's install command there \
             again as root",
        )),
    }
}

/// Why a tab is refused where the host did not allow it, with the line
/// that allows it there.
pub fn not_allowed(tool: Tool, windows: bool) -> String {
    let (tab, name) = (tab(tool), tool.name());
    if windows {
        format!(
            "this server does not allow the {tab} tab; to allow it, run `monitorflow-agent.exe \
             remote-access {name} read` there as an administrator (or `change` to allow changes \
             too), then restart the MonitorFlowAgent service"
        )
    } else {
        format!(
            "this server does not allow the {tab} tab; to allow it, run the installer there with \
             MF_REMOTE_{upper}=read (or `change` to allow changes too)",
            upper = name.to_uppercase()
        )
    }
}

/// Why a tab's changes are refused where the host allows it to read.
pub fn changes_not_allowed(tool: Tool, windows: bool) -> String {
    let (tab, name) = (tab(tool), tool.name());
    if windows {
        format!(
            "this server allows the {tab} tab to read, not to change; to allow changes, run \
             `monitorflow-agent.exe remote-access {name} change` there as an administrator, then \
             restart the MonitorFlowAgent service"
        )
    } else {
        format!(
            "this server allows the {tab} tab to read, not to change; to allow changes, run the \
             installer there with MF_REMOTE_{upper}=change",
            upper = name.to_uppercase()
        )
    }
}

/// Server `id` once this person may use its `tool` tab (and change with
/// it when `change`): the host, and how to open the session.
pub async fn checked(
    state: &ApiState,
    user: &CurrentUser,
    id: &str,
    tool: Tool,
    change: bool,
) -> Result<(Host, Opener), ApiError> {
    let id = parse_id(id)?;
    let host: Option<Host> = sqlx::query_as(
        "SELECT site_id, peer_id, hostname, os_family, revoked_at IS NOT NULL AS revoked,
                command_kinds->>$2 AS reading, command_kinds->>$3 AS changing
         FROM servers WHERE id = $1 AND kind = 'agent'",
    )
    .bind(id)
    .bind(tool.session_kind())
    .bind(tool.change_kind())
    .fetch_optional(&state.pool)
    .await?;
    let site = authorize(user, host.as_ref().map(|h| h.site_id), false)?;
    let host = host.ok_or(ApiError::NotFound)?;
    let settings = settings(&state.pool).await?;
    if !may_open(user, site, &settings) {
        return Err(ApiError::Forbidden);
    }
    if let Some(refusal) = refusal(&host, tool, change) {
        return Err(refusal);
    }
    let opener = Opener {
        server_id: id,
        peer_id: host.peer_id.clone(),
        hostname: host.hostname.clone(),
        user_id: user.id,
        username: user.username.clone(),
        idle_timeout_seconds: settings.idle_timeout_minutes * 60,
        tool,
    };
    Ok((host, opener))
}

/// The session `opener` names: this person's on the server for the tool,
/// opened if there is none on this instance.
pub async fn open(state: &ApiState, opener: Opener) -> Result<Arc<ToolSession>, ApiError> {
    let hub = state.remote.as_ref().ok_or_else(|| {
        ApiError::Conflict("this central server does not run remote sessions".into())
    })?;
    if state
        .registry
        .live(PeerRole::Agent, &opener.peer_id)
        .is_none()
    {
        return Err(coded(
            StatusCode::CONFLICT,
            "agent_offline",
            "the server's agent is not connected now; try again once it is",
        ));
    }
    hub.tool(opener).await.map_err(tools_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(os: &str, reading: Option<&str>, changing: Option<&str>) -> Host {
        Host {
            site_id: uuid::Uuid::nil(),
            peer_id: "web".into(),
            hostname: "web".into(),
            os_family: os.into(),
            revoked: false,
            reading: reading.map(Into::into),
            changing: changing.map(Into::into),
        }
    }

    fn code_of(refusal: Option<ApiError>) -> Option<&'static str> {
        refusal.map(|e| e.code())
    }

    #[test]
    fn each_tab_needs_its_consent_and_changes_need_theirs() {
        let p = Tool::Processes;
        let reading = host("debian", Some("accepted"), Some("off"));
        assert_eq!(code_of(refusal(&reading, p, false)), None);
        assert_eq!(code_of(refusal(&reading, p, true)), Some("changes_off"));
        let off = refusal(&host("debian", Some("off"), None), p, false).unwrap();
        assert_eq!(off.code(), "processes_off");
        assert!(
            off.to_string().contains("MF_REMOTE_PROCESSES=read"),
            "{off}"
        );
        let windows = refusal(&host("windows", Some("off"), None), Tool::Services, false);
        let windows = windows.unwrap();
        assert_eq!(windows.code(), "services_off");
        assert!(
            windows.to_string().contains("remote-access services read"),
            "{windows}"
        );
        // An agent too old for the tab, or a Linux helper too old to change.
        let old = refusal(&host("debian", None, None), p, false).unwrap();
        assert!(old.to_string().contains("updates by itself"), "{old}");
        let sudo = refusal(
            &host("debian", Some("accepted"), Some("unsupported")),
            p,
            true,
        );
        assert!(sudo.unwrap().to_string().contains("sudo rules"));
        let all = host("debian", Some("accepted"), Some("accepted"));
        assert_eq!(code_of(refusal(&all, p, true)), None);
        assert!(all.changes());
        // The registry is Windows' only, whatever is reported.
        let registry = refusal(
            &host("debian", Some("accepted"), None),
            Tool::Registry,
            false,
        );
        assert_eq!(code_of(registry), Some("registry_off"));
    }

    #[test]
    fn agent_codes_become_api_codes() {
        assert_eq!(agent_code(code::CHANGED), (StatusCode::CONFLICT, "changed"));
        assert_eq!(agent_code(code::BUSY).1, "busy");
        assert_eq!(agent_code("anything else").1, "tool_failed");
        let closed = tools_error(ToolsError::NoAnswer("gone".into()));
        assert_eq!(
            (closed.status(), closed.code()),
            (StatusCode::BAD_GATEWAY, "tool_session_closed")
        );
    }
}
