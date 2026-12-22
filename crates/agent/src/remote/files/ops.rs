//! What each request of a files session does on the host (ADR-0198), as
//! the account the worker runs as. Paths are checked again here, whatever
//! the central server checked.

use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::path::Path;
use std::time::UNIX_EPOCH;

use monitorflow_common::proto::v1::{
    FileDone, FileEntry, FileError, FileListing, FilePreview, FileRoot, FileRoots,
};
use monitorflow_common::remote_files::{
    check_path, code, System, MAX_LIST, PREVIEW_BYTES, TEXT_PROBE,
};

pub type Result<T> = std::result::Result<T, FileError>;

pub fn error(code: &str, message: impl Into<String>) -> FileError {
    FileError {
        code: code.to_owned(),
        message: message.into(),
    }
}

/// The error a failed system call gives, with the path it was about.
pub fn io_error(e: &io::Error, path: &str) -> FileError {
    let code = match e.kind() {
        io::ErrorKind::NotFound => code::NOT_FOUND,
        io::ErrorKind::PermissionDenied => code::PERMISSION_DENIED,
        io::ErrorKind::AlreadyExists => code::EXISTS,
        io::ErrorKind::DirectoryNotEmpty => code::NOT_EMPTY,
        io::ErrorKind::NotADirectory => code::NOT_A_FOLDER,
        io::ErrorKind::IsADirectory => code::NOT_A_FILE,
        io::ErrorKind::CrossesDevices => code::CROSS_DEVICE,
        _ => code::FAILED,
    };
    error(code, format!("{path}: {e}"))
}

/// Refuses a path the central server should not have sent.
pub fn checked(path: &str) -> Result<&str> {
    check_path(path, System::current())
        .map_err(|e| error(code::INVALID, format!("{path}: {e}")))?;
    Ok(path)
}

/// The shortcuts: `/`, the account's home, `/etc`, `/var/log` on Linux,
/// the drives that answer on Windows.
pub fn roots() -> FileRoots {
    let account = account::current();
    let mut roots = Vec::new();
    #[cfg(unix)]
    {
        roots.push(root("/", "/"));
        if let Some(home) = account.home.as_deref() {
            if home != "/" && checked(home).is_ok() && Path::new(home).is_dir() {
                roots.push(root("Home", home));
            }
        }
        for path in ["/etc", "/var/log"] {
            if Path::new(path).is_dir() {
                roots.push(root(path, path));
            }
        }
    }
    #[cfg(windows)]
    for letter in b'A'..=b'Z' {
        let path = format!("{}:\\", letter as char);
        if fs::metadata(&path).is_ok_and(|m| m.is_dir()) {
            roots.push(root(&path[..2], &path));
        }
    }
    FileRoots {
        roots,
        account: account.name,
        system: System::current().name().to_owned(),
    }
}

fn root(label: &str, path: &str) -> FileRoot {
    FileRoot {
        label: label.to_owned(),
        path: path.to_owned(),
    }
}

/// A folder's entries, folders first then by name, at most [`MAX_LIST`].
pub fn list(path: &str) -> Result<FileListing> {
    let path = checked(path)?;
    let read = fs::read_dir(path).map_err(|e| io_error(&e, path))?;
    let names = account::Names::load();
    let mut entries = Vec::new();
    let mut total = 0u64;
    for item in read {
        let Ok(item) = item else { continue };
        total += 1;
        if entries.len() >= MAX_LIST {
            continue;
        }
        let os_name = item.file_name();
        let (name, name_unreadable) = match os_name.to_str() {
            Some(name) => (name.to_owned(), false),
            None => (os_name.to_string_lossy().into_owned(), true),
        };
        let full = item.path();
        let mut entry = FileEntry {
            name,
            name_unreadable,
            ..FileEntry::default()
        };
        if let Ok(meta) = fs::symlink_metadata(&full) {
            describe(&mut entry, &meta, &names);
            if meta.file_type().is_symlink() {
                entry.link_target = fs::read_link(&full)
                    .map(|t| t.to_string_lossy().into_owned())
                    .unwrap_or_default();
                entry.target_kind = fs::metadata(&full)
                    .map(|m| kind(&m).to_owned())
                    .unwrap_or_default();
            }
        } else {
            entry.kind = "other".to_owned();
        }
        entries.push(entry);
    }
    entries.sort_by(|a, b| {
        let folder = |e: &FileEntry| !(e.kind == "folder" || e.target_kind == "folder");
        folder(a)
            .cmp(&folder(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(FileListing {
        path: path.to_owned(),
        truncated: total > entries.len() as u64,
        entries,
        total,
    })
}

fn kind(meta: &Metadata) -> &'static str {
    let t = meta.file_type();
    if t.is_symlink() {
        "link"
    } else if t.is_dir() {
        "folder"
    } else if t.is_file() {
        "file"
    } else {
        "other"
    }
}

fn describe(entry: &mut FileEntry, meta: &Metadata, names: &account::Names) {
    entry.kind = kind(meta).to_owned();
    entry.size = if meta.is_file() { meta.len() } else { 0 };
    entry.modified_ms = modified_ms(meta);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        entry.rights = rights(meta.mode());
        entry.owner = names.user(meta.uid());
        entry.group = names.group(meta.gid());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let _ = names;
        entry.rights = attributes(meta.file_attributes());
    }
}

pub fn modified_ms(meta: &Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// `rwxr-xr-x`, with `s`, `S`, `t` and `T` as `ls` shows them.
#[cfg(unix)]
pub fn rights(mode: u32) -> String {
    let mut out = String::with_capacity(9);
    let special = [0o4000, 0o2000, 0o1000];
    for (i, shift) in [6, 3, 0].into_iter().enumerate() {
        let bits = (mode >> shift) & 0o7;
        out.push(if bits & 4 != 0 { 'r' } else { '-' });
        out.push(if bits & 2 != 0 { 'w' } else { '-' });
        let x = bits & 1 != 0;
        let s = mode & special[i] != 0;
        let mark = if i == 2 { ('t', 'T') } else { ('s', 'S') };
        out.push(match (s, x) {
            (true, true) => mark.0,
            (true, false) => mark.1,
            (false, true) => 'x',
            (false, false) => '-',
        });
    }
    out
}

/// `R`, `H`, `S` for read-only, hidden and system, `-` for each unset.
#[cfg(windows)]
pub fn attributes(attributes: u32) -> String {
    [(0x1, 'R'), (0x2, 'H'), (0x4, 'S')]
        .into_iter()
        .map(|(bit, c)| if attributes & bit != 0 { c } else { '-' })
        .collect()
}

/// The first [`PREVIEW_BYTES`] of a regular file, refused when it looks
/// binary.
pub fn preview(path: &str) -> Result<FilePreview> {
    let path = checked(path)?;
    let (mut file, meta) = open_regular(path)?;
    let mut bytes = Vec::with_capacity(PREVIEW_BYTES.min(meta.len() as usize) + 1);
    (&mut file)
        .take(PREVIEW_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| io_error(&e, path))?;
    let truncated = bytes.len() > PREVIEW_BYTES;
    bytes.truncate(PREVIEW_BYTES);
    if bytes[..bytes.len().min(TEXT_PROBE)].contains(&0) {
        return Err(error(code::NOT_TEXT, format!("{path} is not a text file")));
    }
    Ok(FilePreview {
        text: String::from_utf8_lossy(&bytes).into_owned(),
        size: meta.len().max(bytes.len() as u64),
        truncated,
    })
}

/// Opens a regular file to read, following links; folders, devices and
/// pipes are refused before they are opened, so a pipe cannot hold the
/// worker.
pub fn open_regular(path: &str) -> Result<(File, Metadata)> {
    let meta = fs::metadata(path).map_err(|e| io_error(&e, path))?;
    if !meta.is_file() {
        return Err(error(
            code::NOT_A_FILE,
            format!("{path} is not a regular file"),
        ));
    }
    let file = File::open(path).map_err(|e| io_error(&e, path))?;
    let meta = file.metadata().map_err(|e| io_error(&e, path))?;
    if !meta.is_file() {
        return Err(error(
            code::NOT_A_FILE,
            format!("{path} is not a regular file"),
        ));
    }
    Ok((file, meta))
}

/// Creates one folder; its parent must exist.
pub fn create_folder(path: &str) -> Result<FileDone> {
    let path = checked(path)?;
    fs::create_dir(path).map_err(|e| io_error(&e, path))?;
    Ok(FileDone::default())
}

/// Renames or moves `from` to `to`, replacing only with `overwrite`.
/// Across file systems, a regular file of at most `max_bytes` is copied
/// then removed; a folder is refused.
pub fn rename(from: &str, to: &str, overwrite: bool, max_bytes: u64) -> Result<FileDone> {
    let from = checked(from)?;
    let to = checked(to)?;
    let meta = fs::symlink_metadata(from).map_err(|e| io_error(&e, from))?;
    match rename_once(from, to, overwrite) {
        Ok(()) => Ok(done(&meta)),
        Err(e) if is_cross_device(&e) => {
            if !meta.is_file() {
                return Err(error(
                    code::CROSS_DEVICE,
                    format!("{to} is on another file system; only files move there"),
                ));
            }
            if meta.len() > max_bytes {
                return Err(error(
                    code::TOO_LARGE,
                    format!("{from} is larger than the largest transfer to another file system"),
                ));
            }
            copy_across(from, to, overwrite)?;
            fs::remove_file(from).map_err(|e| io_error(&e, from))?;
            Ok(done(&meta))
        }
        Err(e) => Err(io_error(&e, to)),
    }
}

fn done(meta: &Metadata) -> FileDone {
    FileDone {
        size: if meta.is_file() { meta.len() } else { 0 },
        entries: 1,
    }
}

fn is_cross_device(e: &io::Error) -> bool {
    // ERROR_NOT_SAME_DEVICE on Windows; EXDEV on Linux.
    e.kind() == io::ErrorKind::CrossesDevices || (cfg!(windows) && e.raw_os_error() == Some(17))
}

/// `rename(2)` refusing to replace, on Linux, in one call; elsewhere a
/// check then the rename.
fn rename_once(from: &str, to: &str, overwrite: bool) -> io::Result<()> {
    if overwrite {
        return fs::rename(from, to);
    }
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{renameat_with, RenameFlags, CWD};
        match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
            Ok(()) => return Ok(()),
            // File systems without RENAME_NOREPLACE.
            Err(e) if e == rustix::io::Errno::INVAL || e == rustix::io::Errno::NOSYS => {}
            Err(e) => return Err(e.into()),
        }
    }
    if fs::symlink_metadata(to).is_ok() {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    fs::rename(from, to)
}

/// Copies a file to `to` on another file system: through a temporary
/// file beside it, renamed over `to` once whole.
fn copy_across(from: &str, to: &str, overwrite: bool) -> Result<()> {
    if !overwrite && fs::symlink_metadata(to).is_ok() {
        return Err(error(code::EXISTS, format!("{to} exists")));
    }
    let temp = temporary(to);
    let copied = fs::copy(from, &temp).and_then(|_| fs::rename(&temp, to));
    if let Err(e) = copied {
        let _ = fs::remove_file(&temp);
        return Err(io_error(&e, to));
    }
    Ok(())
}

/// Most bytes of the target's name kept in a temporary one: with the dot
/// and the suffix it stays under the 255 a file name may have, whatever
/// the target's name is.
const MAX_TEMPORARY_NAME: usize = 200;

/// `name` cut to at most `max` bytes, at a character boundary.
pub(super) fn truncated(name: &str, max: usize) -> &str {
    let mut end = name.len().min(max);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    &name[..end]
}

/// `.<name>.mf-upload-<random>` beside `path`, with a long `name` cut so
/// the file can be created.
pub fn temporary(path: &str) -> String {
    let system = System::current();
    let dir = monitorflow_common::remote_files::parent(path, system).unwrap_or(path);
    let name = truncated(
        monitorflow_common::remote_files::file_name(path, system),
        MAX_TEMPORARY_NAME,
    );
    let mut random = [0u8; 6];
    let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut random);
    let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
    monitorflow_common::remote_files::join(dir, &format!(".{name}.mf-upload-{suffix}"), system)
}

/// Deletes a file, a link or an empty folder; a folder with its contents
/// only with `recursive`, without following links.
pub fn delete(path: &str, recursive: bool) -> Result<FileDone> {
    let path = checked(path)?;
    if monitorflow_common::remote_files::parent(path, System::current()).is_none() {
        return Err(error(
            code::INVALID,
            format!("{path} is a root and cannot be deleted"),
        ));
    }
    let meta = fs::symlink_metadata(path).map_err(|e| io_error(&e, path))?;
    if meta.is_dir() {
        if !recursive {
            fs::remove_dir(path).map_err(|e| io_error(&e, path))?;
            return Ok(FileDone {
                size: 0,
                entries: 1,
            });
        }
        let (entries, size) = count(Path::new(path));
        fs::remove_dir_all(path).map_err(|e| io_error(&e, path))?;
        return Ok(FileDone {
            size,
            entries: entries + 1,
        });
    }
    let removed = fs::remove_file(path);
    // A link to a folder is a directory to Windows.
    #[cfg(windows)]
    let removed = removed.or_else(|_| fs::remove_dir(path));
    removed.map_err(|e| io_error(&e, path))?;
    Ok(done(&meta))
}

/// Entries and bytes under a folder, links not followed.
fn count(dir: &Path) -> (u64, u64) {
    let (mut entries, mut bytes) = (0, 0);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(read) = fs::read_dir(&dir) else {
            continue;
        };
        for item in read.flatten() {
            entries += 1;
            let Ok(meta) = fs::symlink_metadata(item.path()) else {
                continue;
            };
            if meta.is_dir() {
                stack.push(item.path());
            } else if meta.is_file() {
                bytes += meta.len();
            }
        }
    }
    (entries, bytes)
}

/// The account the worker runs as, and the names of owners.
pub mod account {
    use std::collections::HashMap;

    pub struct Account {
        pub name: String,
        pub home: Option<String>,
    }

    /// Owners' and groups' names from `/etc/passwd` and `/etc/group`;
    /// accounts the system takes from elsewhere show as numbers.
    #[derive(Default)]
    pub struct Names {
        users: HashMap<u32, String>,
        groups: HashMap<u32, String>,
    }

    impl Names {
        #[cfg(unix)]
        pub fn load() -> Self {
            let read = |path| std::fs::read_to_string(path).unwrap_or_default();
            Names {
                users: parse(&read("/etc/passwd"))
                    .map(|f| (f.id, f.name.to_owned()))
                    .collect(),
                groups: parse(&read("/etc/group"))
                    .map(|f| (f.id, f.name.to_owned()))
                    .collect(),
            }
        }

        #[cfg(windows)]
        pub fn load() -> Self {
            Names::default()
        }

        pub fn user(&self, id: u32) -> String {
            self.users
                .get(&id)
                .cloned()
                .unwrap_or_else(|| id.to_string())
        }

        pub fn group(&self, id: u32) -> String {
            self.groups
                .get(&id)
                .cloned()
                .unwrap_or_else(|| id.to_string())
        }
    }

    pub struct Line<'a> {
        pub name: &'a str,
        pub id: u32,
        /// `/etc/passwd` only: the sixth field.
        pub home: Option<&'a str>,
    }

    /// Lines of `/etc/passwd` or `/etc/group`: name, the third field as
    /// the ID, and the home folder when there is one.
    pub fn parse(text: &str) -> impl Iterator<Item = Line<'_>> {
        text.lines().filter_map(|line| {
            let fields: Vec<&str> = line.split(':').collect();
            let id = fields.get(2)?.parse().ok()?;
            Some(Line {
                name: fields.first().filter(|n| !n.is_empty())?,
                id,
                home: fields.get(5).copied().filter(|h| !h.is_empty()),
            })
        })
    }

    #[cfg(unix)]
    pub fn current() -> Account {
        let uid = rustix::process::getuid().as_raw();
        let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
        let found = parse(&passwd).find(|l| l.id == uid).map(|line| Account {
            name: line.name.to_owned(),
            home: line.home.map(str::to_owned),
        });
        match found {
            Some(account) => account,
            None => Account {
                name: uid.to_string(),
                home: std::env::var("HOME").ok(),
            },
        }
    }

    /// Terminals and files run as the agent's virtual account on Windows
    /// (ADR-0190), whose environment names the computer, not the account.
    #[cfg(windows)]
    pub fn current() -> Account {
        Account {
            name: "NT SERVICE\\MonitorFlowAgent".to_owned(),
            home: None,
        }
    }
}
