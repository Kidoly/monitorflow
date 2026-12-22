//! Repository templates (ADR-0238): vendors' repositories ready to fill,
//! one TOML file per vendor under `templates/`, compiled in. Each gives
//! the URL, suites and components from the vendor's documentation, where
//! to download its key and the fingerprint the documentation gives, so a
//! person checks the key against it. A template only fills the form: the
//! repository is then like any other. Adding one is adding a file here in
//! a pull request, with the sources of its values in the file's comments.

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use super::model::{validate_name, Family, Invalid, Source};

/// The files, by vendor.
const FILES: [(&str, &str); 6] = [
    ("proxmox", include_str!("templates/proxmox.toml")),
    ("docker", include_str!("templates/docker.toml")),
    ("postgresql", include_str!("templates/postgresql.toml")),
    ("epel", include_str!("templates/epel.toml")),
    ("grafana", include_str!("templates/grafana.toml")),
    ("zabbix", include_str!("templates/zabbix.toml")),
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

/// A vendor's repository, ready to fill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = RepositoryTemplate)]
#[serde(deny_unknown_fields)]
pub struct Template {
    /// Never changes: repositories made from it keep it.
    pub key: String,
    /// Who publishes it, such as `Proxmox`.
    #[serde(default)]
    pub vendor: String,
    pub name: Text,
    /// The vendor's page it comes from.
    #[serde(default)]
    pub docs: String,
    pub family: Family,
    pub url: String,
    /// apt: the suites to choose from, the first one by default. Empty for
    /// dnf.
    #[serde(default)]
    pub suites: Vec<String>,
    #[serde(default)]
    pub components: Vec<String>,
    #[serde(default)]
    pub architectures: Vec<String>,
    /// Where the vendor publishes its key.
    pub key_url: String,
    /// The key's fingerprint as the vendor documents it.
    pub fingerprint: String,
    /// Whether it needs a login, such as a subscription key.
    #[serde(default)]
    pub credentials: bool,
    /// What to fill in or know before using it.
    #[serde(default)]
    pub note: Option<Text>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    vendor: String,
    docs: String,
    #[serde(rename = "template")]
    templates: Vec<Template>,
}

fn load() -> Result<Vec<Template>, String> {
    let mut all = Vec::new();
    for (name, text) in FILES {
        let file: File = toml::from_str(text).map_err(|e| format!("{name}.toml: {e}"))?;
        for mut template in file.templates {
            template.vendor.clone_from(&file.vendor);
            if template.docs.is_empty() {
                template.docs.clone_from(&file.docs);
            }
            template
                .check()
                .map_err(|e| format!("{name}.toml, {}: {e}", template.key))?;
            if all.iter().any(|t: &Template| t.key == template.key) {
                return Err(format!("{name}.toml: `{}` is used twice", template.key));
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
    /// The source with `suite`, one of [`Self::suites`] for apt.
    pub fn source(&self, suite: &str) -> Source {
        Source {
            family: self.family,
            url: self.url.clone(),
            suite: suite.to_owned(),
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
        match self.family {
            Family::Apt if self.suites.is_empty() => {
                return Err(Invalid("an apt template lists its suites".into()))
            }
            Family::Dnf => self.source("").validate()?,
            Family::Apt => {}
        }
        for suite in &self.suites {
            self.source(suite).validate()?;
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
        assert_eq!(enterprise.source("trixie").components, ["pve-enterprise"]);
        assert!(get("docker-ce-rhel").unwrap().suites.is_empty());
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
    fn a_wrong_file_is_refused_with_its_place() {
        let mut bad = get("grafana-apt").unwrap().clone();
        bad.suites.clear();
        assert!(bad.check().is_err());
        bad = get("grafana-apt").unwrap().clone();
        bad.fingerprint = bad.fingerprint.to_lowercase();
        assert!(bad.check().is_err());
        bad = get("grafana-apt").unwrap().clone();
        bad.key_url = "http://apt.grafana.com/gpg.key".into();
        assert!(bad.check().is_err());
        let unknown = "vendor = \"x\"\ndocs = \"https://x\"\n[[template]]\nkey = \"x\"\nfoo = 1\n";
        assert!(toml::from_str::<File>(unknown).is_err());
    }
}
