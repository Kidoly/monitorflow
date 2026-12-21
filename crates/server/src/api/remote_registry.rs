//! The Registry tab of a Windows server's page (ADR-0241): browsing its
//! keys and values, setting and deleting values, creating and deleting
//! keys. See [`super::remote_tools`] for who may.
//!
//! Each change is checked here as the update service checks it again
//! ([`registry::checked`]), signed for the server's agent, and audited
//! with what was there before and what was written, cut at 1 KiB and
//! redacted as AI context is (ADR-0040); a value whose name says it
//! holds a secret is written `[redacted]`.

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use monitorflow_common::proto::v1::{
    tool_answer, tool_call, ListKey, RegistryChange, RegistryValue, ToolCall, ToolChanged,
};
use monitorflow_common::remote_tools::registry::{
    self, op, protected_change, unreadable, KeyPath, Refused, MAX_DATA,
};
use monitorflow_common::remote_tools::Tool;
use prost::Message;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::auth::CurrentUser;
use super::remote_tools::{checked, coded, open, tools_error};
use super::sensors::body;
use super::{ApiError, ApiState};
use crate::remediation::redact::Redactor;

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
    let params = query(params)?;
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

/// Bytes of a value's data in the audit log.
const AUDIT_DATA: usize = 1024;

/// Body of `PUT /api/servers/{id}/registry/values`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SetValue {
    /// The key, which exists: `HKLM\SOFTWARE\Example`.
    pub key: String,
    /// The value's name; `""` for the key's default value.
    #[serde(default)]
    pub name: String,
    /// `REG_SZ`, `REG_EXPAND_SZ`, `REG_MULTI_SZ`, `REG_DWORD`, `REG_QWORD`
    /// or `REG_BINARY`.
    #[serde(rename = "type")]
    pub kind: String,
    /// As the key's list shows it: strings as they are, one line per
    /// string of a `REG_MULTI_SZ`, numbers in decimal or `0x` hex, bytes as
    /// hex pairs (`01 0a ff`); at most 64 KiB once stored.
    pub data: String,
}

/// Query of `DELETE /api/servers/{id}/registry/values`.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[serde(deny_unknown_fields)]
pub struct ValueParams {
    pub key: String,
    /// `""` or left out for the default value.
    #[serde(default)]
    pub name: String,
}

/// Body of `POST /api/servers/{id}/registry/keys`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateKey {
    /// The new key, whose parent exists: `HKLM\SOFTWARE\Example\New`.
    pub key: String,
}

/// Query of `DELETE /api/servers/{id}/registry/keys`.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[serde(deny_unknown_fields)]
pub struct KeyDeleteParams {
    pub key: String,
    /// Also delete what it holds; without, a key that holds anything is
    /// refused with `invalid`.
    #[serde(default)]
    pub recursive: bool,
}

/// A value's type and data.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ValueData {
    #[serde(rename = "type")]
    pub kind: String,
    pub data: String,
}

/// What a change of the registry did.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct RegistryChanged {
    /// In a sentence: "Set Level in HKLM\SOFTWARE\Example".
    pub message: String,
    /// The value before (`null` when there was none) and after (`null`
    /// once deleted); `null` for keys.
    pub before: Option<ValueData>,
    pub after: Option<ValueData>,
    /// A key deleted with what it held: how many subkeys and values went.
    pub deleted: u32,
}

fn some_value(kind: String, data: String) -> Option<ValueData> {
    (!kind.is_empty()).then_some(ValueData { kind, data })
}

/// Whether a value's name says it holds a secret (ADR-0241): `password`,
/// `passwd`, `secret`, `token`, `credential` or `passphrase` in it, or
/// `key` as a word of its own (`API_KEY`, `ProductKey`, not `Keyboard`).
pub fn secret_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    if [
        "password",
        "passwd",
        "secret",
        "token",
        "credential",
        "passphrase",
    ]
    .iter()
    .any(|w| lower.contains(w))
    {
        return true;
    }
    // Words split at anything but a letter or digit, and where a lower
    // case letter meets an upper case one.
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut previous_lower = false;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            words.push(std::mem::take(&mut word));
            previous_lower = false;
            continue;
        }
        if c.is_uppercase() && previous_lower {
            words.push(std::mem::take(&mut word));
        }
        previous_lower = c.is_lowercase();
        word.extend(c.to_lowercase());
    }
    words.push(word);
    words.iter().any(|w| w == "key")
}

/// A value's type and data as the audit log keeps them: cut at 1 KiB,
/// redacted, or `[redacted]` whole when the value's name says it holds a
/// secret; `null` for no value.
pub fn audited(name: &str, kind: &str, data: &str) -> serde_json::Value {
    if kind.is_empty() {
        return serde_json::Value::Null;
    }
    let data = if secret_name(name) {
        "[redacted]".to_owned()
    } else {
        let mut end = data.len().min(AUDIT_DATA);
        while !data.is_char_boundary(end) {
            end -= 1;
        }
        let cut = if end < data.len() {
            format!("{}…", &data[..end])
        } else {
            data.to_owned()
        };
        Redactor::new().redact(&cut).to_string()
    };
    json!({ "type": kind, "data": data })
}

/// Runs a change: checks it as the update service will, then the role and
/// the host's consent, then protection, signs it, sends it and audits it.
async fn run(
    state: &ApiState,
    user: &CurrentUser,
    id: &str,
    request: RegistryChange,
) -> Result<Json<RegistryChanged>, ApiError> {
    let check = registry::checked(&request);
    if let Err(refused @ (Refused::Op(_) | Refused::Invalid(_))) = &check {
        return Err(ApiError::Invalid(refused.to_string()));
    }
    let (_, opener) = checked(state, user, id, Tool::Registry, true).await?;
    let change =
        check.map_err(|refused| coded(StatusCode::CONFLICT, "protected", refused.to_string()))?;
    let session = open(state, opener).await?;
    let result = session.change(request.encode_to_vec()).await;
    let mut details = json!({ "key": change.key.to_string() });
    if change.op == op::SET_VALUE || change.op == op::DELETE_VALUE {
        details["name"] = json!(change.name);
    }
    if change.op == op::SET_VALUE {
        details["asked"] = audited(&change.name, &request.kind, &request.data);
    }
    if change.op == op::DELETE_KEY {
        details["recursive"] = json!(change.recursive);
    }
    if let Ok(done) = &result {
        if change.op == op::DELETE_KEY {
            details["deleted"] = json!(done.count);
        } else if change.op != op::CREATE_KEY {
            details["before"] = audited(&change.name, &done.before_kind, &done.before);
            details["after"] = audited(&change.name, &done.after_kind, &done.after);
        }
    }
    session
        .record(&format!("remote_registry.{}", change.op), details, &result)
        .await
        .map_err(tools_error)?;
    let ToolChanged {
        message,
        count,
        before,
        after,
        before_kind,
        after_kind,
        ..
    } = result.map_err(tools_error)?;
    let values = change.op == op::SET_VALUE || change.op == op::DELETE_VALUE;
    Ok(Json(RegistryChanged {
        message,
        before: values.then(|| some_value(before_kind, before)).flatten(),
        after: values.then(|| some_value(after_kind, after)).flatten(),
        deleted: if change.op == op::DELETE_KEY {
            count
        } else {
            0
        },
    }))
}

fn query<T>(params: Result<Query<T>, QueryRejection>) -> Result<T, ApiError> {
    params
        .map(|Query(p)| p)
        .map_err(|e| ApiError::Invalid(e.body_text()))
}

/// `PUT /api/servers/{id}/registry/values`.
pub async fn set_value(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<SetValue>, JsonRejection>,
) -> Result<Json<RegistryChanged>, ApiError> {
    let SetValue {
        key,
        name,
        kind,
        data,
    } = body(request)?;
    let request = RegistryChange {
        op: op::SET_VALUE.into(),
        key,
        name,
        kind,
        data,
        recursive: false,
    };
    run(&state, &user, &id, request).await
}

/// `DELETE /api/servers/{id}/registry/values`.
pub async fn delete_value(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    params: Result<Query<ValueParams>, QueryRejection>,
) -> Result<Json<RegistryChanged>, ApiError> {
    let ValueParams { key, name } = query(params)?;
    let request = RegistryChange {
        op: op::DELETE_VALUE.into(),
        key,
        name,
        ..RegistryChange::default()
    };
    run(&state, &user, &id, request).await
}

/// `POST /api/servers/{id}/registry/keys`.
pub async fn create_key(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<CreateKey>, JsonRejection>,
) -> Result<Json<RegistryChanged>, ApiError> {
    let CreateKey { key } = body(request)?;
    let request = RegistryChange {
        op: op::CREATE_KEY.into(),
        key,
        ..RegistryChange::default()
    };
    run(&state, &user, &id, request).await
}

/// `DELETE /api/servers/{id}/registry/keys`.
pub async fn delete_key(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    params: Result<Query<KeyDeleteParams>, QueryRejection>,
) -> Result<Json<RegistryChanged>, ApiError> {
    let KeyDeleteParams { key, recursive } = query(params)?;
    let request = RegistryChange {
        op: op::DELETE_KEY.into(),
        key,
        recursive,
        ..RegistryChange::default()
    };
    run(&state, &user, &id, request).await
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

    #[test]
    fn secret_names_are_known_by_their_words() {
        for name in [
            "DefaultPassword",
            "db_passwd",
            "ClientSecret",
            "AccessToken",
            "StoredCredentials",
            "Passphrase",
            "API_KEY",
            "ProductKey",
            "key",
            "License Key",
        ] {
            assert!(secret_name(name), "{name}");
        }
        for name in ["Keyboard Layout", "Monkey", "DisplayName", "", "Hotkeys"] {
            assert!(!secret_name(name), "{name}");
        }
    }

    #[test]
    fn the_audit_keeps_values_short_and_without_secrets() {
        assert_eq!(audited("Level", "", ""), serde_json::Value::Null);
        assert_eq!(
            audited("Level", "REG_DWORD", "3"),
            json!({"type": "REG_DWORD", "data": "3"})
        );
        // A secret's name hides its data whole, whatever it is.
        assert_eq!(
            audited("DefaultPassword", "REG_SZ", "hunter2"),
            json!({"type": "REG_SZ", "data": "[redacted]"})
        );
        // What looks like a secret is redacted as in AI context.
        let shown = audited("Url", "REG_SZ", "https://alice:s3cr3tP4ss@example.com/");
        assert!(!shown.to_string().contains("s3cr3tP4ss"), "{shown}");
        // Cut at 1 KiB, on a character's boundary.
        let long = "é".repeat(1_000);
        let shown = audited("Notes", "REG_SZ", &long);
        let data = shown["data"].as_str().unwrap();
        assert!(data.ends_with('…'));
        assert_eq!(data.len(), 1024 + '…'.len_utf8());
    }
}
