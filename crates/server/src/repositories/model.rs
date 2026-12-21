//! What a package repository is made of, and the technical checks it
//! must pass (ADR-0238): a URL apt or dnf accepts, words that are safe in
//! files on servers, a key that reads with the fingerprint a person
//! confirmed, and credentials that fit apt's and dnf's files. Nothing
//! else is refused: what to install from is the administrator's call.

use std::fmt;
use std::str::FromStr;

use monitorflow_common::mirror::repo::fetch::Login;
use monitorflow_common::openpgp::{self, PublicKey};
use monitorflow_common::redact::Secret;
use serde::{Deserialize, Serialize};

pub use crate::mirror::model::Invalid;
pub use crate::mirror::Family;

/// Longest name shown, in characters.
pub const MAX_NAME_CHARS: usize = 100;
/// Longest suite, component or architecture.
pub const MAX_WORD_LEN: usize = 64;
/// Most components or architectures.
pub const MAX_WORDS: usize = 32;
/// Longest login or password.
pub const MAX_CREDENTIAL_LEN: usize = 1024;
/// Slugs servers' files already use: the mirror signing key is
/// `monitorflow-archive.asc` (ADR-0035).
pub const RESERVED_SLUGS: [&str; 2] = ["archive", "monitorflow"];
/// Variables dnf expands in a URL (`dnf.conf(5)`), so one repository
/// serves every release and architecture.
pub const DNF_VARIABLES: [&str; 5] = [
    "$releasever_major",
    "$releasever_minor",
    "$releasever",
    "$basearch",
    "$arch",
];

/// How servers get the packages: from the upstream themselves, or from a
/// mirror of this install.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema,
)]
#[schema(as = RepositoryDelivery)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum Delivery {
    #[default]
    Direct,
    Mirror,
}

impl Delivery {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Mirror => "mirror",
        }
    }
}

impl fmt::Display for Delivery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Delivery {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "direct" => Ok(Self::Direct),
            "mirror" => Ok(Self::Mirror),
            _ => Err(format!("unknown delivery `{s}`, expected direct or mirror")),
        }
    }
}

/// Where a repository is and what of it servers read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = RepositorySource)]
pub struct Source {
    pub family: Family,
    /// http or https, without login, query or fragment. A dnf URL may use
    /// `$releasever`, `$releasever_major`, `$releasever_minor`, `$basearch`
    /// and `$arch`.
    pub url: String,
    /// apt suite, such as `bookworm` or `stable`, or a flat repository's
    /// path ending with `/`, such as `./`. Empty for dnf.
    #[serde(default)]
    pub suite: String,
    /// apt components, such as `main`; none for a flat repository or dnf.
    #[serde(default)]
    pub components: Vec<String>,
    /// apt architectures, such as `amd64`; empty for every one the server
    /// has. Empty for dnf, whose URL names its architecture.
    #[serde(default)]
    pub architectures: Vec<String>,
}

fn invalid(message: impl Into<String>) -> Invalid {
    Invalid(message.into())
}

/// Characters apt and dnf take in words, and safe in files on servers.
fn word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "._+~-".contains(c)
}

fn validate_word(what: &str, value: &str, slash: bool) -> Result<(), Invalid> {
    let valid = (1..=MAX_WORD_LEN).contains(&value.len())
        && !value.starts_with(['-', '.', '/'])
        && !value.ends_with('/')
        && !value.contains("..")
        && !value.contains("//")
        && value.chars().all(|c| word_char(c) || (slash && c == '/'));
    valid
        .then_some(())
        .ok_or_else(|| invalid(format!("invalid {what} `{}`", value.escape_debug())))
}

/// A flat apt repository's path: `./`, or words separated by `/` and
/// ending with `/`.
fn is_flat(suite: &str) -> bool {
    suite.ends_with('/')
}

fn validate_flat(suite: &str) -> Result<(), Invalid> {
    let path = suite.trim_end_matches('/');
    if path == "." || (validate_word("suite", path, true).is_ok() && suite.len() <= MAX_WORD_LEN) {
        Ok(())
    } else {
        Err(invalid(format!("invalid suite `{}`", suite.escape_debug())))
    }
}

/// A login travels over https only: over http anyone on the way reads it.
pub fn validate_login_url(url: &str, login: bool) -> Result<(), Invalid> {
    if login && !url.starts_with("https://") {
        return Err(invalid(
            "a repository with a login needs an https URL, or the login would travel in clear",
        ));
    }
    Ok(())
}

/// An http or https URL with a host and without userinfo, query, fragment
/// or spaces; for dnf, the variables of [`DNF_VARIABLES`] may appear in
/// its path, and no other `$`.
pub fn validate_url(family: Family, url: &str) -> Result<(), Invalid> {
    if url.len() > 2048 || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(invalid("the URL is too long or has spaces"));
    }
    if url.contains('@') || url.contains('?') || url.contains('#') {
        return Err(invalid(
            "the URL must not hold a login, a query or a fragment: give the login as credentials",
        ));
    }
    let host = url
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .unwrap_or_default();
    if host.contains('$') {
        return Err(invalid("variables belong in the URL's path, not its host"));
    }
    let mut plain = url.to_owned();
    if family == Family::Dnf {
        for variable in DNF_VARIABLES {
            plain = plain.replace(variable, "x");
        }
    }
    if plain.contains('$') {
        return Err(invalid(match family {
            Family::Dnf => "the URL has a `$` that is not one of $releasever, $releasever_major, $releasever_minor, $basearch or $arch",
            Family::Apt => "an apt URL cannot hold variables",
        }));
    }
    let parsed = reqwest::Url::parse(&plain).map_err(|_| invalid("the URL is not a URL"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(invalid("the URL must be http or https"));
    }
    Ok(())
}

impl Source {
    pub fn validate(&self) -> Result<(), Invalid> {
        validate_url(self.family, &self.url)?;
        match self.family {
            Family::Apt => {
                if self.suite.is_empty() {
                    return Err(invalid("an apt repository needs a suite"));
                }
                if is_flat(&self.suite) {
                    validate_flat(&self.suite)?;
                    if !self.components.is_empty() {
                        return Err(invalid(
                            "a flat repository (a suite ending with `/`) has no components",
                        ));
                    }
                } else {
                    validate_word("suite", &self.suite, true)?;
                    if self.components.is_empty() {
                        return Err(invalid("an apt repository needs at least one component"));
                    }
                }
            }
            Family::Dnf => {
                if !self.suite.is_empty()
                    || !self.components.is_empty()
                    || !self.architectures.is_empty()
                {
                    return Err(invalid(
                        "a dnf repository has no suite, components or architectures: its URL says them",
                    ));
                }
            }
        }
        for component in &self.components {
            validate_word("component", component, true)?;
        }
        for architecture in &self.architectures {
            validate_word("architecture", architecture, false)?;
        }
        if self.components.len() > MAX_WORDS || self.architectures.len() > MAX_WORDS {
            return Err(invalid(format!(
                "at most {MAX_WORDS} components and {MAX_WORDS} architectures"
            )));
        }
        if has_duplicates(&self.components) || has_duplicates(&self.architectures) {
            return Err(invalid("components and architectures must not repeat"));
        }
        Ok(())
    }
}

fn has_duplicates(values: &[String]) -> bool {
    let mut sorted: Vec<&String> = values.iter().collect();
    sorted.sort();
    sorted.windows(2).any(|w| w[0] == w[1])
}

/// 1 to 100 characters, without control characters.
pub fn validate_name(name: &str) -> Result<(), Invalid> {
    let count = name.trim().chars().count();
    if count == 0 || count > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(invalid(format!(
            "the name is 1 to {MAX_NAME_CHARS} characters, without line breaks"
        )));
    }
    Ok(())
}

/// The rule of mirror names (ADR-0030), which a repository's files on
/// servers and its mirror share, and not one of [`RESERVED_SLUGS`].
pub fn validate_slug(slug: &str) -> Result<(), Invalid> {
    if !monitorflow_common::mirror::is_mirror_name(slug) {
        return Err(invalid(
            "the short name is 1 to 64 of a-z, 0-9, `.`, `_` and `-`, starting with a letter or digit",
        ));
    }
    if RESERVED_SLUGS.contains(&slug) {
        return Err(invalid(format!(
            "the short name `{slug}` is MonitorFlow's own"
        )));
    }
    Ok(())
}

/// A short name from `name`: lowercase letters and digits, other
/// characters as `-`, at most 48 characters.
pub fn slug_from(name: &str) -> String {
    let mut slug = String::new();
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
        if slug.len() >= 48 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-').to_owned();
    if slug.is_empty() || RESERVED_SLUGS.contains(&slug.as_str()) {
        format!("repository-{slug}")
            .trim_end_matches('-')
            .to_owned()
    } else {
        slug
    }
}

/// The signing key as given, with the fingerprint the person confirmed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, utoipa::ToSchema)]
#[schema(as = RepositoryKeyRequest)]
#[serde(deny_unknown_fields)]
pub struct KeyRequest {
    /// The OpenPGP public key, armored, as `POST /api/v1/repositories/key`
    /// answered it.
    pub armored: String,
    /// The fingerprint the person checked against the vendor's; the key
    /// is refused when it has another one.
    pub fingerprint: String,
}

impl KeyRequest {
    /// The key, when its fingerprint is the one confirmed.
    pub fn check(&self) -> Result<PublicKey, Invalid> {
        openpgp::verify(self.armored.as_bytes(), &self.fingerprint).map_err(|e| {
            invalid(format!(
                "the key does not match the fingerprint confirmed: {e}"
            ))
        })
    }
}

/// A login for a repository that needs one.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = RepositoryCredentials)]
#[serde(deny_unknown_fields)]
pub struct Credentials {
    /// Up to 1024 characters, without spaces.
    pub username: String,
    /// Up to 1024 characters, without spaces. Never returned.
    pub password: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials").finish_non_exhaustive()
    }
}

impl Credentials {
    /// The login the central server sends a mirrored repository's
    /// upstream (ADR-0238).
    pub fn into_login(self) -> Login {
        Login {
            username: Secret::new(self.username),
            password: Secret::new(self.password),
        }
    }

    /// Both fit apt's `auth.conf` lines and dnf's repository files, which
    /// split on spaces and end at a line break.
    pub fn validate(&self) -> Result<(), Invalid> {
        for (what, value) in [("login", &self.username), ("password", &self.password)] {
            if value.is_empty()
                || value.len() > MAX_CREDENTIAL_LEN
                || value.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(invalid(format!(
                    "the {what} is 1 to {MAX_CREDENTIAL_LEN} characters, without spaces"
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use monitorflow_common::openpgp::testing;

    use super::*;

    fn apt() -> Source {
        Source {
            family: Family::Apt,
            url: "https://download.docker.com/linux/debian".into(),
            suite: "bookworm".into(),
            components: vec!["stable".into()],
            architectures: vec!["amd64".into()],
        }
    }

    fn dnf(url: &str) -> Source {
        Source {
            family: Family::Dnf,
            url: url.into(),
            suite: String::new(),
            components: vec![],
            architectures: vec![],
        }
    }

    #[test]
    fn apt_and_dnf_sources_pass() {
        apt().validate().unwrap();
        dnf("https://dl.fedoraproject.org/pub/epel/$releasever/Everything/$basearch/")
            .validate()
            .unwrap();
        dnf("https://download.postgresql.org/pub/repos/yum/17/redhat/rhel-$releasever-$basearch")
            .validate()
            .unwrap();
        let mut flat = apt();
        flat.suite = "./".into();
        flat.components.clear();
        flat.validate().unwrap();
        let mut sub = apt();
        sub.suite = "debian/".into();
        sub.components.clear();
        sub.validate().unwrap();
    }

    #[test]
    fn urls_never_carry_a_login() {
        for bad in [
            "https://user:pw@enterprise.proxmox.com/debian/pve",
            "https://enterprise.proxmox.com/debian/pve?key=x",
            "https://enterprise.proxmox.com/debian/pve#x",
            "ftp://ftp.example.com/debian",
            "https://example.com/de bian",
            "file:///srv/repo",
            "not a url",
        ] {
            let mut source = apt();
            source.url = bad.into();
            assert!(source.validate().is_err(), "{bad}");
        }
        let error = validate_url(Family::Apt, "https://u:p@example.com/x").unwrap_err();
        assert!(error.0.contains("credentials"), "{error}");
    }

    #[test]
    fn only_dnf_takes_its_own_variables() {
        assert!(dnf("https://example.com/$releasever/$foo/")
            .validate()
            .is_err());
        assert!(dnf("https://$basearch.example.com/").validate().is_err());
        let mut source = apt();
        source.url = "https://example.com/$releasever".into();
        assert!(source.validate().unwrap_err().0.contains("variables"));
    }

    #[test]
    fn words_stay_safe_in_files() {
        let mut source = apt();
        source.suite = "../etc".into();
        assert!(source.validate().is_err());
        let mut source = apt();
        source.components = vec!["main\nX-Evil: 1".into()];
        assert!(source.validate().is_err());
        let mut source = apt();
        source.components = vec!["main".into(), "main".into()];
        assert!(source.validate().is_err());
        let mut source = apt();
        source.components.clear();
        assert!(source.validate().unwrap_err().0.contains("component"));
        let mut source = apt();
        source.suite = "./".into();
        assert!(source.validate().unwrap_err().0.contains("flat"));
        let mut source = apt();
        source.architectures = vec!["amd64/x".into()];
        assert!(source.validate().is_err());
        // Debian's security archive once said `updates/main`.
        let mut source = apt();
        source.components = vec!["updates/main".into()];
        source.validate().unwrap();
        let mut source = dnf("https://example.com/repo/");
        source.architectures = vec!["x86_64".into()];
        assert!(source.validate().is_err());
    }

    #[test]
    fn slugs_follow_mirror_names_and_come_from_names() {
        validate_slug("docker-ce").unwrap();
        for bad in ["", "Docker", "-x", "a/b", "archive", &"x".repeat(65)] {
            assert!(validate_slug(bad).is_err(), "{bad:?}");
        }
        assert_eq!(slug_from("Docker CE"), "docker-ce");
        assert_eq!(
            slug_from("  Proxmox VE 9 (no subscription) "),
            "proxmox-ve-9-no-subscription"
        );
        assert_eq!(slug_from("PostgreSQL – PGDG"), "postgresql-pgdg");
        assert_eq!(slug_from("Dépôt"), "d-p-t");
        assert_eq!(slug_from("***"), "repository");
        assert_eq!(slug_from("Archive"), "repository-archive");
        assert!(slug_from(&"a".repeat(100)).len() <= 48);
        for name in ["Docker CE", "***", "Archive", "Dépôt"] {
            validate_slug(&slug_from(name)).unwrap();
        }
    }

    #[test]
    fn names_are_short_lines() {
        validate_name("Docker CE").unwrap();
        assert!(validate_name(" ").is_err());
        assert!(validate_name("a\nb").is_err());
        assert!(validate_name(&"é".repeat(101)).is_err());
    }

    #[test]
    fn the_key_must_have_the_fingerprint_confirmed() {
        let (armored, fingerprint) = testing::key(4);
        let key = KeyRequest {
            armored: armored.clone(),
            fingerprint: fingerprint.to_lowercase(),
        }
        .check()
        .unwrap();
        assert_eq!(key.fingerprint, fingerprint);
        let error = KeyRequest {
            armored,
            fingerprint: testing::key(5).1,
        }
        .check()
        .unwrap_err();
        assert!(error.0.starts_with("the key does not match"), "{error}");
    }

    #[test]
    fn a_login_needs_https() {
        let url = "https://enterprise.proxmox.com/debian/pve";
        assert!(validate_login_url(url, true).is_ok());
        assert!(validate_login_url("http://download.proxmox.com/debian/pve", false).is_ok());
        let error = validate_login_url("http://download.proxmox.com/debian/pve", true).unwrap_err();
        assert!(error.0.contains("https"), "{error}");
    }

    #[test]
    fn credentials_fit_the_files_and_never_show() {
        let ok = Credentials {
            username: "pve1c-0123456789".into(),
            password: "s3cr3t".into(),
        };
        ok.validate().unwrap();
        assert!(!format!("{ok:?}").contains("s3cr3t"));
        for (username, password) in [("", "x"), ("a b", "x"), ("a", "x\ny"), ("a", "")] {
            let bad = Credentials {
                username: username.into(),
                password: password.into(),
            };
            assert!(bad.validate().is_err(), "{username:?} {password:?}");
        }
    }

    #[test]
    fn deliveries_read_and_write() {
        assert_eq!("mirror".parse::<Delivery>(), Ok(Delivery::Mirror));
        assert!("proxy".parse::<Delivery>().is_err());
        assert_eq!(Delivery::default(), Delivery::Direct);
        assert_eq!(
            serde_json::to_string(&Delivery::Direct).unwrap(),
            r#""direct""#
        );
    }
}
