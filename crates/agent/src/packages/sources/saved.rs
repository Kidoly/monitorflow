//! The host as a change found it when an earlier one is in place: a
//! repository that does not work must not take the mirrors and the other
//! repositories of the server with it, so a failure puts back what this
//! holds rather than the originals. In memory only: after a crash the
//! backup on disk still restores the originals.

use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::backup::{self, disk_path, io_error, read_regular, Backup};
use super::Error;

/// A file's content, mode and owner; `None` when there was none.
type Content = Option<(Vec<u8>, u32, (u32, u32))>;

pub(super) struct Saved {
    /// The backup active then.
    name: Option<String>,
    files: BTreeMap<PathBuf, Content>,
}

impl Saved {
    /// Every file the changes of `active` concern, as it is now.
    pub fn of(root: &Path, active: &Backup) -> Result<Self, Error> {
        let mut saved = Self {
            name: active.name().map(str::to_owned),
            files: BTreeMap::new(),
        };
        saved.add(root, active.paths())?;
        Ok(saved)
    }

    /// `paths` as they are now, but those saved already and directories.
    pub fn add<'a>(
        &mut self,
        root: &Path,
        paths: impl Iterator<Item = &'a Path>,
    ) -> Result<(), Error> {
        for path in paths {
            let disk = disk_path(root, path);
            if self.files.contains_key(path) || disk.is_dir() {
                continue;
            }
            self.files.insert(path.to_owned(), read(&disk)?);
        }
        Ok(())
    }

    /// Puts every file back as it was saved, undoing `failed` first when
    /// it is another backup than the one active then.
    pub fn put_back(&self, root: &Path, failed: &Backup) -> Result<(), Error> {
        if failed.name() != self.name.as_deref() {
            failed.restore()?;
        }
        for (path, content) in &self.files {
            let disk = disk_path(root, path);
            // A directory the change was to create.
            if disk.is_dir() || read(&disk)? == *content {
                continue;
            }
            match content {
                Some((content, mode, owner)) => {
                    let dir = disk.parent().unwrap_or(root);
                    std::fs::create_dir_all(dir).map_err(io_error(dir))?;
                    backup::write_atomic(&disk, content, *mode, Some(*owner))?;
                }
                None => drop(backup::remove_file(&disk)?),
            }
        }
        match &self.name {
            Some(name) => backup::activate(root, name),
            None => Ok(()),
        }
    }
}

fn read(disk: &Path) -> Result<Content, Error> {
    Ok(read_regular(disk)?
        .map(|(content, meta)| (content, meta.mode() & 0o7777, (meta.uid(), meta.gid()))))
}
