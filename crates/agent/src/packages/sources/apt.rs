//! apt: one deb822 file with a stanza per repository, signed by keyrings
//! under `/etc/apt/keyrings/`.
//!
//! `replace` switches off the host's entries at the addresses the mirrors
//! stand in for, one by one, in the files where they are (ADR-0228): a
//! one-line entry is commented out, a deb822 stanza gets `Enabled: no`,
//! each after a comment saying why. Other entries, third-party ones
//! included, stay as they are.

use std::path::{Path, PathBuf};

use super::replaces::Replaces;
use super::{list_dir, Error, File, Spec, FILE_MODE, HEADER};

pub(super) const SOURCES_LIST: &str = "/etc/apt/sources.list";
pub(super) const PARTS: &str = "/etc/apt/sources.list.d";
pub(super) const SOURCES: &str = "/etc/apt/sources.list.d/monitorflow.sources";
pub(super) const KEYRINGS: &str = "/etc/apt/keyrings";

pub(super) fn key_path(name: &str) -> PathBuf {
    Path::new(KEYRINGS).join(format!("monitorflow-{name}.asc"))
}

/// MonitorFlow's files: the keyrings and logins, then the sources file.
pub(super) fn files(spec: &Spec) -> Vec<File> {
    let mut files = spec.key_files(key_path);
    files.extend(spec.direct.iter().flat_map(|repo| repo.apt_files()));
    let signed_by = spec
        .keys
        .iter()
        .map(|(name, _)| key_path(name).display().to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let mut text = HEADER.to_owned();
    for repo in &spec.apt {
        text.push_str(&format!(
            "\nTypes: deb\nURIs: {}/apt/{}/{}/\nSuites: {}\nComponents: {}\n",
            spec.base,
            repo.mirror,
            repo.snapshot,
            repo.suite,
            repo.components.join(" "),
        ));
        if !repo.architectures.is_empty() {
            text.push_str(&format!(
                "Architectures: {}\n",
                repo.architectures.join(" ")
            ));
        }
        text.push_str(&format!("Signed-By: {signed_by}\n"));
    }
    for repo in &spec.direct {
        text.push_str(&repo.stanza());
    }
    files.push(File {
        path: PathBuf::from(SOURCES),
        content: text.into_bytes(),
        mode: FILE_MODE,
    });
    files
}

/// The files apt reads sources from, whose entries `replace` sets aside.
pub(super) fn others(root: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut paths = vec![PathBuf::from(SOURCES_LIST)];
    paths.extend(list_dir(root, PARTS, &["list", "sources"])?);
    Ok(paths)
}

/// The comment above every entry MonitorFlow switches off.
pub(super) const NOTE: &str = "# Disabled by MonitorFlow, which serves it from its mirror:";

/// `content` of the source file `path` with its enabled entries at
/// `replaces` switched off; as it was when there are none. Switching off
/// twice gives the same result.
pub(super) fn disable(path: &Path, content: &[u8], replaces: &Replaces) -> Vec<u8> {
    let text = String::from_utf8_lossy(content);
    let deb822 = path.extension().is_some_and(|ext| ext == "sources");
    let disabled = if deb822 {
        disable_deb822(&text, replaces)
    } else {
        disable_classic(&text, replaces)
    };
    if disabled == text {
        content.to_vec()
    } else {
        disabled.into_bytes()
    }
}

/// One-line format: `deb [options] uri suite components…`.
fn disable_classic(text: &str, replaces: &Replaces) -> String {
    let mut out = String::with_capacity(text.len() + 128);
    for line in text.split_inclusive('\n') {
        if classic_uri(line).is_some_and(|uri| replaces.matches(uri)) {
            out.push_str(NOTE);
            out.push_str("\n# ");
        }
        out.push_str(line);
    }
    out
}

/// The URI of an enabled one-line entry.
fn classic_uri(line: &str) -> Option<&str> {
    let (kind, rest) = line.trim_start().split_once(char::is_whitespace)?;
    if !matches!(kind, "deb" | "deb-src") {
        return None;
    }
    let mut rest = rest.trim_start();
    if let Some(inner) = rest.strip_prefix('[') {
        rest = inner[inner.find(']')? + 1..].trim_start();
    }
    rest.split_whitespace().next()
}

/// deb822 format: stanzas of `Field: value` separated by blank lines.
fn disable_deb822(text: &str, replaces: &Replaces) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = String::with_capacity(text.len() + 128);
    let mut start = 0;
    while start < lines.len() {
        let mut end = start;
        while end < lines.len() && !lines[end].trim().is_empty() {
            end += 1;
        }
        stanza(&lines[start..end], replaces, &mut out);
        // The blank lines between stanzas, as they were.
        while end < lines.len() && lines[end].trim().is_empty() {
            out.push_str(lines[end]);
            end += 1;
        }
        start = end;
    }
    out
}

fn stanza(lines: &[&str], replaces: &Replaces, out: &mut String) {
    // Field name, its lines (with continuations) and value.
    let mut fields: Vec<(String, usize, usize, String)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let body = line.trim_end_matches(['\r', '\n']);
        if body.starts_with('#') {
            continue;
        }
        if body.starts_with([' ', '\t']) {
            if let Some((_, _, last, value)) = fields.last_mut() {
                *last = i;
                value.push(' ');
                value.push_str(body.trim());
            }
        } else if let Some((name, value)) = body.split_once(':') {
            fields.push((
                name.trim().to_ascii_lowercase(),
                i,
                i,
                value.trim().to_owned(),
            ));
        }
    }
    let field = |name: &str| fields.iter().find(|f| f.0 == name);
    let off = field("enabled")
        .is_some_and(|f| matches!(f.3.to_ascii_lowercase().as_str(), "no" | "false" | "0"));
    // A stanza naming one address of the distribution is the
    // distribution's: third-party repositories never share one with it.
    let matched =
        field("uris").is_some_and(|f| f.3.split_whitespace().any(|uri| replaces.matches(uri)));
    if off || !matched {
        lines.iter().for_each(|line| out.push_str(line));
        return;
    }
    let skip = field("enabled").map(|f| f.1..=f.2);
    out.push_str(NOTE);
    out.push('\n');
    for (i, line) in lines.iter().enumerate() {
        if !skip.as_ref().is_some_and(|range| range.contains(&i)) {
            out.push_str(line);
        }
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("Enabled: no\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn debian() -> Replaces {
        Replaces::parse(&[
            "https://*.debian.org/debian".to_owned(),
            "http://security.debian.org".to_owned(),
            "cdrom:".to_owned(),
        ])
        .unwrap()
    }

    fn classic(text: &str) -> String {
        let out = disable(Path::new(SOURCES_LIST), text.as_bytes(), &debian());
        String::from_utf8(out).unwrap()
    }

    fn deb822(text: &str) -> String {
        let out = disable(
            Path::new("/etc/apt/sources.list.d/debian.sources"),
            text.as_bytes(),
            &debian(),
        );
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn one_line_entries_of_the_distribution_are_commented_out_and_others_kept() {
        // Proxmox VE's sources.list, its own repository next to Debian's.
        let text = "deb http://ftp.fr.debian.org/debian bookworm main contrib\n\
                    deb [arch=amd64 signed-by=/k.gpg] http://ftp.fr.debian.org/debian bookworm-updates main\n\
                    # deb http://deb.debian.org/debian bookworm-backports main\n\
                    deb http://security.debian.org bookworm-security main contrib\n\
                    deb http://download.proxmox.com/debian/pve bookworm pve-no-subscription\n\
                    deb cdrom:[Debian GNU/Linux 12.5.0 _Bookworm_]/ bookworm main";
        let expected = format!(
            "{NOTE}\n# deb http://ftp.fr.debian.org/debian bookworm main contrib\n\
             {NOTE}\n# deb [arch=amd64 signed-by=/k.gpg] http://ftp.fr.debian.org/debian bookworm-updates main\n\
             # deb http://deb.debian.org/debian bookworm-backports main\n\
             {NOTE}\n# deb http://security.debian.org bookworm-security main contrib\n\
             deb http://download.proxmox.com/debian/pve bookworm pve-no-subscription\n\
             {NOTE}\n# deb cdrom:[Debian GNU/Linux 12.5.0 _Bookworm_]/ bookworm main"
        );
        assert_eq!(classic(text), expected);
        assert_eq!(classic(&expected), expected);
    }

    #[test]
    fn stanzas_of_the_distribution_get_enabled_no_and_others_are_kept() {
        let text = "# Debian\n\
                    Types: deb\n\
                    URIs: http://deb.debian.org/debian\n\
                    Suites: bookworm bookworm-updates\n\
                    Components: main\n\
                    Enabled: yes\n\
                    Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg\n\
                    \n\
                    Types: deb\n\
                    URIs: http://download.proxmox.com/debian/pve\n\
                    Suites: bookworm\n\
                    Components: pve-no-subscription\n\
                    \n\
                    Types: deb\n\
                    URIs:\n http://security.debian.org/debian-security\n\
                    Suites: bookworm-security\n\
                    Components: main";
        let expected = format!(
            "{NOTE}\n# Debian\n\
             Types: deb\n\
             URIs: http://deb.debian.org/debian\n\
             Suites: bookworm bookworm-updates\n\
             Components: main\n\
             Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg\n\
             Enabled: no\n\
             \n\
             Types: deb\n\
             URIs: http://download.proxmox.com/debian/pve\n\
             Suites: bookworm\n\
             Components: pve-no-subscription\n\
             \n\
             {NOTE}\n\
             Types: deb\n\
             URIs:\n http://security.debian.org/debian-security\n\
             Suites: bookworm-security\n\
             Components: main\n\
             Enabled: no\n"
        );
        assert_eq!(deb822(text), expected);
        assert_eq!(deb822(&expected), expected);
    }

    #[test]
    fn a_file_without_entries_of_the_distribution_is_returned_as_it_was() {
        let text = b"deb https://download.docker.com/linux/debian bookworm stable\n\xff\n";
        assert_eq!(
            disable(
                Path::new("/etc/apt/sources.list.d/docker.list"),
                text,
                &debian()
            ),
            text
        );
        let off = "Types: deb\nURIs: http://deb.debian.org/debian\nSuites: sid\nEnabled: No\n";
        assert_eq!(deb822(off), off);
    }
}
