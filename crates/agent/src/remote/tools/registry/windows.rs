//! Reading a key with Windows' registry functions, in the 64-bit view of
//! the registry, as `NT SERVICE\MonitorFlowAgent`: its subkeys
//! (`RegEnumKeyExW`), then its values with their type and data
//! (`RegEnumValueW`).

use std::io;
use std::ptr::{null, null_mut};

use monitorflow_common::proto::v1::{RegistryKey, RegistryValue};
use monitorflow_common::remote_tools::registry::{
    data_text, kind, KeyPath, Root, MAX_DATA, MAX_ENTRIES,
};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, RegQueryInfoKeyW, HKEY,
    HKEY_LOCAL_MACHINE, HKEY_USERS, KEY_READ, KEY_WOW64_64KEY,
};

use super::{finish, ReadError};

/// The account keys are read as.
pub const ACCOUNT: &str = r"NT SERVICE\MonitorFlowAgent";
/// The largest value read whole; a larger one keeps its name, type and
/// size, without data.
const MAX_READ: u32 = 16 * 1024 * 1024;

/// An open key, closed when dropped.
pub struct Key(pub HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by `Key::open`, is not one of the
        // predefined roots' (those are never wrapped), and is closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

/// `text` as a NUL-terminated wide string.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Windows' handle of a root.
pub fn root(root: Root) -> HKEY {
    match root {
        Root::LocalMachine => HKEY_LOCAL_MACHINE,
        Root::Users => HKEY_USERS,
    }
}

impl Key {
    /// Opens `path` in the 64-bit view with `access`; Windows' error code
    /// otherwise.
    pub fn open(path: &KeyPath, access: u32) -> Result<Key, u32> {
        let under = wide(&path.under_root());
        let mut key: HKEY = null_mut();
        // SAFETY: `under` is NUL-terminated and outlives the call; `key`
        // receives the handle, owned by the `Key` returned.
        let status = unsafe {
            RegOpenKeyExW(
                root(path.root),
                under.as_ptr(),
                0,
                access | KEY_WOW64_64KEY,
                &mut key,
            )
        };
        if status == ERROR_SUCCESS {
            Ok(Key(key))
        } else {
            Err(status)
        }
    }
}

/// Why `path` could not be read, from Windows' error code.
pub fn read_error(path: &KeyPath, status: u32) -> ReadError {
    match status {
        ERROR_FILE_NOT_FOUND => ReadError::NotFound(path.to_string()),
        ERROR_ACCESS_DENIED => ReadError::Denied(path.to_string()),
        _ => ReadError::Io(
            path.to_string(),
            io::Error::from_raw_os_error(status as i32),
        ),
    }
}

/// The two roots, as subkeys of the empty path.
pub fn roots() -> RegistryKey {
    RegistryKey {
        path: String::new(),
        subkeys: Root::ALL.iter().map(|r| r.short().to_owned()).collect(),
        values: Vec::new(),
        truncated: false,
        account: ACCOUNT.to_owned(),
    }
}

/// What `RegQueryInfoKeyW` says of a key: how many subkeys and values, and
/// the longest name and data, to size the buffers.
#[derive(Default)]
struct Sizes {
    subkeys: u32,
    subkey_name: u32,
    values: u32,
    value_name: u32,
    data: u32,
}

fn sizes(key: &Key, path: &KeyPath) -> Result<Sizes, ReadError> {
    let mut s = Sizes::default();
    // SAFETY: every out pointer is a field of `s` or null where Windows
    // allows it; the class buffer is not asked for.
    let status = unsafe {
        RegQueryInfoKeyW(
            key.0,
            null_mut(),
            null_mut(),
            null(),
            &mut s.subkeys,
            &mut s.subkey_name,
            null_mut(),
            &mut s.values,
            &mut s.value_name,
            &mut s.data,
            null_mut(),
            null_mut(),
        )
    };
    if status == ERROR_SUCCESS {
        Ok(s)
    } else {
        Err(read_error(path, status))
    }
}

/// The key at `path`: its subkeys and values, as the agent's account may
/// read them.
pub fn read(path: &KeyPath) -> Result<RegistryKey, ReadError> {
    let key = Key::open(path, KEY_READ).map_err(|status| read_error(path, status))?;
    let sizes = sizes(&key, path)?;
    let subkeys = subkeys(&key, path, &sizes)?;
    let values = values(&key, path, &sizes)?;
    Ok(finish(path, subkeys, values, ACCOUNT.to_owned()))
}

fn subkeys(key: &Key, path: &KeyPath, sizes: &Sizes) -> Result<Vec<String>, ReadError> {
    let mut out = Vec::with_capacity(sizes.subkeys as usize);
    // Names are at most 255 characters; one more for the NUL.
    let mut name = vec![0u16; sizes.subkey_name.max(255) as usize + 1];
    // One more than the tab shows, to know there were more.
    for index in 0..=MAX_ENTRIES as u32 {
        let mut len = name.len() as u32;
        // SAFETY: `name` holds `len` units; the class and time are not
        // asked for.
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
            ERROR_SUCCESS => out.push(String::from_utf16_lossy(&name[..len as usize])),
            ERROR_NO_MORE_ITEMS => break,
            _ => return Err(read_error(path, status)),
        }
    }
    Ok(out)
}

fn values(key: &Key, path: &KeyPath, sizes: &Sizes) -> Result<Vec<RegistryValue>, ReadError> {
    let mut out = Vec::with_capacity(sizes.values as usize);
    let mut name = vec![0u16; sizes.value_name.max(16_383) as usize + 1];
    let mut data = vec![0u8; sizes.data.min(MAX_READ) as usize];
    for index in 0..=MAX_ENTRIES as u32 {
        let mut name_len = name.len() as u32;
        let mut number = 0u32;
        let mut size = data.len() as u32;
        // SAFETY: `name` holds `name_len` units and `data` holds `size`
        // bytes; Windows writes within them.
        let mut status = unsafe {
            RegEnumValueW(
                key.0,
                index,
                name.as_mut_ptr(),
                &mut name_len,
                null(),
                &mut number,
                data.as_mut_ptr(),
                &mut size,
            )
        };
        let mut whole = true;
        if status == ERROR_MORE_DATA {
            // Larger than what is read whole, or grown since: its name,
            // type and size only.
            whole = false;
            name_len = name.len() as u32;
            // SAFETY: as above, without data.
            status = unsafe {
                RegEnumValueW(
                    key.0,
                    index,
                    name.as_mut_ptr(),
                    &mut name_len,
                    null(),
                    &mut number,
                    null_mut(),
                    &mut size,
                )
            };
        }
        match status {
            ERROR_SUCCESS => {}
            ERROR_NO_MORE_ITEMS => break,
            _ => return Err(read_error(path, status)),
        }
        let shown = if whole {
            let bytes = &data[..(size as usize).min(data.len())];
            data_text(number, &bytes[..bytes.len().min(MAX_DATA)])
        } else {
            String::new()
        };
        out.push(RegistryValue {
            name: String::from_utf16_lossy(&name[..name_len as usize]),
            kind: kind::name(number),
            data: shown,
            size,
        });
    }
    Ok(out)
}
