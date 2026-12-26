//! Points the host's package manager at its MonitorFlow mirror and undoes
//! it (ADR-0032, architecture §7).
//!
//! [`apply`] checks the whole spec first, signing key fingerprints
//! included, then records every file it will change in the active backup
//! before touching any of them. In `replace` mode it switches off only the
//! host's entries at the addresses the spec `replaces` (ADR-0228), or
//! every other source when the spec names none. A failure midway, or of the
//! [`PostCheck`] after the change, puts the host back as it was before:
//! the originals, or what an earlier spec had set up. Applying the same
//! spec again changes nothing. [`revert`] restores the originals
//! byte for byte, with their modes and owners, and removes MonitorFlow's
//! files.
//!
//! Everything happens under `root`, `/` on a host, so tests use a
//! temporary directory. Writing under `/etc` needs root: the agent runs
//! this through `sudo` and its `sources` subcommand.

mod apt;
mod backup;
mod check;
mod direct;
mod dnf;
mod key;
mod replaces;
mod saved;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use monitorflow_common::proto::v1::configure_sources::{
    AptRepository, DnfRepository, Family as ProtoFamily, Mode as ProtoMode,
};
use monitorflow_common::proto::v1::ConfigureSources;
use serde::{Deserialize, Serialize};

use backup::{disk_path, io_error, read_regular, Action, Backup};
pub use check::SystemCheck;
pub use direct::NOTE as DIRECT_NOTE;
use replaces::Replaces;
use saved::Saved;

/// First lines of every file MonitorFlow writes.
const HEADER: &str = "# Managed by MonitorFlow (ADR-0032). Changes are overwritten;\n\
                      # `monitorflow-agent sources revert` restores the previous sources.\n";
/// Mode of MonitorFlow's files, but those holding a login, and
/// directories.
const FILE_MODE: u32 = 0o644;
const DIR_MODE: u32 = 0o755;
const MAX_TOKEN: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Family {
    Apt,
    Dnf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Replace,
    Add,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid sources spec: {0}")]
    Invalid(String),
    #[error("signing key `{name}` refused: {reason}")]
    Key { name: String, reason: String },
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{}: {reason}", path.display())]
    Unsupported { path: PathBuf, reason: String },
    #[error("backup {}: {reason}", path.display())]
    Backup { path: PathBuf, reason: String },
    #[error("post-check failed, sources reverted: {0}")]
    PostCheck(String),
    #[error("{cause}; reverting failed too: {rollback}")]
    RollbackFailed {
        cause: Box<Error>,
        rollback: Box<Error>,
    },
}

/// What `apply` or `revert` did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Paths changed on the host, as the package manager sees them.
    pub changed: Vec<PathBuf>,
    /// The backup directory on disk; none when nothing was ever applied.
    pub backup: Option<PathBuf>,
}

/// Checks the package manager works with the new sources, like
/// `apt-get update`. A failure undoes the change.
pub trait PostCheck {
    fn check(&self, family: Family) -> Result<(), String>;

    /// Whether the package manager still reads all its sources, the
    /// host's own included, after a direct repository joined them: apt
    /// stops at the same repository given twice with two keys.
    fn check_together(&self, _family: Family) -> Result<(), String> {
        Ok(())
    }
}

/// The checked spec.
struct Spec {
    family: Family,
    mode: Mode,
    /// Without the trailing slash.
    base: String,
    apt: Vec<AptRepository>,
    dnf: Vec<DnfRepository>,
    keys: Vec<(String, key::PublicKey)>,
    direct: Vec<direct::Direct>,
    /// In `replace` mode, the addresses whose entries are switched off;
    /// empty for every other source.
    replaces: Replaces,
}

/// A file MonitorFlow writes.
struct File {
    path: PathBuf,
    content: Vec<u8>,
    mode: u32,
}

/// One change to the host, recorded in the backup before it runs.
enum Step {
    Mkdir(PathBuf),
    Write(File),
    /// Set aside: the copy in the backup is the only one left.
    Remove(PathBuf),
    /// An original rewritten, keeping its mode and owner.
    Rewrite(PathBuf, Vec<u8>),
}

/// Points the package manager at the mirror of `spec`.
pub fn apply(
    spec: &ConfigureSources,
    root: &Path,
    checker: &dyn PostCheck,
) -> Result<Outcome, Error> {
    let spec = Spec::check(spec)?;
    let _lock = backup::lock(root)?;
    let new = || Backup::new(root, spec.family, spec.mode, &spec.replaces.given);
    let Some(active) = Backup::active(root)? else {
        let mut backup = new();
        return attempt(&spec, root, checker, &mut backup, None, Vec::new());
    };
    let mut saved = Saved::of(root, &active)?;
    if active.is_for(spec.family, spec.mode, &spec.replaces.given) {
        let mut backup = active;
        return attempt(
            &spec,
            root,
            checker,
            &mut backup,
            Some(&mut saved),
            Vec::new(),
        );
    }
    // Another family, mode or set of addresses starts again from the
    // originals: a host whose sources were all set aside gets its
    // third-party ones back (ADR-0228).
    let changed = active.restore()?;
    let mut backup = new();
    attempt(&spec, root, checker, &mut backup, Some(&mut saved), changed)
}

/// Applies `spec` and checks it. A failure puts back what `saved` holds,
/// or the originals when nothing was applied before.
fn attempt(
    spec: &Spec,
    root: &Path,
    checker: &dyn PostCheck,
    backup: &mut Backup,
    mut saved: Option<&mut Saved>,
    mut changed: Vec<PathBuf>,
) -> Result<Outcome, Error> {
    let result = (|| {
        let steps = plan(spec, root, backup)?;
        if steps.is_empty() {
            return Ok(steps);
        }
        if let Some(saved) = saved.as_deref_mut() {
            saved.add(root, steps.iter().map(Step::path))?;
        }
        backup.save()?;
        steps.iter().try_for_each(|step| run(root, step))?;
        checker
            .check(spec.family)
            .and_then(|()| match spec.direct.is_empty() {
                true => Ok(()),
                false => checker.check_together(spec.family),
            })
            .map_err(|reason| Error::PostCheck(spec.redact(reason)))?;
        Ok(steps)
    })();
    let steps = match result {
        Ok(steps) => steps,
        Err(cause) => {
            let undone = match saved {
                Some(saved) => saved.put_back(root, backup),
                None => backup.restore().map(drop),
            };
            return Err(match undone {
                Ok(()) => cause,
                Err(rollback) => Error::RollbackFailed {
                    cause: Box::new(cause),
                    rollback: Box::new(rollback),
                },
            });
        }
    };
    if !steps.is_empty() {
        tracing::info!(changed = steps.len(), "package sources applied");
    }
    changed.extend(steps.iter().map(|step| step.path().to_owned()));
    Ok(Outcome {
        changed,
        backup: backup.dir(),
    })
}

/// Rewrites the saved originals of the active backup with `rewrite`, so
/// that a later revert restores sources of the release a major upgrade
/// moved the host to (ADR-0182). Nothing when no backup is active.
pub fn rewrite_originals(
    root: &Path,
    rewrite: impl Fn(&Path, &str) -> Option<String>,
) -> Result<Vec<PathBuf>, Error> {
    let _lock = backup::lock(root)?;
    match Backup::active(root)? {
        Some(mut active) => active.rewrite_copies(rewrite),
        None => Ok(Vec::new()),
    }
}

/// Restores the sources `apply` changed. Nothing to revert is a success.
pub fn revert(root: &Path) -> Result<Outcome, Error> {
    let _lock = backup::lock(root)?;
    let Some(active) = Backup::active(root)? else {
        return Ok(Outcome::default());
    };
    let changed = active.restore()?;
    tracing::info!(changed = changed.len(), "package sources reverted");
    Ok(Outcome {
        changed,
        backup: active.dir(),
    })
}

/// The steps from the host's current state to `spec`'s, recording in
/// `backup` the paths they change that it has not seen yet.
fn plan(spec: &Spec, root: &Path, backup: &mut Backup) -> Result<Vec<Step>, Error> {
    let (files, mut dirs, others, logins) = match spec.family {
        Family::Apt => (
            apt::files(spec),
            vec![apt::PARTS, apt::KEYRINGS],
            apt::others(root)?,
            direct::APT_AUTH,
        ),
        Family::Dnf => (
            dnf::files(spec),
            vec![dnf::REPOS, dnf::KEYS],
            dnf::others(root)?,
            direct::DNF_VARS,
        ),
    };
    if spec.direct.iter().any(|repo| repo.has_login()) {
        dirs.push(logins);
    }
    let mut steps = Vec::new();
    for dir in dirs {
        // Outermost first, so revert removes them innermost first.
        let missing: Vec<_> = Path::new(dir)
            .ancestors()
            .take_while(|dir| !disk_path(root, dir).exists())
            .collect();
        for dir in missing.into_iter().rev() {
            backup.record_created(dir, Action::CreatedDir);
            steps.push(Step::Mkdir(dir.to_owned()));
        }
    }
    let wanted: BTreeSet<PathBuf> = files.iter().map(|file| file.path.clone()).collect();
    // MonitorFlow files an earlier spec had and this one has not; an
    // original under one stays in the backup.
    let stale: Vec<PathBuf> = backup
        .own_files()
        .filter(|path| !wanted.contains(*path) && disk_path(root, path).exists())
        .map(Path::to_owned)
        .collect();
    for file in files {
        let path = &file.path;
        match read_regular(&disk_path(root, path))? {
            Some((current, meta))
                if current == file.content && meta.mode() & 0o7777 == file.mode =>
            {
                continue
            }
            Some(_) if backup.entry(path).is_none() => {
                backup.record_original(path, Action::Overwritten)?
            }
            None if backup.entry(path).is_none() => backup.record_created(path, Action::Created),
            _ => {}
        }
        steps.push(Step::Write(file));
    }
    let own: BTreeSet<PathBuf> = wanted.into_iter().chain(stale.iter().cloned()).collect();
    steps.extend(stale.into_iter().map(Step::Remove));
    if spec.mode == Mode::Add {
        return Ok(steps);
    }
    for path in others.into_iter().filter(|path| !own.contains(path)) {
        let Some((current, _)) = read_regular(&disk_path(root, &path))? else {
            continue;
        };
        let disabled = match spec.family {
            Family::Apt if spec.replaces.is_empty() => None,
            Family::Apt => Some(apt::disable(&path, &current, &spec.replaces)),
            Family::Dnf => Some(dnf::disable(&current, &spec.replaces)),
        };
        let (step, action) = match disabled {
            None => (Step::Remove(path.clone()), Action::Moved),
            Some(disabled) if disabled == current => continue,
            Some(disabled) => (Step::Rewrite(path.clone(), disabled), Action::Disabled),
        };
        match backup
            .entry(&path)
            .and_then(|entry| entry.original.as_ref())
        {
            None => backup.record_original(&path, action)?,
            // Set aside before, then changed by someone: its new content
            // has no copy, so it is not touched.
            Some(original) if original.sha256 != backup::sha256(&current) => {
                return Err(Error::Unsupported {
                    path,
                    reason: "changed since MonitorFlow set it aside; revert first".into(),
                })
            }
            Some(_) => {}
        }
        steps.push(step);
    }
    Ok(steps)
}

fn run(root: &Path, step: &Step) -> Result<(), Error> {
    let disk = disk_path(root, step.path());
    #[cfg(test)]
    tests::before_change(root).map_err(io_error(&disk))?;
    match step {
        Step::Mkdir(_) => {
            std::fs::create_dir_all(&disk).map_err(io_error(&disk))?;
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&disk, std::fs::Permissions::from_mode(DIR_MODE))
                .map_err(io_error(&disk))
        }
        Step::Write(file) => backup::write_atomic(&disk, &file.content, file.mode, None),
        Step::Remove(_) => backup::remove_file(&disk).map(drop),
        Step::Rewrite(_, content) => {
            let meta = std::fs::metadata(&disk).map_err(io_error(&disk))?;
            let owner = Some((meta.uid(), meta.gid()));
            backup::write_atomic(&disk, content, meta.mode() & 0o7777, owner)
        }
    }
}

impl Step {
    fn path(&self) -> &Path {
        match self {
            Self::Mkdir(path) | Self::Remove(path) | Self::Rewrite(path, _) => path,
            Self::Write(file) => &file.path,
        }
    }
}

/// Regular files of `dir` with one of `extensions`, sorted.
fn list_dir(root: &Path, dir: &str, extensions: &[&str]) -> Result<Vec<PathBuf>, Error> {
    let disk = disk_path(root, Path::new(dir));
    let entries = match std::fs::read_dir(&disk) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(Error::Io {
                path: disk,
                source: error,
            })
        }
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io_error(&disk))?;
        let path = Path::new(dir).join(entry.file_name());
        let wanted = path
            .extension()
            .is_some_and(|ext| extensions.iter().any(|e| ext == *e));
        // Directories are skipped; `read_regular` refuses other types.
        if wanted && !entry.file_type().map_err(io_error(&disk))?.is_dir() {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

impl Spec {
    fn check(spec: &ConfigureSources) -> Result<Self, Error> {
        let invalid = |message: String| Err(Error::Invalid(message));
        let family = match spec.family() {
            ProtoFamily::Apt => Family::Apt,
            ProtoFamily::Dnf => Family::Dnf,
            ProtoFamily::Unspecified => return invalid("family is required".into()),
        };
        let mode = match spec.mode() {
            ProtoMode::Replace => Mode::Replace,
            ProtoMode::Add => Mode::Add,
            ProtoMode::Unspecified => return invalid("mode is required".into()),
        };
        let base = spec.mirror_base_url.trim_end_matches('/');
        let scheme_ok = base.starts_with("https://") || base.starts_with("http://");
        let host = base.split_once("://").map_or("", |(_, rest)| rest);
        let bad_char = |c: char| c.is_whitespace() || c.is_control() || "?#\"'\\".contains(c);
        let (count, other) = match family {
            Family::Apt => (spec.apt.len(), spec.dnf.len()),
            Family::Dnf => (spec.dnf.len(), spec.apt.len()),
        };
        if other != 0 || (count == 0 && spec.direct.is_empty()) {
            return invalid("repositories must be given for the family only".into());
        }
        let bad_base =
            !scheme_ok || host.is_empty() || host.starts_with('/') || base.contains(bad_char);
        // Only mirrors are under it.
        if bad_base && !(count == 0 && base.is_empty()) {
            return invalid(format!("mirror base URL `{base}` is not an http(s) URL"));
        }
        // Without a mirror nothing stands in for the host's own sources.
        if count == 0 && mode == Mode::Replace {
            return invalid("direct repositories alone are added, they replace nothing".into());
        }
        for repo in &spec.apt {
            for (field, value) in [
                ("mirror", &repo.mirror),
                ("snapshot", &repo.snapshot),
                ("suite", &repo.suite),
            ] {
                token(field, value)?;
            }
            if repo.components.is_empty() {
                return invalid(format!("repository {} has no components", repo.mirror));
            }
            for value in repo.components.iter().chain(&repo.architectures) {
                token("component or architecture", value)?;
            }
        }
        let mut ids = BTreeSet::new();
        for repo in &spec.dnf {
            token("mirror", &repo.mirror)?;
            token("snapshot", &repo.snapshot)?;
            token("repo_id", &repo.repo_id)?;
            if !ids.insert(&repo.repo_id) {
                return invalid(format!("repo_id `{}` is repeated", repo.repo_id));
            }
            if repo.name.len() > 200 || repo.name.contains(|c: char| c.is_control()) {
                return invalid(format!("repository name of {} is invalid", repo.repo_id));
            }
        }
        if !spec.apt.is_empty() && spec.keys.is_empty() {
            return invalid("apt repositories need a signing key".into());
        }
        let replaces = match mode {
            Mode::Replace => Replaces::parse(&spec.replaces).map_err(Error::Invalid)?,
            Mode::Add => Replaces::default(),
        };
        let mut keys: Vec<(String, key::PublicKey)> = Vec::new();
        for signing in &spec.keys {
            token("key name", &signing.name)?;
            if keys.iter().any(|(name, _)| *name == signing.name) {
                return invalid(format!("key name `{}` is repeated", signing.name));
            }
            let key = key::verify(&signing.armored, &signing.fingerprint).map_err(|reason| {
                Error::Key {
                    name: signing.name.clone(),
                    reason,
                }
            })?;
            keys.push((signing.name.clone(), key));
        }
        let direct = direct::check(family, &spec.direct)?;
        for (i, repo) in direct.iter().enumerate() {
            let taken = direct[..i].iter().any(|other| other.slug == repo.slug)
                || keys.iter().any(|(name, _)| *name == repo.slug)
                || ids.contains(&repo.slug);
            if taken {
                return invalid(format!("repository slug `{}` is repeated", repo.slug));
            }
        }
        Ok(Self {
            family,
            mode,
            base: base.to_owned(),
            apt: spec.apt.clone(),
            dnf: spec.dnf.clone(),
            keys,
            direct,
            replaces,
        })
    }

    /// The keys mirrors are signed with, at `path` of their names.
    fn key_files(&self, path: impl Fn(&str) -> PathBuf) -> Vec<File> {
        self.keys
            .iter()
            .map(|(name, key)| File {
                path: path(name),
                content: key.armored.clone().into_bytes(),
                mode: FILE_MODE,
            })
            .collect()
    }

    /// `text` without the passwords of the spec.
    fn redact(&self, text: String) -> String {
        self.direct
            .iter()
            .fold(text, |text, repo| repo.redact(text))
    }
}

/// A value used in a path, a URL or a field: letters, digits and
/// `._+~-`, not starting with a punctuation character.
fn token(field: &str, value: &str) -> Result<(), Error> {
    let starts_ok = value.starts_with(|c: char| c.is_ascii_alphanumeric());
    let chars_ok = value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "._+~-".contains(c));
    if !starts_ok || !chars_ok || value.len() > MAX_TOKEN {
        return Err(Error::Invalid(format!("{field} `{value}` is invalid")));
    }
    Ok(())
}
