//! The Registry tab of a Windows server's page (ADR-0241): browsing its
//! keys and values. See [`super::remote_tools`] for who may.

use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use monitorflow_common::proto::v1::{tool_answer, tool_call, ListKey, RegistryValue, ToolCall};
use monitorflow_common::remote_tools::registry::{protected_change, unreadable, KeyPath, MAX_DATA};
use monitorflow_common::remote_tools::Tool;
use serde::{Deserialize, Serialize};

use super::auth::CurrentUser;
use super::remote_tools::{checked, coded, open, tools_error};
use super::{ApiError, ApiState};

/// Query of `GET /api/servers/{id}/registry`.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[serde(deny_unknown_fields)]
pub struct KeyParams {
    /// `HKLM\SOFTWARE\Example` or `HKEY_USERS\S-1-5-18`; empty or left
    /// out for the roots.
    #[serde(default)]
    pub key: String,
}

/// A key's subkeys and values.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Key {
    /// The key as the server writes it, `HKLM\SOFTWARE\Example`; empty for
    /// the roots, which are then its subkeys.
    pub path: String,
    /// The key above, `null` at the roots: what "up" opens.
    pub parent: Option<String>,
    /// By name, without case.
    pub subkeys: Vec<Subkey>,
    /// By name, without case; the default value, named `""`, first.
    pub values: Vec<Value>,
    /// More than 10,000 subkeys and values, or more than 6 MiB of names
    /// and data: the last values, then the last subkeys, are left out.
    pub truncated: bool,
    /// The account the key is read as, `NT SERVICE\MonitorFlowAgent`.
    pub account: String,
    /// Whether the registry can be changed there: the server allows the
    /// tab to change, and its agent and update service can.
    pub can_change: bool,
    /// This key is Defender's, the firewall's, a protected service's, or
    /// under one: its values and subkeys are never changed.
    pub protected: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Subkey {
    pub name: String,
    /// Its whole path, what opening it asks for.
    pub path: String,
    /// It is, or holds, a protected key, or it is a first-level key
    /// (`HKLM\SOFTWARE`): it is never deleted.
    pub protected: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Value {
    /// `""` for the key's default value.
    pub name: String,
    /// `REG_SZ`, `REG_EXPAND_SZ`, `REG_MULTI_SZ`, `REG_DWORD`, `REG_QWORD`,
    /// `REG_BINARY`, or another of Windows' types, shown as bytes.
    #[serde(rename = "type")]
    pub kind: String,
    /// Strings as they are, one line per string of a `REG_MULTI_SZ`,
    /// numbers in decimal, anything else as hex bytes (`01 0a ff`).
    pub data: String,
    /// The data's size in bytes.
    pub size: u32,
    /// The data is larger than 64 KiB: `data` shows only its start, or
    /// nothing above 16 MiB.
    pub cut: bool,
}

fn value(v: RegistryValue) -> Value {
    Value {
        cut: v.size as usize > MAX_DATA,
        name: v.name,
        kind: v.kind,
        data: v.data,
        size: v.size,
    }
}

/// `GET /api/servers/{id}/registry`.
pub async fn read(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    params: Result<Query<KeyParams>, QueryRejection>,
) -> Result<Json<Key>, ApiError> {
    let params = params
        .map(|Query(p)| p)
        .map_err(|e| ApiError::Invalid(e.body_text()))?;
    let path = if params.key.trim().is_empty() {
        None
    } else {
        Some(KeyPath::parse(&params.key).map_err(|e| ApiError::Invalid(e.to_string()))?)
    };
    let (host, opener) = checked(&state, &user, &id, Tool::Registry, false).await?;
    if let Some(path) = path.as_ref().filter(|p| unreadable(p)) {
        return Err(coded(
            StatusCode::CONFLICT,
            "protected",
            format!("{path} holds the machine's password hashes and secrets: the Registry tab never reads it"),
        ));
    }
    let session = open(&state, opener).await?;
    let call = ToolCall {
        op: Some(tool_call::Op::ListKey(ListKey {
            key: path.as_ref().map(ToString::to_string).unwrap_or_default(),
        })),
    };
    let answer = session.call(&call).await.map_err(tools_error)?;
    let Some(tool_answer::Body::Key(key)) = answer.body else {
        return Err(coded(
            StatusCode::BAD_GATEWAY,
            "tool_failed",
            "the agent answered something else than a key",
        ));
    };
    Ok(Json(shown(path.as_ref(), key, host.changes())))
}

/// The agent's answer as the API shows it, with what the tab may change.
fn shown(
    path: Option<&KeyPath>,
    key: monitorflow_common::proto::v1::RegistryKey,
    can_change: bool,
) -> Key {
    let child = |name: &str| match path {
        Some(path) => {
            let mut child = path.clone();
            child.names.push(name.to_owned());
            Some(child)
        }
        None => KeyPath::parse(name).ok(),
    };
    Key {
        path: path.map(ToString::to_string).unwrap_or_default(),
        parent: path.map(|p| p.parent().map(|p| p.to_string()).unwrap_or_default()),
        subkeys: key
            .subkeys
            .into_iter()
            .map(|name| {
                let child = child(&name);
                Subkey {
                    path: child.as_ref().map(ToString::to_string).unwrap_or_default(),
                    protected: child.as_ref().is_none_or(|c| protected_change(c, true)),
                    name,
                }
            })
            .collect(),
        values: key.values.into_iter().map(value).collect(),
        truncated: key.truncated,
        account: key.account,
        can_change,
        protected: path.is_none_or(|p| protected_change(p, false)),
    }
}

#[cfg(test)]
mod tests {
    use monitorflow_common::proto::v1::RegistryKey;

    use super::*;

    fn agent_key(path: &str, subkeys: &[&str]) -> RegistryKey {
        RegistryKey {
            path: path.into(),
            subkeys: subkeys.iter().map(|s| (*s).to_owned()).collect(),
            values: vec![
                RegistryValue {
                    name: "Level".into(),
                    kind: "REG_DWORD".into(),
                    data: "3".into(),
                    size: 4,
                },
                RegistryValue {
                    name: "Blob".into(),
                    kind: "REG_BINARY".into(),
                    data: "00".into(),
                    size: 70_000,
                },
            ],
            truncated: false,
            account: r"NT SERVICE\MonitorFlowAgent".into(),
        }
    }

    #[test]
    fn the_roots_have_no_parent_and_are_never_changed() {
        let key = shown(None, agent_key("", &["HKLM", "HKU"]), true);
        assert_eq!((key.path.as_str(), key.parent), ("", None));
        assert!(key.protected);
        assert_eq!(key.subkeys[0].path, "HKLM");
        assert!(key.subkeys.iter().all(|k| k.protected));
    }

    #[test]
    fn subkeys_carry_their_path_and_what_may_be_deleted() {
        let path = KeyPath::parse(r"HKLM\SOFTWARE\Microsoft").unwrap();
        let key = shown(
            Some(&path),
            agent_key(r"HKLM\SOFTWARE\Microsoft", &["Windows Defender", "Example"]),
            true,
        );
        assert_eq!(key.path, r"HKLM\SOFTWARE\Microsoft");
        assert_eq!(key.parent.as_deref(), Some(r"HKLM\SOFTWARE"));
        // Values may be written here, but Defender's key is never deleted.
        assert!(!key.protected);
        assert_eq!(
            key.subkeys[0].path,
            r"HKLM\SOFTWARE\Microsoft\Windows Defender"
        );
        assert!(key.subkeys[0].protected);
        assert!(!key.subkeys[1].protected);
        // A first-level key's parent is the root; a root's is the roots.
        let software = KeyPath::parse(r"HKLM\SOFTWARE").unwrap();
        assert_eq!(
            shown(Some(&software), agent_key("", &[]), true)
                .parent
                .as_deref(),
            Some("HKLM")
        );
        let root = KeyPath::parse("HKLM").unwrap();
        assert_eq!(
            shown(Some(&root), agent_key("", &[]), true)
                .parent
                .as_deref(),
            Some("")
        );
    }

    #[test]
    fn values_say_when_their_data_is_cut() {
        let path = KeyPath::parse(r"HKLM\SOFTWARE\Microsoft\Windows Defender").unwrap();
        let key = shown(Some(&path), agent_key("", &[]), false);
        assert!(key.protected);
        assert!(!key.can_change);
        assert!(!key.values[0].cut);
        assert!(key.values[1].cut);
        let json = serde_json::to_value(&key.values[0]).unwrap();
        assert_eq!(json["type"], "REG_DWORD");
    }
}
