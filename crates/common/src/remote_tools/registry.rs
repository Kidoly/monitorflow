//! The Registry tab's words (ADR-0241): key paths, value types and data
//! written as text, the same for the agent, the update service and the
//! central server. Nothing here calls Windows, so every rule is tested on
//! every system.

use std::fmt;

use crate::proto::v1::RegistryChange;

/// Subkeys and values of one key, together, in one answer; the rest is
/// left out and the answer says `truncated`.
pub const MAX_ENTRIES: usize = 10_000;
/// Bytes of a value's data in a list or a change.
pub const MAX_DATA: usize = 64 * 1024;
/// Bytes of a key's path, root included.
pub const MAX_PATH: usize = 2_048;
/// Characters of a key's name, Windows' own limit.
pub const MAX_KEY_NAME: usize = 255;
/// Characters of a value's name, Windows' own limit.
pub const MAX_VALUE_NAME: usize = 16_383;

/// The two roots the tab shows; the others are views of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Root {
    LocalMachine,
    Users,
}

impl Root {
    pub const ALL: [Root; 2] = [Root::LocalMachine, Root::Users];

    /// How a path starts: `HKLM`, `HKU`.
    pub fn short(self) -> &'static str {
        match self {
            Root::LocalMachine => "HKLM",
            Root::Users => "HKU",
        }
    }

    /// Windows' full name: `HKEY_LOCAL_MACHINE`.
    pub fn long(self) -> &'static str {
        match self {
            Root::LocalMachine => "HKEY_LOCAL_MACHINE",
            Root::Users => "HKEY_USERS",
        }
    }

    fn named(name: &str) -> Option<Root> {
        Root::ALL
            .into_iter()
            .find(|r| r.short().eq_ignore_ascii_case(name) || r.long().eq_ignore_ascii_case(name))
    }
}

/// Why a path or a value is refused, said to the person who typed it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Invalid {
    #[error("a key path starts with HKLM or HKU")]
    Root,
    #[error("a key path has no empty part")]
    EmptyPart,
    #[error("a key's name has at most {MAX_KEY_NAME} characters")]
    LongName,
    #[error("a key path has at most {MAX_PATH} bytes")]
    LongPath,
    #[error("a value's name has at most {MAX_VALUE_NAME} characters")]
    LongValueName,
    #[error("names and data cannot hold the NUL character")]
    Nul,
    #[error("a value is of type REG_SZ, REG_EXPAND_SZ, REG_MULTI_SZ, REG_DWORD, REG_QWORD or REG_BINARY")]
    Type,
    #[error("{0}")]
    Data(&'static str),
    #[error("a value's data has at most {MAX_DATA} bytes")]
    LongData,
    #[error("HKLM and HKU are the registry's roots: they are never created or deleted")]
    RootKey,
}

/// A key: a root and the names under it, as typed (Windows keeps the case
/// a key was created with, and compares without it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPath {
    pub root: Root,
    pub names: Vec<String>,
}

impl KeyPath {
    /// Reads `HKLM\SOFTWARE\Example`, `HKEY_USERS\S-1-5-18` or what
    /// regedit's address bar copies (`Computer\HKEY_LOCAL_MACHINE\…`).
    /// Ending backslashes are ignored.
    pub fn parse(text: &str) -> Result<KeyPath, Invalid> {
        let text = text.trim();
        if text.len() > MAX_PATH {
            return Err(Invalid::LongPath);
        }
        if text.contains('\0') {
            return Err(Invalid::Nul);
        }
        let text = text.trim_end_matches('\\');
        let mut parts = text.split('\\');
        let mut first = parts.next().unwrap_or_default();
        if first.eq_ignore_ascii_case("Computer") {
            first = parts.next().unwrap_or_default();
        }
        let root = Root::named(first).ok_or(Invalid::Root)?;
        let names = parts
            .map(|name| {
                if name.is_empty() {
                    Err(Invalid::EmptyPart)
                } else if name.chars().count() > MAX_KEY_NAME {
                    Err(Invalid::LongName)
                } else {
                    Ok(name.to_owned())
                }
            })
            .collect::<Result<_, _>>()?;
        Ok(KeyPath { root, names })
    }

    /// The path under the root, as Windows' functions take it:
    /// `SOFTWARE\Example`, empty for the root itself.
    pub fn under_root(&self) -> String {
        self.names.join("\\")
    }

    /// The key's own name; the root's short name for a root.
    pub fn name(&self) -> &str {
        self.names.last().map_or(self.root.short(), String::as_str)
    }

    pub fn parent(&self) -> Option<KeyPath> {
        let (_, names) = self.names.split_last()?;
        Some(KeyPath {
            root: self.root,
            names: names.to_vec(),
        })
    }

    /// The names under the root without case, with every `ControlSetNNN`
    /// read as `CurrentControlSet` and `Wow6432Node` as the key it mirrors,
    /// so that one rule covers every spelling of a key.
    fn canonical(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::with_capacity(self.names.len());
        for name in &self.names {
            let lower = name.to_lowercase();
            if lower == "wow6432node" {
                continue;
            }
            let control_set = out.len() == 1
                && out[0] == "system"
                && self.root == Root::LocalMachine
                && lower
                    .strip_prefix("controlset")
                    .is_some_and(|n| n.len() == 3 && n.bytes().all(|b| b.is_ascii_digit()));
            out.push(if control_set {
                "currentcontrolset".to_owned()
            } else {
                lower
            });
        }
        out
    }
}

impl fmt::Display for KeyPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.root.short())?;
        for name in &self.names {
            write!(f, "\\{name}")?;
        }
        Ok(())
    }
}

/// Checks a value's name: empty names the key's default value.
pub fn value_name(name: &str) -> Result<(), Invalid> {
    if name.contains('\0') {
        Err(Invalid::Nul)
    } else if name.chars().count() > MAX_VALUE_NAME {
        Err(Invalid::LongValueName)
    } else {
        Ok(())
    }
}

/// Keys under `HKLM` never changed (ADR-0241), canonical: SAM and
/// SECURITY, Defender's and the firewall's keys. The keys of the
/// protected services are added by [`protected_change`].
const PROTECTED_KEYS: &[&str] = &[
    "sam",
    "security",
    "software\\microsoft\\windows defender",
    "software\\microsoft\\windows advanced threat protection",
    "software\\policies\\microsoft\\windows defender",
    "software\\policies\\microsoft\\windows advanced threat protection",
    "software\\policies\\microsoft\\windowsfirewall",
    "system\\currentcontrolset\\services\\sharedaccess\\parameters\\firewallpolicy",
];

/// Whether reading `key` is refused outright: `HKLM\SAM` and
/// `HKLM\SECURITY`, which hold the machine's password hashes and secrets.
pub fn unreadable(key: &KeyPath) -> bool {
    key.root == Root::LocalMachine
        && key
            .canonical()
            .first()
            .is_some_and(|n| n == "sam" || n == "security")
}

/// Whether a change at `key` is refused (ADR-0241): anything at or under
/// a protected key, a protected service's key included; and, when it
/// deletes `key`, a key that holds one of them or a first-level key
/// (`HKLM\SOFTWARE`, `HKU\S-1-5-18`).
pub fn protected_change(key: &KeyPath, deletes_key: bool) -> bool {
    let names = key.canonical();
    if deletes_key && names.len() <= 1 {
        return true;
    }
    if key.root != Root::LocalMachine {
        return false;
    }
    let services = super::protected::WINDOWS_SERVICES
        .iter()
        .map(|s| format!("system\\currentcontrolset\\services\\{}", s.to_lowercase()));
    let path = names.join("\\");
    PROTECTED_KEYS
        .iter()
        .map(|k| (*k).to_owned())
        .chain(services)
        .any(|protected| under(&path, &protected) || (deletes_key && under(&protected, &path)))
}

/// Whether `path` is `key` or under it.
fn under(path: &str, key: &str) -> bool {
    path == key
        || path
            .strip_prefix(key)
            .is_some_and(|rest| rest.starts_with('\\'))
}

/// Value types, by Windows' names and numbers.
pub mod kind {
    pub const NONE: &str = "REG_NONE";
    pub const SZ: &str = "REG_SZ";
    pub const EXPAND_SZ: &str = "REG_EXPAND_SZ";
    pub const BINARY: &str = "REG_BINARY";
    pub const DWORD: &str = "REG_DWORD";
    pub const DWORD_BIG_ENDIAN: &str = "REG_DWORD_BIG_ENDIAN";
    pub const LINK: &str = "REG_LINK";
    pub const MULTI_SZ: &str = "REG_MULTI_SZ";
    pub const RESOURCE_LIST: &str = "REG_RESOURCE_LIST";
    pub const FULL_RESOURCE_DESCRIPTOR: &str = "REG_FULL_RESOURCE_DESCRIPTOR";
    pub const RESOURCE_REQUIREMENTS_LIST: &str = "REG_RESOURCE_REQUIREMENTS_LIST";
    pub const QWORD: &str = "REG_QWORD";

    /// The types the tab writes.
    pub const WRITABLE: [&str; 6] = [SZ, EXPAND_SZ, MULTI_SZ, DWORD, QWORD, BINARY];

    const BY_NUMBER: [&str; 12] = [
        NONE,
        SZ,
        EXPAND_SZ,
        BINARY,
        DWORD,
        DWORD_BIG_ENDIAN,
        LINK,
        MULTI_SZ,
        RESOURCE_LIST,
        FULL_RESOURCE_DESCRIPTOR,
        RESOURCE_REQUIREMENTS_LIST,
        QWORD,
    ];

    /// The name of Windows' type number; an unknown number is shown as
    /// bytes, like `REG_BINARY`, under its own number.
    pub fn name(number: u32) -> String {
        BY_NUMBER
            .get(number as usize)
            .map_or_else(|| format!("REG_{number}"), |n| (*n).to_owned())
    }

    /// The number of a writable type.
    pub fn number(name: &str) -> Option<u32> {
        if !WRITABLE.contains(&name) {
            return None;
        }
        BY_NUMBER.iter().position(|n| *n == name).map(|n| n as u32)
    }
}

/// A value's data as the tab shows it: strings as they are, one line per
/// string of a `REG_MULTI_SZ`, numbers in decimal, anything else as hex
/// bytes (`01 0a ff`).
pub fn data_text(number: u32, bytes: &[u8]) -> String {
    let wide = || {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect::<Vec<u16>>()
    };
    match kind::name(number).as_str() {
        kind::SZ | kind::EXPAND_SZ | kind::LINK => {
            let wide = wide();
            let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
            String::from_utf16_lossy(&wide[..end])
        }
        kind::MULTI_SZ => {
            let wide = wide();
            wide.split(|&c| c == 0)
                .take_while(|s| !s.is_empty())
                .map(String::from_utf16_lossy)
                .collect::<Vec<_>>()
                .join("\n")
        }
        kind::DWORD if bytes.len() == 4 => {
            u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]).to_string()
        }
        kind::DWORD_BIG_ENDIAN if bytes.len() == 4 => {
            u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]).to_string()
        }
        kind::QWORD if bytes.len() == 8 => {
            let mut b = [0u8; 8];
            b.copy_from_slice(bytes);
            u64::from_le_bytes(b).to_string()
        }
        _ => hex(bytes),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The bytes Windows stores for `text` written as the type `name`, the
/// reverse of [`data_text`]: a number in decimal or `0x` hex, bytes as hex
/// pairs with or without spaces or commas.
pub fn data_bytes(name: &str, text: &str) -> Result<(u32, Vec<u8>), Invalid> {
    let number = kind::number(name).ok_or(Invalid::Type)?;
    let wide = |s: &str, out: &mut Vec<u8>| {
        for unit in s.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
    };
    let bytes = match name {
        kind::SZ | kind::EXPAND_SZ => {
            if text.contains('\0') {
                return Err(Invalid::Nul);
            }
            let mut out = Vec::with_capacity(text.len() * 2 + 2);
            wide(text, &mut out);
            out
        }
        kind::MULTI_SZ => {
            if text.contains('\0') {
                return Err(Invalid::Nul);
            }
            let mut out = Vec::new();
            let text = text.strip_suffix('\n').unwrap_or(text);
            if !text.is_empty() {
                for line in text.split('\n') {
                    let line = line.strip_suffix('\r').unwrap_or(line);
                    if line.is_empty() {
                        return Err(Invalid::Data("a REG_MULTI_SZ value has no empty line"));
                    }
                    wide(line, &mut out);
                }
            }
            out.extend_from_slice(&[0, 0]);
            out
        }
        kind::DWORD => {
            let n = number_of(text).ok_or(Invalid::Data(
                "a REG_DWORD value is a number from 0 to 4294967295",
            ))?;
            u32::try_from(n)
                .map_err(|_| Invalid::Data("a REG_DWORD value is a number from 0 to 4294967295"))?
                .to_le_bytes()
                .to_vec()
        }
        kind::QWORD => number_of(text)
            .ok_or(Invalid::Data(
                "a REG_QWORD value is a number from 0 to 18446744073709551615",
            ))?
            .to_le_bytes()
            .to_vec(),
        _ => {
            let digits: String = text
                .chars()
                .filter(|c| !c.is_whitespace() && *c != ',')
                .collect();
            if !digits.len().is_multiple_of(2) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Invalid::Data(
                    "a REG_BINARY value is hex bytes, such as 01 0a ff",
                ));
            }
            (0..digits.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).unwrap_or_default())
                .collect()
        }
    };
    if bytes.len() > MAX_DATA {
        return Err(Invalid::LongData);
    }
    Ok((number, bytes))
}

fn number_of(text: &str) -> Option<u64> {
    let text = text.trim();
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

/// What a change does.
pub mod op {
    /// Creates or replaces a value.
    pub const SET_VALUE: &str = "set_value";
    pub const DELETE_VALUE: &str = "delete_value";
    /// Creates a key whose parent exists.
    pub const CREATE_KEY: &str = "create_key";
    /// Deletes a key, with what it holds only when asked.
    pub const DELETE_KEY: &str = "delete_key";
    pub const ALL: [&str; 4] = [SET_VALUE, DELETE_VALUE, CREATE_KEY, DELETE_KEY];
}

/// A change checked, as the update service runs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// One of [`op::ALL`].
    pub op: &'static str,
    pub key: KeyPath,
    /// The value's name for [`op::SET_VALUE`] and [`op::DELETE_VALUE`],
    /// empty for the default value; empty for the others.
    pub name: String,
    /// [`op::SET_VALUE`]: Windows' type number and the bytes to store.
    pub data: Option<(u32, Vec<u8>)>,
    pub recursive: bool,
}

/// Why a change is refused before anything runs.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("`{0}` is not a change of the Registry tab")]
    Op(String),
    #[error(transparent)]
    Invalid(#[from] Invalid),
    #[error("{0} cannot be changed from the Registry tab: it keeps Windows, Defender, the firewall or the agent working")]
    Protected(String),
}

impl Refused {
    /// The tab's code: `protected` or `invalid`.
    pub fn code(&self) -> &'static str {
        match self {
            Refused::Protected(_) => super::code::PROTECTED,
            _ => super::code::INVALID,
        }
    }
}

/// Checks a change, the same on the central server, which refuses first,
/// and in the update service, which refuses again whatever the command
/// says.
pub fn checked(request: &RegistryChange) -> Result<Change, Refused> {
    let op = op::ALL
        .into_iter()
        .find(|o| *o == request.op)
        .ok_or_else(|| Refused::Op(request.op.escape_debug().to_string()))?;
    let key = KeyPath::parse(&request.key)?;
    let values = op == op::SET_VALUE || op == op::DELETE_VALUE;
    if values {
        value_name(&request.name)?;
    } else if key.names.is_empty() {
        return Err(Invalid::RootKey.into());
    }
    let data = if op == op::SET_VALUE {
        Some(data_bytes(&request.kind, &request.data)?)
    } else {
        None
    };
    if protected_change(&key, op == op::DELETE_KEY) {
        return Err(Refused::Protected(key.to_string()));
    }
    Ok(Change {
        op,
        key,
        name: if values {
            request.name.clone()
        } else {
            String::new()
        },
        data,
        recursive: op == op::DELETE_KEY && request.recursive,
    })
}

#[cfg(test)]
mod tests;
