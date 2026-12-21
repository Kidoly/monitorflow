//! The Services tab of a server's page (ADR-0241): its services, and
//! starting, stopping, restarting one or changing whether it starts at
//! boot. See [`super::remote_tools`] for who may.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use monitorflow_common::proto::v1::{
    tool_answer, tool_call, ListServices, ServiceChange, ServiceInfo, ToolCall,
};
use monitorflow_common::remote_tools::service::action;
use monitorflow_common::remote_tools::{protected, Tool};
use prost::Message;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::auth::CurrentUser;
use super::remote_tools::{checked, coded, open, tools_error};
use super::sensors::body;
use super::{ApiError, ApiState};

/// A server's services, by name.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Services {
    pub services: Vec<Service>,
    /// More than 5,000 services: the last by name are left out.
    pub truncated: bool,
    /// The account the list is read as: `monitorflow`, or
    /// `NT SERVICE\MonitorFlowAgent`.
    pub account: String,
    /// Whether services can be changed there: the server allows the tab
    /// to change, and its agent can.
    pub can_change: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Service {
    /// The systemd unit (`nginx.service`) or the Windows service's name
    /// (`Spooler`): what an action names.
    pub name: String,
    /// The unit's description, the Windows service's display name.
    pub description: String,
    /// `running`, `stopped`, `failed`, `starting`, `stopping`, `paused`
    /// or `other`.
    pub state: String,
    /// systemd's own words, `active (exited)`; `null` on Windows.
    pub detail: Option<String>,
    /// Whether it starts at boot: `automatic`, `delayed` (Windows),
    /// `manual`, `disabled`, or `static` (systemd units that another unit
    /// starts, which `enable` and `disable` do not change); `null` where
    /// the agent's account may not read it.
    pub start: Option<String>,
    /// The unit file's state, `enabled`, `indirect`; `null` on Windows.
    pub start_detail: Option<String>,
    /// Windows: the account it runs as, and its process ID while it runs.
    pub account: Option<String>,
    pub pid: Option<u32>,
    /// The agent, its update service, Defender or the firewall: `stop`,
    /// `restart` and `disable` are refused with `protected`.
    pub protected: bool,
}

/// Body of `POST /api/servers/{id}/services/actions`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ActionRequest {
    /// The service's `name`, as the list gave it.
    pub name: String,
    /// `start`, `stop`, `restart`, `enable` (start at boot) or `disable`
    /// (not at boot).
    pub action: String,
}

/// What a change of a service did.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ServiceChanged {
    /// In a sentence: "nginx.service restarted".
    pub message: String,
    /// What it was before and is after: `active (running), enabled`, or
    /// `running, automatic`.
    pub before: String,
    pub after: String,
}

fn service(s: ServiceInfo, windows: bool) -> Service {
    let some = |s: String| (!s.is_empty()).then_some(s);
    // Protected when every action that stops it is refused there.
    let protected = protected::service_action(&s.name, action::STOP, windows);
    Service {
        protected,
        name: s.name,
        description: s.description,
        state: s.state,
        detail: some(s.detail),
        start: some(s.start),
        start_detail: some(s.start_detail),
        account: some(s.account),
        pid: (s.pid != 0).then_some(s.pid),
    }
}

/// `GET /api/servers/{id}/services`.
pub async fn list(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<Services>, ApiError> {
    let (host, opener) = checked(&state, &user, &id, Tool::Services, false).await?;
    let session = open(&state, opener).await?;
    let call = ToolCall {
        op: Some(tool_call::Op::ListServices(ListServices {})),
    };
    let answer = session.call(&call).await.map_err(tools_error)?;
    let Some(tool_answer::Body::Services(list)) = answer.body else {
        return Err(coded(
            StatusCode::BAD_GATEWAY,
            "tool_failed",
            "the agent answered something else than services",
        ));
    };
    let windows = host.windows();
    Ok(Json(Services {
        services: list
            .services
            .into_iter()
            .map(|s| service(s, windows))
            .collect(),
        truncated: list.truncated,
        account: list.account,
        can_change: host.changes(),
    }))
}

/// `POST /api/servers/{id}/services/actions`.
pub async fn act(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<ActionRequest>, JsonRejection>,
) -> Result<Json<ServiceChanged>, ApiError> {
    let request = body(request)?;
    if !action::ALL.contains(&request.action.as_str()) {
        return Err(ApiError::Invalid(format!(
            "action must be one of {}",
            action::ALL.join(", ")
        )));
    }
    if request.name.is_empty() || request.name.len() > 256 {
        return Err(ApiError::Invalid("name must be a service's name".into()));
    }
    let (host, opener) = checked(&state, &user, &id, Tool::Services, true).await?;
    if protected::service_action(&request.name, &request.action, host.windows()) {
        return Err(coded(
            StatusCode::CONFLICT,
            "protected",
            format!(
                "{} cannot be {} from the Services tab",
                request.name,
                action::done(&request.action)
            ),
        ));
    }
    let session = open(&state, opener).await?;
    let payload = ServiceChange {
        name: request.name.clone(),
        action: request.action.clone(),
    };
    let result = session.change(payload.encode_to_vec()).await;
    let mut details = json!({ "name": request.name });
    if let Ok(changed) = &result {
        details["before"] = json!(changed.before);
        details["after"] = json!(changed.after);
    }
    session
        .record(
            &format!("remote_services.{}", request.action),
            details,
            &result,
        )
        .await
        .map_err(tools_error)?;
    let changed = result.map_err(tools_error)?;
    Ok(Json(ServiceChanged {
        message: changed.message,
        before: changed.before,
        after: changed.after,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_fields_become_null_and_protected_follows_the_system() {
        let nginx = ServiceInfo {
            name: "nginx.service".into(),
            state: "running".into(),
            detail: "active (running)".into(),
            start: "automatic".into(),
            start_detail: "enabled".into(),
            ..ServiceInfo::default()
        };
        let shown = service(nginx, false);
        assert_eq!(shown.detail.as_deref(), Some("active (running)"));
        assert_eq!((shown.account, shown.pid), (None, None));
        assert!(!shown.protected);

        let firewall = |windows| {
            service(
                ServiceInfo {
                    name: "MpsSvc".into(),
                    pid: 1204,
                    account: r"NT Authority\LocalService".into(),
                    ..ServiceInfo::default()
                },
                windows,
            )
        };
        let shown = firewall(true);
        assert!(shown.protected);
        assert_eq!(shown.pid, Some(1204));
        assert_eq!(shown.start, None);
        assert!(!firewall(false).protected);
        assert!(
            service(
                ServiceInfo {
                    name: "ufw.service".into(),
                    ..ServiceInfo::default()
                },
                false
            )
            .protected
        );
    }
}
