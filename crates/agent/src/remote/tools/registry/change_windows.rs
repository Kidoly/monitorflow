//! Changing the registry as LocalSystem (ADR-0241): the update service's
//! side of `registry_change`, in the 64-bit view.
//!
//! The change is checked again whatever the command says
//! ([`registry::checked`]): Defender's, the firewall's and the protected
//! services' keys are never touched. Before a change the service reads
//! what is there, and the answer carries it back with what was written,
//! for the audit log.

use std::io;
use std::ptr::{null, null_mut};

use monitorflow_common::proto::v1::{tool_answer, RegistryChange, ToolAnswer, ToolChanged};
use monitorflow_common::remote_tools::registry::{
    self, data_text, kind, op, Change, KeyPath, MAX_DATA,
};
use monitorflow_common::remote_tools::{code, error};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS,
};
use windows_sys::Win32::Storage::FileSystem::DELETE;
use windows_sys::Win32::System::Registry::{
    RegCreateKeyExW, RegDeleteKeyExW, RegDeleteTreeW, RegDeleteValueW, RegEnumKeyExW,
    RegOpenKeyExW, RegQueryInfoKeyW, RegQueryValueExW, RegSetValueExW, HKEY, KEY_CREATE_SUB_KEY,
    KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY,
    REG_OPENED_EXISTING_KEY, REG_OPTION_NON_VOLATILE,
};

use super::windows::{wide, Key};

/// A change refused or failed, as the session answers it.
type Failed = ToolAnswer;

/// Runs `request` and answers what it did.
pub fn change(request: &RegistryChange) -> ToolAnswer {
    let change = match registry::checked(request) {
        Ok(change) => change,
        Err(refused) => return error(refused.code(), refused.to_string()),
    };
    let done = match change.op {
        op::SET_VALUE => set_value(&change),
        op::DELETE_VALUE => delete_value(&change),
        op::CREATE_KEY => create_key(&change),
        _ => delete_key(&change),
    };
    match done {
        Ok(changed) => ToolAnswer {
            body: Some(tool_answer::Body::Changed(Box::new(changed))),
        },
        Err(failed) => failed,
    }
}

/// Why `what` failed, from Windows' error code.
fn failed(what: &str, status: u32) -> Failed {
    match status {
        ERROR_FILE_NOT_FOUND => error(code::NOT_FOUND, format!("{what} does not exist")),
        ERROR_ACCESS_DENIED => error(
            code::PERMISSION_DENIED,
            format!("Windows refused to change {what}"),
        ),
        _ => error(
            code::FAILED,
            format!(
                "cannot change {what}: {}",
                io::Error::from_raw_os_error(status as i32)
            ),
        ),
    }
}

fn open(key: &KeyPath, access: u32) -> Result<Key, Failed> {
    Key::open(key, access).map_err(|status| failed(&format!("the key {key}"), status))
}

/// How the tab names a value: `(Default)` for the empty name.
fn shown(name: &str) -> &str {
    if name.is_empty() {
        "(Default)"
    } else {
        name
    }
}

/// The value `name` of `key`: its type number and data, or `None`.
fn value(key: &Key, name: &[u16]) -> Result<Option<(u32, Vec<u8>)>, u32> {
    let mut data = Vec::new();
    loop {
        let mut number = 0u32;
        let mut size = data.len() as u32;
        // SAFETY: `name` is NUL-terminated; `data` holds `size` bytes, or
        // is empty and only the size is asked for.
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                name.as_ptr(),
                null(),
                &mut number,
                if data.is_empty() {
                    null_mut()
                } else {
                    data.as_mut_ptr()
                },
                &mut size,
            )
        };
        match status {
            ERROR_FILE_NOT_FOUND => return Ok(None),
            ERROR_SUCCESS if data.len() >= size as usize => {
                data.truncate(size as usize);
                return Ok(Some((number, data)));
            }
            // Sized, or grown since: read again with room for it.
            ERROR_SUCCESS | ERROR_MORE_DATA => data = vec![0u8; size.max(1) as usize],
            _ => return Err(status),
        }
    }
}

/// A value's type and data as the audit log shows them; empty for none.
fn words(value: Option<&(u32, Vec<u8>)>) -> (String, String) {
    match value {
        Some((number, bytes)) => (
            kind::name(*number),
            data_text(*number, &bytes[..bytes.len().min(MAX_DATA)]),
        ),
        None => (String::new(), String::new()),
    }
}

fn set_value(change: &Change) -> Result<ToolChanged, Failed> {
    let key = open(&change.key, KEY_QUERY_VALUE | KEY_SET_VALUE)?;
    let name = wide(&change.name);
    let what = format!("{} in {}", shown(&change.name), change.key);
    let before = value(&key, &name).map_err(|status| failed(&what, status))?;
    let (number, bytes) = change.data.clone().unwrap_or_default();
    // SAFETY: `name` is NUL-terminated and `bytes` holds the length given.
    let status = unsafe {
        RegSetValueExW(
            key.0,
            name.as_ptr(),
            0,
            number,
            bytes.as_ptr(),
            bytes.len() as u32,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(failed(&what, status));
    }
    let (before_kind, before) = words(before.as_ref());
    let (after_kind, after) = words(Some(&(number, bytes)));
    Ok(ToolChanged {
        message: format!("Set {what}"),
        name: change.name.clone(),
        before,
        after,
        before_kind,
        after_kind,
        ..ToolChanged::default()
    })
}

fn delete_value(change: &Change) -> Result<ToolChanged, Failed> {
    let key = open(&change.key, KEY_QUERY_VALUE | KEY_SET_VALUE)?;
    let name = wide(&change.name);
    let what = format!("the value {} in {}", shown(&change.name), change.key);
    let before = value(&key, &name)
        .map_err(|status| failed(&what, status))?
        .ok_or_else(|| failed(&what, ERROR_FILE_NOT_FOUND))?;
    // SAFETY: `name` is NUL-terminated.
    let status = unsafe { RegDeleteValueW(key.0, name.as_ptr()) };
    if status != ERROR_SUCCESS {
        return Err(failed(&what, status));
    }
    let (before_kind, before) = words(Some(&before));
    Ok(ToolChanged {
        message: format!("Deleted {what}"),
        name: change.name.clone(),
        before,
        before_kind,
        ..ToolChanged::default()
    })
}

/// The key's parent and own name; `checked` refused the roots.
fn parent(key: &KeyPath) -> (KeyPath, Vec<u16>) {
    (
        key.parent().unwrap_or_else(|| key.clone()),
        wide(key.name()),
    )
}

fn create_key(change: &Change) -> Result<ToolChanged, Failed> {
    let (parent_path, name) = parent(&change.key);
    let parent = open(&parent_path, KEY_CREATE_SUB_KEY)?;
    let mut created: HKEY = null_mut();
    let mut disposition = 0u32;
    // SAFETY: `name` is NUL-terminated; `created` receives a handle owned
    // by the `Key` below, and `disposition` says whether it was there.
    let status = unsafe {
        RegCreateKeyExW(
            parent.0,
            name.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_READ | KEY_WOW64_64KEY,
            null(),
            &mut created,
            &mut disposition,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(failed(&format!("the key {}", change.key), status));
    }
    drop(Key(created));
    if disposition == REG_OPENED_EXISTING_KEY {
        return Err(error(
            code::INVALID,
            format!("the key {} already exists", change.key),
        ));
    }
    Ok(ToolChanged {
        message: format!("Created {}", change.key),
        ..ToolChanged::default()
    })
}

/// How many subkeys and values `key` holds, at every depth.
fn count(key: &Key) -> Result<(u64, u64), u32> {
    let (mut subkeys, mut values, mut longest) = (0u32, 0u32, 0u32);
    // SAFETY: every out pointer is a local or null where Windows allows it.
    let status = unsafe {
        RegQueryInfoKeyW(
            key.0,
            null_mut(),
            null_mut(),
            null(),
            &mut subkeys,
            &mut longest,
            null_mut(),
            &mut values,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(status);
    }
    let (mut all_keys, mut all_values) = (u64::from(subkeys), u64::from(values));
    let mut name = vec![0u16; longest.max(255) as usize + 1];
    for index in 0.. {
        let mut len = name.len() as u32;
        // SAFETY: `name` holds `len` units; nothing else is asked for.
        let status = unsafe {
            RegEnumKeyExW(
                key.0,
                index,
                name.as_mut_ptr(),
                &mut len,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        match status {
            ERROR_SUCCESS => {}
            ERROR_NO_MORE_ITEMS => break,
            _ => return Err(status),
        }
        name[len as usize] = 0;
        let mut sub: HKEY = null_mut();
        // SAFETY: `name` is NUL-terminated at `len`; `sub` is owned by
        // the `Key` below.
        let status = unsafe {
            RegOpenKeyExW(
                key.0,
                name.as_ptr(),
                0,
                KEY_READ | KEY_WOW64_64KEY,
                &mut sub,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(status);
        }
        let (keys, vals) = count(&Key(sub))?;
        all_keys += keys;
        all_values += vals;
    }
    Ok((all_keys, all_values))
}

fn delete_key(change: &Change) -> Result<ToolChanged, Failed> {
    let what = format!("the key {}", change.key);
    let (subkeys, values) =
        count(&open(&change.key, KEY_READ)?).map_err(|status| failed(&what, status))?;
    if !change.recursive && subkeys + values > 0 {
        return Err(error(
            code::INVALID,
            format!(
                "{} holds {subkeys} subkeys and {values} values: delete it with everything in it to remove them too",
                change.key
            ),
        ));
    }
    let (parent_path, name) = parent(&change.key);
    let parent = open(
        &parent_path,
        DELETE | KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE | KEY_SET_VALUE,
    )?;
    // SAFETY: `name` is NUL-terminated and names a subkey of `parent`.
    let status = unsafe {
        if change.recursive {
            RegDeleteTreeW(parent.0, name.as_ptr())
        } else {
            RegDeleteKeyExW(parent.0, name.as_ptr(), KEY_WOW64_64KEY, 0)
        }
    };
    if status != ERROR_SUCCESS {
        return Err(failed(&what, status));
    }
    let message = if subkeys + values > 0 {
        format!(
            "Deleted {} and the {subkeys} subkeys and {values} values it held",
            change.key
        )
    } else {
        format!("Deleted {}", change.key)
    };
    Ok(ToolChanged {
        message,
        count: u32::try_from(subkeys + values).unwrap_or(u32::MAX),
        before: format!("{subkeys} subkeys, {values} values"),
        ..ToolChanged::default()
    })
}
