//! The Processes tab of a server's page (ADR-0241): its processes. See
//! [`super::remote_tools`] for who may.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use monitorflow_common::proto::v1::{tool_answer, tool_call, ListProcesses, ProcessInfo, ToolCall};
use monitorflow_common::remote_tools::Tool;
use serde::Serialize;

use super::auth::CurrentUser;
use super::remote_tools::{checked, coded, open, tools_error};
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

fn process(p: ProcessInfo) -> Process {
    let some = |s: String| (!s.is_empty()).then_some(s);
    Process {
        pid: p.pid,
        parent_pid: p.parent_pid,
        name: p.name,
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
