//! dnf: one `.repo` file per repository, keys under `/etc/pki/rpm-gpg/`.
//! Repository IDs get a `monitorflow-` prefix, so they never clash with
//! the disabled originals (dnf refuses a repeated ID) and the post-check
//! can select them.
//! `replace` disables the repositories at the addresses the mirrors stand
//! in for, in place rather than moving their files: a missing
//! `%config(noreplace)` file is recreated by rpm when its package is
//! updated, a modified one is kept. Other repositories, third-party ones
//! included, stay as they are (ADR-0228).

use std::path::{Path, PathBuf};

use super::replaces::Replaces;
use super::{list_dir, Error, File, Spec, FILE_MODE, HEADER};

pub(super) const REPOS: &str = "/etc/yum.repos.d";
pub(super) const KEYS: &str = "/etc/pki/rpm-gpg";

pub(super) fn key_path(name: &str) -> PathBuf {
    Path::new(KEYS).join(format!("RPM-GPG-KEY-monitorflow-{name}"))
}

/// MonitorFlow's files: the keys, then a `.repo` file per repository.
pub(super) fn files(spec: &Spec) -> Vec<File> {
    let mut files = spec.key_files(key_path);
    files.extend(spec.direct.iter().flat_map(|repo| repo.dnf_files()));
    let gpgkey = spec
        .keys
        .iter()
        .map(|(name, _)| format!("file://{}", key_path(name).display()))
        .collect::<Vec<_>>()
        .join(" ");
    for repo in &spec.dnf {
        let id = format!("monitorflow-{}", repo.repo_id);
        let name = if repo.name.is_empty() {
            &id
        } else {
            &repo.name
        };
        let mut text = format!(
            "{HEADER}\n[{}]\nname={name}\nbaseurl={}/dnf/{}/{}/\nenabled=1\ngpgcheck={}\n",
            id,
            spec.base,
            repo.mirror,
            repo.snapshot,
            u8::from(repo.gpgcheck.unwrap_or(true)),
        );
        if !gpgkey.is_empty() {
            text.push_str(&format!("gpgkey={gpgkey}\n"));
        }
        let path = Path::new(REPOS).join(format!("{id}.repo"));
        files.push(File {
            path,
            content: text.into_bytes(),
            mode: FILE_MODE,
        });
    }
    files
}

/// The files dnf reads repositories from, which `replace` disables.
pub(super) fn others(root: &Path) -> Result<Vec<PathBuf>, Error> {
    list_dir(root, REPOS, &["repo"])
}

/// `content` with the repositories at `replaces` disabled, every one when
/// `replaces` is empty: each such section's `enabled` lines dropped and
/// `enabled=0` added after its header. A section is at `replaces` when
/// one of its `baseurl`, `mirrorlist` or `metalink` URLs is. Disabling
/// twice gives the same result.
pub(super) fn disable(content: &[u8], replaces: &Replaces) -> Vec<u8> {
    let text = String::from_utf8_lossy(content);
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let headers: Vec<usize> = (0..lines.len()).filter(|&i| header(lines[i])).collect();
    let mut out = String::with_capacity(text.len() + 64);
    // Before the first section, as in a disabled one when all of them are.
    let mut off = replaces.is_empty();
    for (i, line) in lines.iter().enumerate() {
        if let Ok(n) = headers.binary_search(&i) {
            let end = headers.get(n + 1).copied().unwrap_or(lines.len());
            off = replaces.is_empty() || urls(&lines[i + 1..end]).any(|u| replaces.matches(u));
            out.push_str(line);
            if off {
                if !line.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str("enabled=0\n");
            }
            continue;
        }
        let key = line.trim().split_once('=').map(|(key, _)| key.trim());
        if !(off && key == Some("enabled")) {
            out.push_str(line);
        }
    }
    if out == text {
        content.to_vec()
    } else {
        out.into_bytes()
    }
}

fn header(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with('[') && trimmed.ends_with(']')
}

/// The `baseurl`, `mirrorlist` and `metalink` URLs of a section's lines,
/// with the continuation lines of a list.
fn urls<'a>(lines: &[&'a str]) -> impl Iterator<Item = &'a str> {
    let mut urls = Vec::new();
    let mut listing = false;
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(['#', ';']) {
            continue;
        }
        let continued = line.starts_with([' ', '\t']) || !trimmed.contains('=');
        let values = if continued {
            if !listing {
                continue;
            }
            trimmed
        } else {
            let (key, value) = trimmed.split_once('=').unwrap_or_default();
            listing = matches!(key.trim(), "baseurl" | "mirrorlist" | "metalink");
            if !listing {
                continue;
            }
            value
        };
        urls.extend(values.split([' ', '\t', ',']).filter(|u| !u.is_empty()));
    }
    urls.into_iter()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disables_every_section_once() {
        let all = Replaces::default();
        let repo =
            "# comment\n[baseos]\nname=BaseOS\nenabled = 1\ngpgcheck=1\n\n[extras]\nname=Extras\n";
        let disabled = disable(repo.as_bytes(), &all);
        assert_eq!(
            String::from_utf8(disabled.clone()).unwrap(),
            "# comment\n[baseos]\nenabled=0\nname=BaseOS\ngpgcheck=1\n\n[extras]\nenabled=0\nname=Extras\n"
        );
        assert_eq!(disable(&disabled, &all), disabled);
        assert_eq!(disable(b"[last]", &all), b"[last]\nenabled=0\n");
    }

    #[test]
    fn disables_only_the_sections_at_the_addresses() {
        let rocky = Replaces::parse(&[
            "https://mirrors.rockylinux.org/mirrorlist".to_owned(),
            "https://dl.rockylinux.org/pub/rocky".to_owned(),
        ])
        .unwrap();
        let repo = "[baseos]\n\
                    mirrorlist=https://mirrors.rockylinux.org/mirrorlist?arch=$basearch&repo=BaseOS-$releasever\n\
                    #baseurl=http://dl.rockylinux.org/$contentdir/$releasever/BaseOS/$basearch/os/\n\
                    enabled=1\n\
                    \n\
                    [docker-ce-stable]\n\
                    baseurl=https://download.docker.com/linux/rhel/$releasever/$basearch/stable\n\
                    enabled=1\n\
                    \n\
                    [local]\n\
                    baseurl=http://cache.example/rocky\n  \
                    http://dl.rockylinux.org/pub/rocky/9/AppStream/x86_64/os/\n";
        let expected = "[baseos]\nenabled=0\n\
                        mirrorlist=https://mirrors.rockylinux.org/mirrorlist?arch=$basearch&repo=BaseOS-$releasever\n\
                        #baseurl=http://dl.rockylinux.org/$contentdir/$releasever/BaseOS/$basearch/os/\n\
                        \n\
                        [docker-ce-stable]\n\
                        baseurl=https://download.docker.com/linux/rhel/$releasever/$basearch/stable\n\
                        enabled=1\n\
                        \n\
                        [local]\nenabled=0\n\
                        baseurl=http://cache.example/rocky\n  \
                        http://dl.rockylinux.org/pub/rocky/9/AppStream/x86_64/os/\n";
        let disabled = disable(repo.as_bytes(), &rocky);
        assert_eq!(String::from_utf8(disabled.clone()).unwrap(), expected);
        assert_eq!(disable(&disabled, &rocky), disabled);
        let epel = b"[epel]\nmetalink=https://mirrors.fedoraproject.org/metalink?repo=epel-9\n\xff";
        assert_eq!(disable(epel, &rocky), epel);
    }
}
