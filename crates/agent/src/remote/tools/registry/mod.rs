//! The Registry tab's keys (ADR-0241), read as the agent's account with
//! Windows' registry functions ([`windows`]), and changed as LocalSystem
//! by the update service ([`change_windows`]). Other systems have no
//! registry and answer `unsupported`.

#[cfg(windows)]
pub mod change_windows;
#[cfg(test)]
mod tests;
#[cfg(windows)]
pub mod windows;

use monitorflow_common::proto::v1::{tool_answer, ListKey, RegistryKey, RegistryValue, ToolAnswer};
use monitorflow_common::remote_tools::registry::{unreadable, KeyPath, MAX_ENTRIES};
use monitorflow_common::remote_tools::{code, error};

/// What a request names: `None` for the roots, or a key the tab may
/// read. A malformed path is `invalid`; `HKLM\SAM` and `HKLM\SECURITY`
/// are `protected`, whatever the agent's account could read.
pub fn requested(key: &str) -> Result<Option<KeyPath>, ToolAnswer> {
    if key.trim().is_empty() {
        return Ok(None);
    }
    let path = KeyPath::parse(key).map_err(|e| error(code::INVALID, e.to_string()))?;
    if unreadable(&path) {
        return Err(error(
            code::PROTECTED,
            format!("{path} holds the machine's password hashes and secrets: the Registry tab never reads it"),
        ));
    }
    Ok(Some(path))
}

/// Bytes of names and data in one answer, well under
/// [`monitorflow_common::remote_tools::MAX_MESSAGE`]: ten thousand long
/// values would not fit.
pub const MAX_ANSWER_BYTES: usize = 6 * 1024 * 1024;

/// The key as the tab shows it: subkeys then values, each by name without
/// case, at most [`MAX_ENTRIES`] together and [`MAX_ANSWER_BYTES`] of
/// names and data; the rest is left out, values first.
pub fn finish(
    path: &KeyPath,
    mut subkeys: Vec<String>,
    mut values: Vec<RegistryValue>,
    account: String,
) -> RegistryKey {
    subkeys.sort_by_cached_key(|s| s.to_lowercase());
    values.sort_by_cached_key(|v| v.name.to_lowercase());
    let total = subkeys.len() + values.len();
    let mut budget = MAX_ANSWER_BYTES;
    let mut fits = |cost: usize| {
        let fits = cost <= budget;
        budget = budget.saturating_sub(cost);
        fits
    };
    let subkeys: Vec<String> = subkeys
        .into_iter()
        .take(MAX_ENTRIES)
        .take_while(|s| fits(s.len()))
        .collect();
    let values: Vec<RegistryValue> = values
        .into_iter()
        .take(MAX_ENTRIES - subkeys.len())
        .take_while(|v| fits(v.name.len() + v.kind.len() + v.data.len()))
        .collect();
    RegistryKey {
        path: path.to_string(),
        truncated: subkeys.len() + values.len() < total,
        subkeys,
        values,
        account,
    }
}

/// Why a key was not read.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error("the key {0} does not exist")]
    NotFound(String),
    #[error("the agent's account may not read {0}")]
    Denied(String),
    #[error("cannot read {0}: {1}")]
    Io(String, std::io::Error),
}

/// The answer to the tab's request for a key.
pub fn list(request: &ListKey) -> ToolAnswer {
    let path = match requested(&request.key) {
        Ok(path) => path,
        Err(refused) => return refused,
    };
    #[cfg(windows)]
    return answer(match &path {
        None => Ok(windows::roots()),
        Some(path) => windows::read(path),
    });
    #[cfg(not(windows))]
    {
        let _ = path;
        error(
            code::UNSUPPORTED,
            "the Registry tab is for Windows servers: this one has no registry",
        )
    }
}

/// A key read, or why not, as the session answers it.
pub fn answer(read: Result<RegistryKey, ReadError>) -> ToolAnswer {
    match read {
        Ok(key) => ToolAnswer {
            body: Some(tool_answer::Body::Key(key)),
        },
        Err(e @ ReadError::NotFound(_)) => error(code::NOT_FOUND, e.to_string()),
        Err(e @ ReadError::Denied(_)) => error(code::PERMISSION_DENIED, e.to_string()),
        Err(e) => error(code::FAILED, e.to_string()),
    }
}
