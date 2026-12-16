//! Files sessions (ADR-0198): what the central server and the agent agree
//! on about paths, limits and error codes. Both check every path with
//! [`check_path`], so the path the audit log keeps is the path acted on,
//! up to the links the account follows.

/// `RemoteSessionOpen.kind` of a files session, opened by the command
/// kind `remote_files`.
pub const FILES: &str = "files";

/// Entries a listing holds at most; `truncated` says there were more.
pub const MAX_LIST: usize = 10_000;
/// Bytes a preview reads at most.
pub const PREVIEW_BYTES: usize = 256 * 1024;
/// A preview is refused when this many first bytes hold a NUL byte.
pub const TEXT_PROBE: usize = 8 * 1024;
/// Chunks of one transfer in flight beyond the other side's last
/// `delivered`: 512 KiB, as for desktops.
pub const WINDOW: u64 = 128;
/// How often a side says how many chunks it took.
pub const DELIVERED_EVERY: u64 = 32;
/// Requests one session runs at once.
pub const MAX_REQUESTS: usize = 4;
/// Bounds of `remote_access_settings.files_max_bytes`, and its default.
pub const MIN_TRANSFER_BYTES: u64 = 1 << 20;
pub const MAX_TRANSFER_BYTES: u64 = 16 << 30;
pub const DEFAULT_TRANSFER_BYTES: u64 = 1 << 30;
/// Longest path either side accepts, in bytes.
pub const MAX_PATH: usize = 4096;

/// `FileError.code`, also the API's `code` for the same failures.
pub mod code {
    pub const INVALID: &str = "invalid";
    pub const NOT_FOUND: &str = "not_found";
    pub const EXISTS: &str = "exists";
    pub const PERMISSION_DENIED: &str = "permission_denied";
    pub const NOT_TEXT: &str = "not_text";
    pub const TOO_LARGE: &str = "too_large";
    pub const CROSS_DEVICE: &str = "cross_device";
    pub const NOT_A_FILE: &str = "not_a_file";
    pub const NOT_A_FOLDER: &str = "not_a_folder";
    pub const NOT_EMPTY: &str = "not_empty";
    pub const CANCELLED: &str = "cancelled";
    pub const FAILED: &str = "failed";
}

/// How the server's paths are written: `FileRoots.system`, and the
/// server's `os` on the central server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    Linux,
    Windows,
}

impl System {
    /// "linux" or "windows".
    pub fn name(self) -> &'static str {
        match self {
            System::Linux => "linux",
            System::Windows => "windows",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "linux" => Some(System::Linux),
            "windows" => Some(System::Windows),
            _ => None,
        }
    }

    /// The system this binary runs on.
    pub fn current() -> Self {
        if cfg!(windows) {
            System::Windows
        } else {
            System::Linux
        }
    }

    fn separator(self) -> char {
        match self {
            System::Linux => '/',
            System::Windows => '\\',
        }
    }

    /// Length of the root part: `/`, or `C:\`.
    fn root_len(self) -> usize {
        match self {
            System::Linux => 1,
            System::Windows => 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    #[error("the path is empty")]
    Empty,
    #[error("the path is longer than {MAX_PATH} bytes")]
    TooLong,
    #[error("the path must start at the root, as /etc or C:\\")]
    NotAbsolute,
    #[error("the path holds a character that cannot be in a name")]
    BadCharacter,
    #[error("the path holds an empty part, a . or a ..: write it without them")]
    NotPlain,
}

/// Checks that `path` is an absolute path written one way only: from the
/// root, without empty, `.` or `..` parts, without a trailing separator
/// except for the root itself. On Windows, a drive letter path only: no
/// `\\server\share` nor device path (`\\?\`, `\\.\`), no `/`, and no `:`
/// past the drive, which would name an alternate data stream.
pub fn check_path(path: &str, system: System) -> Result<(), PathError> {
    if path.is_empty() {
        return Err(PathError::Empty);
    }
    if path.len() > MAX_PATH {
        return Err(PathError::TooLong);
    }
    if path.chars().any(char::is_control) {
        return Err(PathError::BadCharacter);
    }
    match system {
        System::Linux => {
            if !path.starts_with('/') {
                return Err(PathError::NotAbsolute);
            }
        }
        System::Windows => {
            let bytes = path.as_bytes();
            let drive = bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && bytes[2] == b'\\';
            if !drive {
                return Err(PathError::NotAbsolute);
            }
            if path[2..]
                .chars()
                .any(|c| matches!(c, '/' | ':' | '<' | '>' | '"' | '|' | '?' | '*'))
            {
                return Err(PathError::BadCharacter);
            }
        }
    }
    let rest = &path[system.root_len()..];
    if rest.is_empty() {
        return Ok(());
    }
    if rest
        .split(system.separator())
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(PathError::NotPlain);
    }
    Ok(())
}

/// Checks a name typed for a new file or folder: one part, nothing a
/// path check would refuse in it.
pub fn check_name(name: &str, system: System) -> Result<(), PathError> {
    if name.is_empty() {
        return Err(PathError::Empty);
    }
    if name.contains('/') || name.contains(system.separator()) || name == "." || name == ".." {
        return Err(PathError::NotPlain);
    }
    check_path(&join(root(system), name, system), system)
}

/// `/`, or `C:\` for paths of the drive C (any drive works with [`join`]).
fn root(system: System) -> &'static str {
    match system {
        System::Linux => "/",
        System::Windows => "C:\\",
    }
}

/// The folder holding a checked `path`; `None` for a root.
pub fn parent(path: &str, system: System) -> Option<&str> {
    let root = system.root_len();
    if path.len() <= root {
        return None;
    }
    let cut = path.rfind(system.separator())?;
    Some(if cut < root {
        &path[..root]
    } else {
        &path[..cut]
    })
}

/// The last part of a checked `path`; empty for a root.
pub fn file_name(path: &str, system: System) -> &str {
    match parent(path, system) {
        None => "",
        Some(_) => path.rsplit(system.separator()).next().unwrap_or_default(),
    }
}

/// `name` inside the folder `dir`.
pub fn join(dir: &str, name: &str, system: System) -> String {
    if dir.ends_with(system.separator()) {
        format!("{dir}{name}")
    } else {
        format!("{dir}{}{name}", system.separator())
    }
}

#[cfg(test)]
mod tests {
    use super::System::{Linux, Windows};
    use super::*;

    #[test]
    fn linux_paths_are_absolute_and_plain() {
        for ok in ["/", "/etc", "/etc/nginx/nginx.conf", "/var/log/a b", "/é"] {
            assert_eq!(check_path(ok, Linux), Ok(()), "{ok}");
        }
        assert_eq!(check_path("", Linux), Err(PathError::Empty));
        assert_eq!(check_path("etc", Linux), Err(PathError::NotAbsolute));
        for plain in ["/etc/", "//etc", "/etc/../root", "/etc/./x", "/a//b"] {
            assert_eq!(
                check_path(plain, Linux),
                Err(PathError::NotPlain),
                "{plain}"
            );
        }
        assert_eq!(check_path("/etc/\0x", Linux), Err(PathError::BadCharacter));
        assert_eq!(check_path("/a\nb", Linux), Err(PathError::BadCharacter));
        let long = format!("/{}", "a".repeat(MAX_PATH));
        assert_eq!(check_path(&long, Linux), Err(PathError::TooLong));
    }

    #[test]
    fn windows_paths_are_drive_letter_paths_only() {
        for ok in ["C:\\", "C:\\Windows", "d:\\Data\\report 1.txt"] {
            assert_eq!(check_path(ok, Windows), Ok(()), "{ok}");
        }
        for not_absolute in [
            "\\\\server\\share\\x",
            "\\\\?\\C:\\x",
            "\\\\.\\PhysicalDrive0",
            "C:",
            "C:x",
            "/etc",
            "1:\\x",
        ] {
            assert_eq!(
                check_path(not_absolute, Windows),
                Err(PathError::NotAbsolute),
                "{not_absolute}"
            );
        }
        for bad in ["C:\\a/b", "C:\\file.txt:stream", "C:\\a?", "C:\\a*"] {
            assert_eq!(
                check_path(bad, Windows),
                Err(PathError::BadCharacter),
                "{bad}"
            );
        }
        for plain in ["C:\\Windows\\", "C:\\a\\..\\b", "C:\\a\\\\b"] {
            assert_eq!(
                check_path(plain, Windows),
                Err(PathError::NotPlain),
                "{plain}"
            );
        }
    }

    #[test]
    fn names_are_one_part() {
        assert_eq!(check_name("nginx.conf", Linux), Ok(()));
        assert_eq!(check_name("a/b", Linux), Err(PathError::NotPlain));
        assert_eq!(check_name("..", Linux), Err(PathError::NotPlain));
        assert_eq!(check_name("", Linux), Err(PathError::Empty));
        assert_eq!(check_name("a\\b", Windows), Err(PathError::NotPlain));
        assert_eq!(check_name("a/b", Windows), Err(PathError::NotPlain));
        assert_eq!(check_name("a:b", Windows), Err(PathError::BadCharacter));
    }

    #[test]
    fn parents_names_and_joins() {
        assert_eq!(parent("/", Linux), None);
        assert_eq!(parent("/etc", Linux), Some("/"));
        assert_eq!(parent("/etc/hosts", Linux), Some("/etc"));
        assert_eq!(parent("C:\\", Windows), None);
        assert_eq!(parent("C:\\Windows", Windows), Some("C:\\"));
        assert_eq!(parent("C:\\Windows\\win.ini", Windows), Some("C:\\Windows"));
        assert_eq!(file_name("/etc/hosts", Linux), "hosts");
        assert_eq!(file_name("/", Linux), "");
        assert_eq!(file_name("C:\\Windows", Windows), "Windows");
        assert_eq!(join("/", "etc", Linux), "/etc");
        assert_eq!(join("/etc", "hosts", Linux), "/etc/hosts");
        assert_eq!(join("C:\\", "Windows", Windows), "C:\\Windows");
        assert_eq!(
            join("C:\\Windows", "win.ini", Windows),
            "C:\\Windows\\win.ini"
        );
    }
}
