//! Repositories the host downloads from itself (ADR-0238), next to its
//! mirrors or alone: a stanza each in apt's MonitorFlow file, or a
//! `.repo` file each. Each trusts its own key and no other.
//!
//! A login goes to files only root reads: `auth.conf.d` for apt, which
//! reads it before it drops its privileges, and dnf variables for dnf.
//! A dnf repository file must stay readable: the agent, which is not
//! root, reads it to report the updates the repository offers. Without
//! the variables it sees the repository and its cached metadata, not the
//! login.

use std::path::{Path, PathBuf};

use monitorflow_common::proto::v1::configure_sources::DirectRepository;

use super::{apt, dnf, key, token, Error, Family, File, FILE_MODE, HEADER};

/// apt's files with logins, one per repository.
pub(super) const APT_AUTH: &str = "/etc/apt/auth.conf.d";
/// dnf's variables, one file each.
pub(super) const DNF_VARS: &str = "/etc/dnf/vars";
/// The comment above a direct repository, which a major upgrade reads to
/// treat it as any third-party source (ADR-0182).
pub const NOTE: &str = "# MonitorFlow repository, direct:";
/// Mode of the files holding a login.
const LOGIN_MODE: u32 = 0o600;
/// Most direct repositories in one spec.
const MAX: usize = 64;
const MAX_URL: usize = 2048;
const MAX_LOGIN: usize = 1024;
/// The variables a dnf URL may hold.
const DNF_VARIABLES: [&str; 5] = [
    "$releasever_major",
    "$releasever_minor",
    "$releasever",
    "$basearch",
    "$arch",
];

/// A checked direct repository.
pub(super) struct Direct {
    pub slug: String,
    name: String,
    /// Ends with `/`.
    url: String,
    suite: String,
    components: Vec<String>,
    architectures: Vec<String>,
    key: key::PublicKey,
    login: Option<(String, String)>,
}

fn invalid<T>(message: String) -> Result<T, Error> {
    Err(Error::Invalid(message))
}

/// Checks the direct repositories of a spec of `family`. No error holds a
/// login.
pub(super) fn check(family: Family, given: &[DirectRepository]) -> Result<Vec<Direct>, Error> {
    if given.len() > MAX {
        return invalid(format!("at most {MAX} direct repositories"));
    }
    given.iter().map(|repo| one(family, repo)).collect()
}

fn one(family: Family, repo: &DirectRepository) -> Result<Direct, Error> {
    token("repository slug", &repo.slug)?;
    let slug = &repo.slug;
    if repo.name.len() > 400 || repo.name.contains(|c: char| c.is_control()) {
        return invalid(format!("the name of repository {slug} is invalid"));
    }
    if !url_ok(family, &repo.url) {
        return invalid(format!(
            "the URL of repository {slug} is not one {} takes",
            match family {
                Family::Apt => "apt",
                Family::Dnf => "dnf",
            }
        ));
    }
    let apt_fields =
        !repo.suite.is_empty() || !repo.components.is_empty() || !repo.architectures.is_empty();
    match family {
        Family::Apt if repo.suite.ends_with('/') => {
            if !flat(&repo.suite) || !repo.components.is_empty() {
                return invalid(format!("the flat path of repository {slug} is invalid"));
            }
        }
        Family::Apt => {
            path_word("suite", &repo.suite)?;
            if repo.components.is_empty() {
                return invalid(format!("repository {slug} has no components"));
            }
            for component in &repo.components {
                path_word("component", component)?;
            }
        }
        Family::Dnf if apt_fields => {
            return invalid(format!("dnf repository {slug} has apt fields"));
        }
        Family::Dnf => {}
    }
    for architecture in &repo.architectures {
        token("architecture", architecture)?;
    }
    let refused = |reason: String| Error::Key {
        name: slug.clone(),
        reason,
    };
    let given = repo
        .key
        .as_ref()
        .ok_or_else(|| refused("it is missing".into()))?;
    let key = key::verify(&given.armored, &given.fingerprint).map_err(refused)?;
    let login = match (repo.login, repo.username.as_str(), repo.password.as_str()) {
        (false, "", "") => None,
        (false, ..) => return invalid(format!("repository {slug} has a login it does not need")),
        // The repository or its login was removed on the central server
        // after this command was queued.
        (true, "", _) | (true, _, "") => {
            return invalid(format!(
                "the login of repository {slug} is missing: it may have been removed on the \
                 central server"
            ))
        }
        (true, username, password) => {
            let ok = |value: &str| {
                value.len() <= MAX_LOGIN
                    && !value.contains(|c: char| c.is_whitespace() || c.is_control())
            };
            if !ok(username) || !ok(password) {
                return invalid(format!("the login of repository {slug} is invalid"));
            }
            if !repo.url.starts_with("https://") {
                return invalid(format!(
                    "repository {slug} has a login and no https URL: it would travel in clear"
                ));
            }
            Some((username.to_owned(), password.to_owned()))
        }
    };
    Ok(Direct {
        slug: slug.clone(),
        name: repo.name.clone(),
        url: format!("{}/", repo.url.trim_end_matches('/')),
        suite: repo.suite.clone(),
        components: repo.components.clone(),
        architectures: repo.architectures.clone(),
        key,
        login,
    })
}

/// An http(s) URL with a host, safe on one line of apt's and dnf's files;
/// `$` only in the variables dnf expands.
fn url_ok(family: Family, url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or_default();
    let mut plain = url.to_owned();
    if family == Family::Dnf {
        for variable in DNF_VARIABLES {
            plain = plain.replace(variable, "x");
        }
    }
    url.len() <= MAX_URL
        && !host.is_empty()
        && !host.contains('$')
        && !plain.contains(|c: char| {
            c.is_whitespace() || c.is_control() || !c.is_ascii() || "$?#@\"'\\<>,;".contains(c)
        })
}

/// A suite or component: words separated by `/`, like `bookworm/updates`.
fn path_word(field: &str, value: &str) -> Result<(), Error> {
    value.split('/').try_for_each(|word| token(field, word))
}

/// `./`, or words ending with `/`.
fn flat(suite: &str) -> bool {
    let path = suite.strip_suffix('/').unwrap_or(suite);
    path == "." || path_word("suite", path).is_ok()
}

impl Direct {
    /// Whether the login, if any, needs a file of its own.
    pub fn has_login(&self) -> bool {
        self.login.is_some()
    }

    /// `text`, such as an error of apt or dnf, without the password.
    pub fn redact(&self, text: String) -> String {
        match &self.login {
            Some((_, password)) => text.replace(password.as_str(), "***"),
            None => text,
        }
    }

    fn key_file(&self, path: PathBuf) -> File {
        File {
            path,
            content: self.key.armored.clone().into_bytes(),
            mode: FILE_MODE,
        }
    }

    /// Its keyring and its login; the stanza goes with the others.
    pub fn apt_files(&self) -> Vec<File> {
        let mut files = vec![self.key_file(apt::key_path(&self.slug))];
        if let Some((username, password)) = &self.login {
            let machine = self.url.trim_start_matches("https://");
            files.push(File {
                path: Path::new(APT_AUTH).join(format!("monitorflow-{}.conf", self.slug)),
                content: format!(
                    "{HEADER}machine {machine}\nlogin {username}\npassword {password}\n"
                )
                .into_bytes(),
                mode: LOGIN_MODE,
            });
        }
        files
    }

    pub fn stanza(&self) -> String {
        let mut text = format!(
            "\n{NOTE} {}\nTypes: deb\nURIs: {}\nSuites: {}\n",
            self.slug, self.url, self.suite
        );
        if !self.components.is_empty() {
            text.push_str(&format!("Components: {}\n", self.components.join(" ")));
        }
        if !self.architectures.is_empty() {
            text.push_str(&format!(
                "Architectures: {}\n",
                self.architectures.join(" ")
            ));
        }
        text.push_str(&format!(
            "Signed-By: {}\n",
            apt::key_path(&self.slug).display()
        ));
        text
    }

    /// Its key, its `.repo` file and the variables holding its login.
    pub fn dnf_files(&self) -> Vec<File> {
        let key = dnf::key_path(&self.slug);
        let id = format!("monitorflow-{}", self.slug);
        let name = if self.name.is_empty() {
            &id
        } else {
            &self.name
        };
        let mut text = format!(
            "{HEADER}\n{NOTE} {}\n[{id}]\nname={name}\nbaseurl={}\nenabled=1\ngpgcheck=1\ngpgkey=file://{}\n",
            self.slug, self.url,
            key.display(),
        );
        let mut files = vec![self.key_file(key)];
        if let Some((username, password)) = &self.login {
            for (field, value) in [("username", username), ("password", password)] {
                let variable = self.variable(field);
                text.push_str(&format!("{field}=${variable}\n"));
                files.push(File {
                    path: Path::new(DNF_VARS).join(variable),
                    content: format!("{value}\n").into_bytes(),
                    mode: LOGIN_MODE,
                });
            }
        }
        files.push(File {
            path: Path::new(dnf::REPOS).join(format!("{id}.repo")),
            content: text.into_bytes(),
            mode: FILE_MODE,
        });
        files
    }

    /// The dnf variable holding `field` of the login. Variables take
    /// letters, digits and `_` alone, so the slug, which may hold `.` and
    /// `-`, is there as a digest: `a.b` and `a-b` never share one.
    fn variable(&self, field: &str) -> String {
        let digest = super::backup::sha256(self.slug.as_bytes());
        format!("monitorflow_{}_{field}", &digest[..16])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_stay_on_their_line() {
        for good in [
            "https://download.docker.com/linux/debian",
            "http://repo.example:8080/a_b/~c",
        ] {
            assert!(url_ok(Family::Apt, good) && url_ok(Family::Dnf, good));
        }
        let variables = "https://download.docker.com/linux/rhel/$releasever/$basearch/stable";
        assert!(url_ok(Family::Dnf, variables) && !url_ok(Family::Apt, variables));
        for bad in [
            "ftp://x/",
            "https://",
            "https:///x",
            "https://user:pass@x/",
            "https://x/\nenabled=0",
            "https://x/ y",
            "https://$basearch/x",
            "https://x/$monitorflow_password",
            "https://x/?a=b",
        ] {
            assert!(
                !url_ok(Family::Dnf, bad) && !url_ok(Family::Apt, bad),
                "{bad}"
            );
        }
    }
}
