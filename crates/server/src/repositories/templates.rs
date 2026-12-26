//! Repository templates (ADR-0238): vendors' repositories ready to fill,
//! one TOML file per vendor under `templates/`, compiled in. Each gives
//! the URL, suites and components from the vendor's documentation, where
//! to download its key and the fingerprint the documentation gives, so a
//! person checks the key against it. A template only fills the form: the
//! repository is then like any other. Adding one is adding a file here in
//! a pull request, with the sources of its values in the file's comments,
//! after `scripts/check-repository-templates.py` read the real repository
//! with the real key.

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use super::model::{validate_name, Family, Invalid, Source};

/// The files, by vendor.
const FILES: [(&str, &str); 21] = [
    ("docker", include_str!("templates/docker.toml")),
    ("gitlab", include_str!("templates/gitlab.toml")),
    ("kubernetes", include_str!("templates/kubernetes.toml")),
    ("postgresql", include_str!("templates/postgresql.toml")),
    ("mariadb", include_str!("templates/mariadb.toml")),
    ("mysql", include_str!("templates/mysql.toml")),
    ("mongodb", include_str!("templates/mongodb.toml")),
    ("redis", include_str!("templates/redis.toml")),
    ("elastic", include_str!("templates/elastic.toml")),
    ("nginx", include_str!("templates/nginx.toml")),
    ("caddy", include_str!("templates/caddy.toml")),
    ("nodesource", include_str!("templates/nodesource.toml")),
    ("hashicorp", include_str!("templates/hashicorp.toml")),
    ("microsoft", include_str!("templates/microsoft.toml")),
    ("grafana", include_str!("templates/grafana.toml")),
    ("zabbix", include_str!("templates/zabbix.toml")),
    ("wazuh", include_str!("templates/wazuh.toml")),
    ("tailscale", include_str!("templates/tailscale.toml")),
    ("jellyfin", include_str!("templates/jellyfin.toml")),
    ("epel", include_str!("templates/epel.toml")),
    ("proxmox", include_str!("templates/proxmox.toml")),
];

/// Longest note, in characters.
const MAX_NOTE_CHARS: usize = 600;

/// A text in each language of the interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = RepositoryTemplateText)]
#[serde(deny_unknown_fields)]
pub struct Text {
    pub en: String,
    pub fr: String,
}

/// A distribution a template serves, with what apt or dnf needs there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[schema(as = RepositoryTemplateRelease)]
pub struct Release {
    /// Such as `debian-13`, `ubuntu-24.04`, `rhel-9`, or `el-9` for RHEL 9
    /// and its derivatives.
    pub id: String,
    /// Such as `Debian 13`.
    pub name: String,
    /// The URL there; a dnf one may hold variables.
    pub url: String,
    /// apt: the suite there. Empty for dnf.
    pub suite: String,
    /// dnf: what `$releasever` stands for there, to write a URL without
    /// variables for a mirror. Empty for apt.
    pub releasever: String,
}

/// A vendor's repository, ready to fill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[schema(as = RepositoryTemplate)]
pub struct Template {
    /// Never changes: repositories made from it keep it.
    pub key: String,
    /// Who publishes it, such as `Proxmox`.
    pub vendor: String,
    /// What it installs, such as `Docker CE`: the templates of one product
    /// differ by version or by the distributions they serve.
    pub product: Text,
    /// What the product is, in a few words.
    pub about: Text,
    pub name: Text,
    /// The vendor's page it comes from.
    pub docs: String,
    pub family: Family,
    /// The URL for the first of `releases`.
    pub url: String,
    /// apt: the suites to choose from, the first one by default. Empty for
    /// dnf.
    pub suites: Vec<String>,
    pub components: Vec<String>,
    pub architectures: Vec<String>,
    /// The distributions it serves, the newest first, with the URL and
    /// suite of each.
    pub releases: Vec<Release>,
    /// Where the vendor publishes its key.
    pub key_url: String,
    /// The fingerprint of the key that signs the repository.
    pub fingerprint: String,
    /// Whether the vendor publishes that fingerprint. When it does not,
    /// MonitorFlow read it from the vendor's key and checked that this key
    /// signs the repository.
    pub fingerprint_published: bool,
    /// Whether it needs a login, such as a subscription key.
    pub credentials: bool,
    /// What to fill in or know before using it.
    pub note: Option<Text>,
}

/// The distributions templates name: ID, name shown, and the codename for
/// apt or `$releasever` for dnf.
const DISTRIBUTIONS: [(&str, &str, &str); 15] = [
    ("debian-13", "Debian 13", "trixie"),
    ("debian-12", "Debian 12", "bookworm"),
    ("ubuntu-26.04", "Ubuntu 26.04", "resolute"),
    ("ubuntu-24.04", "Ubuntu 24.04", "noble"),
    ("ubuntu-22.04", "Ubuntu 22.04", "jammy"),
    ("el-10", "RHEL 10, Rocky Linux 10, AlmaLinux 10", "10"),
    ("el-9", "RHEL 9, Rocky Linux 9, AlmaLinux 9", "9"),
    ("rhel-10", "RHEL 10", "10"),
    ("rhel-9", "RHEL 9", "9"),
    ("centos-10", "CentOS Stream 10", "10"),
    ("centos-9", "CentOS Stream 9", "9"),
    ("rocky-10", "Rocky Linux 10", "10"),
    ("rocky-9", "Rocky Linux 9", "9"),
    ("alma-10", "AlmaLinux 10", "10"),
    ("alma-9", "AlmaLinux 9", "9"),
];

/// A template as its file writes it. `url` and `suite` may hold `{os}`
/// (`debian`), `{version}` (`13`) and `{codename}` (`trixie`), filled for
/// each distribution of `on`.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    key: String,
    name: Text,
    product: Option<String>,
    about: Option<Text>,
    docs: Option<String>,
    family: Family,
    on: Vec<String>,
    url: String,
    #[serde(default)]
    suite: String,
    #[serde(default)]
    components: Vec<String>,
    #[serde(default)]
    architectures: Vec<String>,
    key_url: String,
    fingerprint: String,
    fingerprint_published: Option<bool>,
    #[serde(default)]
    credentials: bool,
    note: Option<Text>,
}

/// A vendor's file: what its templates share, then each of them, which may
/// say otherwise.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    vendor: String,
    docs: String,
    about: Text,
    /// One product for the whole file; a template's name without it.
    product: Option<String>,
    fingerprint_published: Option<bool>,
    #[serde(rename = "template")]
    templates: Vec<Entry>,
}

impl Entry {
    fn fill(self, file: &File) -> Result<Template, Invalid> {
        let mut releases = Vec::new();
        for id in &self.on {
            let (_, name, version) = DISTRIBUTIONS
                .iter()
                .find(|(known, _, _)| known == id)
                .ok_or_else(|| Invalid(format!("`{id}` is not a distribution")))?;
            let (os, number) = id.split_once('-').unwrap_or((id, ""));
            let place = |text: &str| {
                text.replace("{os}", os)
                    .replace("{version}", number)
                    .replace("{codename}", version)
            };
            releases.push(Release {
                id: id.clone(),
                name: (*name).to_owned(),
                url: place(&self.url),
                suite: place(&self.suite),
                releasever: match self.family {
                    Family::Apt => String::new(),
                    Family::Dnf => (*version).to_owned(),
                },
            });
        }
        let mut suites: Vec<String> = Vec::new();
        for release in &releases {
            if !release.suite.is_empty() && !suites.contains(&release.suite) {
                suites.push(release.suite.clone());
            }
        }
        let product = self.product.or_else(|| file.product.clone());
        Ok(Template {
            vendor: file.vendor.clone(),
            product: product.map_or_else(
                || self.name.clone(),
                |p| Text {
                    en: p.clone(),
                    fr: p,
                },
            ),
            about: self.about.unwrap_or_else(|| file.about.clone()),
            docs: self.docs.unwrap_or_else(|| file.docs.clone()),
            url: releases.first().map(|r| r.url.clone()).unwrap_or_default(),
            suites,
            releases,
            fingerprint_published: self
                .fingerprint_published
                .or(file.fingerprint_published)
                .unwrap_or(true),
            key: self.key,
            name: self.name,
            family: self.family,
            components: self.components,
            architectures: self.architectures,
            key_url: self.key_url,
            fingerprint: self.fingerprint,
            credentials: self.credentials,
            note: self.note,
        })
    }
}

fn load() -> Result<Vec<Template>, String> {
    let mut all = Vec::new();
    for (name, text) in FILES {
        let mut file: File = toml::from_str(text).map_err(|e| format!("{name}.toml: {e}"))?;
        for entry in std::mem::take(&mut file.templates) {
            let key = entry.key.clone();
            let template = entry
                .fill(&file)
                .and_then(|template| template.check().map(|()| template))
                .map_err(|e| format!("{name}.toml, {key}: {e}"))?;
            if all.iter().any(|t: &Template| t.key == key) {
                return Err(format!("{name}.toml: `{key}` is used twice"));
            }
            all.push(template);
        }
    }
    Ok(all)
}

static TEMPLATES: LazyLock<Vec<Template>> =
    LazyLock::new(|| load().expect("the compiled-in templates are checked by the tests"));

/// Every template, by vendor then in file order.
pub fn all() -> &'static [Template] {
    &TEMPLATES
}

/// The template `key`.
pub fn get(key: &str) -> Option<&'static Template> {
    all().iter().find(|t| t.key == key)
}

fn https(what: &str, url: &str) -> Result<(), Invalid> {
    url.starts_with("https://")
        .then_some(())
        .ok_or_else(|| Invalid(format!("{what} must be https")))
}

impl Template {
    /// The source on `release`, one of [`Self::releases`].
    pub fn source(&self, release: &Release) -> Source {
        Source {
            family: self.family,
            url: release.url.clone(),
            suite: release.suite.clone(),
            components: self.components.clone(),
            architectures: self.architectures.clone(),
        }
    }

    /// Refuses a repository made from this template whose key is not the
    /// one its vendor documents, or of another family.
    pub fn accepts(&self, family: Family, fingerprint: &str) -> Result<(), Invalid> {
        if family != self.family {
            return Err(Invalid(format!(
                "{} is a {} repository",
                self.name.en,
                self.family.as_str()
            )));
        }
        if fingerprint != self.fingerprint {
            return Err(Invalid(format!(
                "{} signs {} with the key {}, not {fingerprint}: download it from {}",
                self.vendor, self.name.en, self.fingerprint, self.key_url
            )));
        }
        Ok(())
    }

    fn check(&self) -> Result<(), Invalid> {
        let key_valid = !self.key.is_empty()
            && self.key.len() <= 64
            && self
                .key
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-.".contains(c));
        if !key_valid {
            return Err(Invalid(
                "keys are lowercase letters, digits, `.` and `-`".into(),
            ));
        }
        validate_name(&self.name.en)?;
        validate_name(&self.name.fr)?;
        https("docs", &self.docs)?;
        https("key_url", &self.key_url)?;
        let normalized = monitorflow_common::openpgp::normalize_fingerprint(&self.fingerprint)
            .map_err(|e| Invalid(e.0))?;
        if normalized != self.fingerprint {
            return Err(Invalid(
                "write the fingerprint in uppercase hex, without spaces".into(),
            ));
        }
        if self.releases.is_empty() {
            return Err(Invalid("say which distributions it is for, as `on`".into()));
        }
        for release in &self.releases {
            self.source(release).validate()?;
        }
        if let Some(note) = &self.note {
            for text in [&note.en, &note.fr] {
                if text.is_empty() || text.chars().count() > MAX_NOTE_CHARS {
                    return Err(Invalid(format!(
                        "a note is 1 to {MAX_NOTE_CHARS} characters"
                    )));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_template_passes_the_checks_of_a_repository() {
        let all = load().unwrap();
        for vendor in [
            "Proxmox",
            "Docker",
            "GitLab",
            "PostgreSQL",
            "Fedora",
            "Grafana Labs",
            "Zabbix",
        ] {
            assert!(all.iter().any(|t| t.vendor == vendor), "{vendor}");
        }
        assert!(all.iter().all(|t| !t.docs.is_empty()));
        let enterprise = get("proxmox-ve-9-enterprise").unwrap();
        assert!(enterprise.credentials && enterprise.note.is_some());
        assert_eq!(enterprise.components, ["pve-enterprise"]);
        assert!(get("docker-ce-rhel").unwrap().suites.is_empty());
    }

    #[test]
    fn a_template_says_what_each_distribution_needs() {
        let of = |key: &str, id: &str| {
            let release = get(key).unwrap().releases.iter().find(|r| r.id == id);
            let r = release.unwrap_or_else(|| panic!("{key} on {id}"));
            (r.name.clone(), r.suite.clone(), r.releasever.clone())
        };
        let text = |a: &str, b: &str, c: &str| (a.to_owned(), b.to_owned(), c.to_owned());
        assert_eq!(
            of("docker-ce-debian", "debian-13"),
            text("Debian 13", "trixie", "")
        );
        assert_eq!(
            of("postgresql-pgdg-apt", "ubuntu-26.04"),
            text("Ubuntu 26.04", "resolute-pgdg", "")
        );
        assert_eq!(of("docker-ce-rhel", "rhel-10"), text("RHEL 10", "", "10"));
        let docker = get("docker-ce-debian").unwrap();
        assert_eq!(docker.suites, ["trixie", "bookworm"]);
        assert_eq!(docker.product, get("docker-ce-rocky").unwrap().product);
    }

    #[test]
    fn a_template_takes_its_vendor_key_only() {
        let docker = get("docker-ce-debian").unwrap();
        assert!(docker
            .accepts(Family::Apt, "9DC858229FC7DD38854AE2D88D81803C0EBFCD88")
            .is_ok());
        let other = docker.accepts(Family::Apt, "060A61C51B558A7F742B77AAC52FEB6B621E9F35");
        assert!(other
            .unwrap_err()
            .0
            .contains("https://download.docker.com/linux/debian/gpg"));
        assert!(docker.accepts(Family::Dnf, &docker.fingerprint).is_err());
    }

    #[test]
    fn gitlab_has_a_tree_per_release_and_another_key_for_packages() {
        let apt = get("gitlab-ce-apt").unwrap();
        let urls: Vec<&str> = apt.releases.iter().map(|r| r.url.as_str()).collect();
        assert!(urls.contains(&"https://packages.gitlab.com/gitlab/gitlab-ce/debian/trixie"));
        assert!(urls.contains(&"https://packages.gitlab.com/gitlab/gitlab-ce/ubuntu/resolute"));
        let rpm = get("gitlab-ce-rpm").unwrap();
        assert_ne!(apt.fingerprint, rpm.fingerprint);
        assert_eq!(apt.product, rpm.product);
        // Revoked in December 2026 after the key was stolen.
        assert!(all()
            .iter()
            .all(|t| t.fingerprint != "54318FA4052D1E61A6B6F7BB5F4349D6BF53AA0C"));
    }

    #[test]
    fn a_wrong_file_is_refused_with_its_place() {
        let mut bad = get("grafana-apt").unwrap().clone();
        bad.releases.clear();
        assert!(bad.check().is_err());
        bad = get("grafana-apt").unwrap().clone();
        bad.fingerprint = bad.fingerprint.to_lowercase();
        assert!(bad.check().is_err());
        bad = get("grafana-apt").unwrap().clone();
        bad.key_url = "http://apt.grafana.com/gpg.key".into();
        assert!(bad.check().is_err());
        let unknown = "vendor = \"x\"\ndocs = \"https://x\"\nabout = { en = \"x\", fr = \"x\" }\n[[template]]\nkey = \"x\"\nfoo = 1\n";
        assert!(toml::from_str::<File>(unknown).is_err());
    }
}
