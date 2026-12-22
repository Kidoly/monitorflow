//! `monitorflow-agent remote-change` (ADR-0241): the root side of the
//! Processes and Services tabs' changes on Linux, run by sudo. In order,
//! before anything changes:
//!
//! 1. the host's consent for the command's tool, `change`, read from
//!    `agent.toml`, which only root writes, without the environment;
//! 2. the command on stdin, signed by the central server for this
//!    machine, of that tool's kind, not expired and not run before
//!    (ADR-0108);
//! 3. its payload, then the change.
//!
//! It answers with an encoded `ToolAnswer` on stdout, refusals included.

use std::io::Read;
use std::path::Path;

use monitorflow_common::config::{self, AgentConfig, Env};
use monitorflow_common::proto::v1::{Command, ToolAnswer};
use monitorflow_common::remote_tools::{code, error, Tool};

use super::changes_off;
use crate::helper_trust::{authorize, HelperRequest, Place};

/// Checks the consent in `config_path`, then the signed command read
/// from `input`; returns the tool and the command to apply, or the
/// answer that refuses it.
pub fn authorized(
    config_path: &Path,
    input: &mut impl Read,
    place: impl FnOnce(&AgentConfig) -> Place,
    now_unix_ms: i64,
) -> Result<(Tool, Command), ToolAnswer> {
    let config: AgentConfig = config::load_with_env(config_path, &Env::new())
        .map_err(|e| error(code::FAILED, e.to_string()))?;
    let request = HelperRequest::read(input).map_err(|e| error(code::INVALID, e.to_string()))?;
    // The kind says which consent applies; `authorize` checks it is the
    // signed one.
    let kind = request.command.as_ref().map(|c| c.kind.as_str());
    let tool = kind
        .and_then(Tool::of_change)
        .filter(|tool| tool.on_linux())
        .ok_or_else(|| {
            error(
                code::INVALID,
                "not a change of the Processes or Services tab",
            )
        })?;
    if !tool.access(&config.remote).changes() {
        return Err(error(code::CHANGES_OFF, changes_off(tool)));
    }
    let command = authorize(&place(&config), &request, tool.change_kind(), now_unix_ms)
        .map_err(|e| error(code::INVALID, e.to_string()))?;
    Ok((tool, command))
}
