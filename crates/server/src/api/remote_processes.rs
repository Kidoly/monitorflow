//! The Processes tab of a server's page (ADR-0241): its processes, and
//! ending one with what it started. See [`super::remote_tools`] for who
//! may.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use monitorflow_common::proto::v1::{
    tool_answer, tool_call, ListProcesses, ProcessEnd, ProcessInfo, ToolCall,
};
use monitorflow_common::remote_tools::{full_name, protected, Tool};
use prost::Message;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::auth::CurrentUser;
use super::remote_tools::{checked, coded, open, tools_error};
use super::sensors::body;
use super::{ApiError, ApiState};

/// A server's processes, the busiest first.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Processes {
    pub processes: Vec<Process>,
    /// More than 5,000 processes: the least busy are left out.
    pub truncated: bool,
    /// The machine's processors and memory, in bytes.
    pub processors: u32,
    pub memory_total_bytes: u64,
    /// Linux: `/proc` is mounted with `hidepid`, so only the agent's own
    /// processes are listed.
    pub hidden: bool,
    /// The account the list is read as: `monitorflow`, or
    /// `NT SERVICE\MonitorFlowAgent`.
    pub account: String,
    /// Whether processes can be ended there: the server allows the tab to
    /// change, and its agent can.
    pub can_end: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Process {
    pub pid: u32,
    pub parent_pid: u32,
    /// In full: where Linux cut it at 15 bytes, its program completes it.
    pub name: String,
    /// `null` where the agent's account may not see it.
    pub user: Option<String>,
    /// The share of all the machine's processors it used since this
    /// person's previous list of the server, 0 to 100.
    pub cpu_percent: f32,
    /// Resident memory on Linux, the working set on Windows, in bytes.
    pub memory_bytes: u64,
    /// Cut at 4 KiB; `null` where the agent's account may not read it.
    pub command_line: Option<String>,
    /// When it started, Unix milliseconds. With `pid`, names the process:
    /// an ID is used again once its process ends.
    pub started_at_ms: i64,
}

/// Body of `POST /api/servers/{id}/processes/end`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EndRequest {
    pub pid: u32,
    /// As the list gave it: refused with `changed` when the ID now names a
    /// process started at another time.
    pub started_at_ms: i64,
}

/// What ending a process did.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Ended {
    /// In a sentence: "Ended nginx (812) and 4 processes it started".
    pub message: String,
    /// Processes ended: the one asked for and what it started.
    pub count: u32,
}

fn process(p: ProcessInfo) -> Process {
    let some = |s: String| (!s.is_empty()).then_some(s);
    Process {
        pid: p.pid,
        parent_pid: p.parent_pid,
        // Older agents send Linux names cut at 15 bytes.
        name: full_name(&p.name, &p.command_line),
        user: some(p.user),
        cpu_percent: p.cpu_percent,
        memory_bytes: p.memory_bytes,
        command_line: some(p.command_line),
        started_at_ms: p.started_at_ms,
    }
}

/// `GET /api/servers/{id}/processes`.
pub async fn list(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<Processes>, ApiError> {
    let (host, opener) = checked(&state, &user, &id, Tool::Processes, false).await?;
    let session = open(&state, opener).await?;
    let call = ToolCall {
        op: Some(tool_call::Op::ListProcesses(ListProcesses {})),
    };
    let answer = session.call(&call).await.map_err(tools_error)?;
    let Some(tool_answer::Body::Processes(list)) = answer.body else {
        return Err(coded(
            StatusCode::BAD_GATEWAY,
            "tool_failed",
            "the agent answered something else than processes",
        ));
    };
    Ok(Json(Processes {
        processes: list.processes.into_iter().map(process).collect(),
        truncated: list.truncated,
        processors: list.processors,
        memory_total_bytes: list.memory_total_bytes,
        hidden: list.hidden,
        account: list.account,
        can_end: host.changes(),
    }))
}

/// `POST /api/servers/{id}/processes/end`.
pub async fn end(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<EndRequest>, JsonRejection>,
) -> Result<Json<Ended>, ApiError> {
    let request = body(request)?;
    let (host, opener) = checked(&state, &user, &id, Tool::Processes, true).await?;
    if protected::process_id(request.pid, host.windows()) {
        return Err(coded(
            StatusCode::CONFLICT,
            "protected",
            format!(
                "process {} cannot be ended: the system needs it",
                request.pid
            ),
        ));
    }
    let session = open(&state, opener).await?;
    let payload = ProcessEnd {
        pid: request.pid,
        started_at_ms: request.started_at_ms,
    };
    let result = session.change(payload.encode_to_vec()).await;
    let mut details = json!({ "pid": request.pid, "started_at_ms": request.started_at_ms });
    if let Ok(changed) = &result {
        details["name"] = json!(changed.name);
        details["user"] = json!((!changed.user.is_empty()).then_some(&changed.user));
        details["count"] = json!(changed.count);
    }
    session
        .record("remote_processes.end", details, &result)
        .await
        .map_err(tools_error)?;
    let changed = result.map_err(tools_error)?;
    Ok(Json(Ended {
        message: changed.message,
        count: changed.count,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_agents_cut_name_is_completed() {
        let shown = process(ProcessInfo {
            pid: 702,
            name: "monitorflow-age".into(),
            command_line: "/usr/bin/monitorflow-agent run".into(),
            ..ProcessInfo::default()
        });
        assert_eq!(shown.name, "monitorflow-agent");
    }
}
