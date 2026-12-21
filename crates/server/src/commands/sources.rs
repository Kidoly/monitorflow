//! Package source configuration commands (ADR-0035): the
//! `ConfigureSources` spec the server builds from its mirrors (ADR-0030)
//! for one server, with the mirror signing key and the URL its agent
//! reaches the mirrors at. In `replace` mode it names the addresses the
//! mirrors stand in for, so the agent keeps third-party repositories
//! (ADR-0228).

use std::collections::{BTreeSet, HashMap};

use monitorflow_common::proto::v1::configure_sources::{
    AptRepository, DnfRepository, Family as ProtoFamily, Mode, SigningKey,
};
use monitorflow_common::proto::v1::ConfigureSources;
use prost::Message;
use sqlx::{PgConnection, PgExecutor};

use crate::mirror::catalog;
use crate::mirror::layout::Layout;
use crate::mirror::signing::{self, KeyError, SigningError};
use crate::mirror::{relays, store, Family, Mirror, RunError, Runner};

/// Snapshot name that follows the newest published snapshot.
pub const CURRENT: &str = "current";
/// Name of the mirror signing key on agents:
/// `monitorflow-archive.asc` (apt) or `RPM-GPG-KEY-monitorflow-archive`.
pub const KEY_NAME: &str = "archive";
/// Most mirrors in one spec.
pub const MAX_MIRRORS: usize = 32;
/// Most addresses in `replaces`, as the agent takes them.
const MAX_REPLACES: usize = 64;

/// A mirror and the snapshot a server is pointed at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selected {
    pub mirror: Mirror,
    /// A published snapshot's name, or [`CURRENT`].
    pub snapshot: String,
}

/// The public half of the mirror signing key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveKey {
    pub fingerprint: String,
    pub armored: String,
}

#[derive(Debug, thiserror::Error)]
pub enum KeyLookupError {
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error(transparent)]
    Signing(#[from] SigningError),
    #[error(transparent)]
    Run(#[from] RunError),
    #[error("cannot read the public signing key: {0}")]
    Io(#[from] std::io::Error),
}

/// The base URL an agent reaches the `selected` mirrors at, without the
/// trailing slash: the mirror URL of `relay`, the relay the agent connects
/// through, when it holds every selected snapshot (ADR-0037); otherwise
/// the server's `mirror_public_url`. `None` when neither applies.
pub fn base_url(
    public_url: Option<&str>,
    relay: Option<&relays::Served>,
    selected: &[Selected],
) -> Option<String> {
    if let Some(relay) = relay.filter(|relay| {
        selected
            .iter()
            .all(|s| relay.holds(s.mirror.family, &s.mirror.name, &s.snapshot))
    }) {
        return Some(relay.url.trim_end_matches('/').to_owned());
    }
    public_url.map(|url| url.trim_end_matches('/').to_owned())
}

/// The OS family a mirror family serves, as in `servers.os_family`.
pub(crate) fn os_family(family: Family) -> &'static str {
    match family {
        Family::Apt => "debian",
        Family::Dnf => "rhel",
    }
}

/// The spec pointing a server of `server_os_family` at `selected`, signed
/// by `key`. Errors say why in one line, for the API.
pub fn build(
    base_url: &str,
    mode: Mode,
    server_os_family: &str,
    selected: &[Selected],
    key: &ArchiveKey,
) -> Result<ConfigureSources, String> {
    let Some(first) = selected.first() else {
        return Err("at least one mirror is needed".into());
    };
    if selected.len() > MAX_MIRRORS {
        return Err(format!("at most {MAX_MIRRORS} mirrors"));
    }
    let family = first.mirror.family;
    for (i, s) in selected.iter().enumerate() {
        if s.mirror.family != family {
            return Err("all mirrors must be of the same family".into());
        }
        if selected[..i].iter().any(|o| o.mirror.id == s.mirror.id) {
            return Err(format!("mirror `{}` is repeated", s.mirror.name));
        }
    }
    if os_family(family) != server_os_family {
        return Err(format!(
            "{} mirrors cannot serve a {server_os_family} server",
            family.as_str()
        ));
    }
    let mut spec = ConfigureSources {
        mirror_base_url: base_url.trim_end_matches('/').to_owned(),
        mode: mode as i32,
        keys: vec![SigningKey {
            name: KEY_NAME.into(),
            armored: key.armored.clone(),
            fingerprint: key.fingerprint.clone(),
        }],
        ..ConfigureSources::default()
    };
    match family {
        Family::Apt => {
            spec.family = ProtoFamily::Apt as i32;
            // No architectures: apt's own, so a host whose architecture
            // was not mirrored fails the post-check instead of silently
            // getting no packages.
            spec.apt = selected
                .iter()
                .map(|s| AptRepository {
                    mirror: s.mirror.name.clone(),
                    snapshot: s.snapshot.clone(),
                    suite: s.mirror.distribution.clone(),
                    components: s.mirror.components.clone(),
                    architectures: Vec::new(),
                })
                .collect();
        }
        Family::Dnf => {
            spec.family = ProtoFamily::Dnf as i32;
            spec.dnf = selected
                .iter()
                .map(|s| DnfRepository {
                    mirror: s.mirror.name.clone(),
                    snapshot: s.snapshot.clone(),
                    repo_id: s.mirror.name.clone(),
                    name: format!("MonitorFlow {} ({})", s.mirror.name, s.snapshot),
                    gpgcheck: None,
                })
                .collect();
        }
    }
    if mode == Mode::Replace {
        spec.replaces = replaces(
            selected
                .iter()
                .map(|s| (s.mirror.name.as_str(), Some(s.mirror.upstream_url.as_str()))),
        )?;
    }
    Ok(spec)
}

/// The addresses `mirrors`, by name and upstream URL, stand in for
/// (ADR-0228): each upstream and, for a mirror of the catalog, every
/// address of its distribution. Sorted, without repeats. An upstream the
/// agent would not take as a prefix is left out.
pub fn replaces<'a>(
    mirrors: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
) -> Result<Vec<String>, String> {
    let mut addresses = BTreeSet::new();
    for (name, upstream) in mirrors {
        if let Some(url) = upstream.filter(|url| prefix_ok(url)) {
            addresses.insert(url.trim_end_matches('/').to_owned());
        }
        addresses.extend(catalog::replaced(name).into_iter().map(str::to_owned));
    }
    if addresses.len() > MAX_REPLACES {
        return Err(format!(
            "these mirrors stand in for more than {MAX_REPLACES} addresses"
        ));
    }
    Ok(addresses.into_iter().collect())
}

/// An http(s) URL the agent compares as a prefix: an ASCII host, no
/// query, no space, at most 512 bytes.
fn prefix_ok(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or_default();
    url.len() <= 512
        && !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-[]:".contains(c))
        && !url.contains(|c: char| c.is_whitespace() || c.is_control() || "?#@".contains(c))
}

/// `payload`, a `configure_sources` spec, with the addresses of its
/// mirrors when it is in `replace` mode without them: a payload made
/// before ADR-0228, sent again by a campaign, so the server does not lose
/// its third-party repositories again. Any other payload is returned as
/// it is.
pub async fn with_replaces(
    conn: &mut PgConnection,
    payload: Vec<u8>,
) -> Result<Vec<u8>, sqlx::Error> {
    let names = match ConfigureSources::decode(payload.as_slice()) {
        Ok(spec) if spec.mode() == Mode::Replace && spec.replaces.is_empty() => spec
            .apt
            .into_iter()
            .map(|r| r.mirror)
            .chain(spec.dnf.into_iter().map(|r| r.mirror)),
        _ => return Ok(payload),
    };
    let mut upstreams = HashMap::new();
    for name in names {
        if let Some(mirror) = store::by_name(&mut *conn, &name).await? {
            upstreams.insert(name, mirror.upstream_url);
        }
    }
    Ok(fill_replaces(payload, |name| upstreams.get(name).cloned()))
}

/// [`with_replaces`], with `upstream` giving a mirror's upstream URL by
/// name.
fn fill_replaces(payload: Vec<u8>, upstream: impl Fn(&str) -> Option<String>) -> Vec<u8> {
    let Ok(mut spec) = ConfigureSources::decode(payload.as_slice()) else {
        return payload;
    };
    if spec.mode() != Mode::Replace || !spec.replaces.is_empty() {
        return payload;
    }
    let names: Vec<&str> = spec
        .apt
        .iter()
        .map(|r| r.mirror.as_str())
        .chain(spec.dnf.iter().map(|r| r.mirror.as_str()))
        .collect();
    let upstreams: Vec<Option<String>> = names.iter().map(|name| upstream(name)).collect();
    match replaces(
        names
            .iter()
            .copied()
            .zip(upstreams.iter().map(Option::as_deref)),
    ) {
        Ok(addresses) if !addresses.is_empty() => {
            spec.replaces = addresses;
            spec.encode_to_vec()
        }
        _ => payload,
    }
}

/// The mirror `name` with `snapshot` checked: published, or [`CURRENT`]
/// with at least one published snapshot. `Ok(Err(reason))` when it cannot
/// be used.
pub async fn select(
    db: impl PgExecutor<'_> + Copy,
    name: &str,
    snapshot: &str,
) -> Result<Result<Selected, String>, sqlx::Error> {
    let Some(mirror) = store::by_name(db, name).await? else {
        return Ok(Err(format!("no mirror named `{}`", name.escape_debug())));
    };
    let published = if snapshot == CURRENT {
        store::latest_published(db, mirror.id).await?.is_some()
    } else {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM mirror_snapshots
             WHERE mirror_id = $1 AND name = $2 AND state = 'published'",
        )
        .bind(mirror.id)
        .bind(snapshot)
        .fetch_one(db)
        .await?
            > 0
    };
    if !published {
        return Ok(Err(format!(
            "mirror `{}` has no published snapshot `{}`",
            mirror.name,
            snapshot.escape_debug()
        )));
    }
    Ok(Ok(Selected {
        mirror,
        snapshot: snapshot.to_owned(),
    }))
}

/// The signing key's fingerprint from the mirror GNUPGHOME and its public
/// half from `keys/`, exported first when missing.
pub async fn archive_key(
    runner: &dyn Runner,
    layout: &Layout,
) -> Result<ArchiveKey, KeyLookupError> {
    let list = signing::list_secret_keys();
    let colons = runner.run(&list).await?.check(&list)?.stdout;
    let fingerprint = signing::the_key(&colons)?;
    let path = layout.public_key();
    let armored = match tokio::fs::read_to_string(&path).await {
        Ok(armored) => armored,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            signing::export(runner, layout).await?;
            tokio::fs::read_to_string(&path).await?
        }
        Err(error) => return Err(error.into()),
    };
    Ok(ArchiveKey {
        fingerprint,
        armored,
    })
}

#[cfg(test)]
mod tests {
    use monitorflow_common::time::Timestamp;
    use uuid::Uuid;

    use super::*;

    fn mirror(name: &str, family: Family) -> Mirror {
        Mirror {
            id: Uuid::new_v4(),
            name: name.into(),
            family,
            upstream_url: "https://deb.debian.org/debian".into(),
            distribution: if family == Family::Apt {
                "bookworm".into()
            } else {
                String::new()
            },
            components: if family == Family::Apt {
                vec!["main".into(), "contrib".into()]
            } else {
                Vec::new()
            },
            architectures: vec!["amd64".into()],
            sync_interval_s: None,
            auto_snapshot: true,
            mode: Default::default(),
            created_at: Timestamp::now(),
            deleting_at: None,
            delete_error: None,
        }
    }

    fn selected(mirror: Mirror, snapshot: &str) -> Selected {
        Selected {
            mirror,
            snapshot: snapshot.into(),
        }
    }

    fn key() -> ArchiveKey {
        ArchiveKey {
            fingerprint: "AAAA".into(),
            armored: "-----BEGIN PGP PUBLIC KEY BLOCK-----".into(),
        }
    }

    #[test]
    fn apt_and_dnf_specs_follow_the_mirrors() {
        let spec = build(
            "http://mf.example:7480/",
            Mode::Replace,
            "debian",
            &[selected(mirror("debian-12", Family::Apt), "current")],
            &key(),
        )
        .unwrap();
        assert_eq!(spec.mirror_base_url, "http://mf.example:7480");
        assert_eq!(spec.family, ProtoFamily::Apt as i32);
        assert_eq!(spec.mode, Mode::Replace as i32);
        assert_eq!(
            spec.apt,
            [AptRepository {
                mirror: "debian-12".into(),
                snapshot: "current".into(),
                suite: "bookworm".into(),
                components: vec!["main".into(), "contrib".into()],
                architectures: Vec::new(),
            }]
        );
        assert!(spec.dnf.is_empty());
        assert_eq!(spec.keys.len(), 1);
        assert_eq!(spec.keys[0].name, KEY_NAME);
        assert_eq!(spec.keys[0].fingerprint, "AAAA");
        // Replace mode names Debian's addresses, for its upstream and as
        // the catalog's distribution.
        assert!(spec
            .replaces
            .contains(&"https://*.debian.org/debian".to_owned()));
        assert!(spec.replaces.contains(&"cdrom:".to_owned()));
        assert!(spec.replaces.is_sorted());

        let spec = build(
            "https://mf.example",
            Mode::Add,
            "rhel",
            &[
                selected(mirror("rocky-9-baseos", Family::Dnf), "20261024T000000Z"),
                selected(mirror("rocky-9-appstream", Family::Dnf), "current"),
            ],
            &key(),
        )
        .unwrap();
        assert_eq!(spec.family, ProtoFamily::Dnf as i32);
        assert_eq!(spec.mode, Mode::Add as i32);
        assert_eq!(spec.dnf.len(), 2);
        assert_eq!(spec.dnf[0].repo_id, "rocky-9-baseos");
        assert_eq!(spec.dnf[0].snapshot, "20261024T000000Z");
        assert_eq!(spec.dnf[0].gpgcheck, None);
        assert!(spec.apt.is_empty());
        // Add mode keeps every source: no addresses.
        assert!(spec.replaces.is_empty());
    }

    #[test]
    fn a_mirror_outside_the_catalog_replaces_its_upstream() {
        let own = |url: &'static str| move |_: &str| Some(url.to_owned());
        let names = |upstream: Option<&str>| replaces([("vendor", upstream)]).unwrap();
        assert_eq!(
            names(Some("https://apt.example.com/vendor/")),
            ["https://apt.example.com/vendor"]
        );
        assert!(names(Some("https://ex ample.com/x")).is_empty());
        assert!(names(Some("https://bücher.example/x")).is_empty());
        assert!(names(None).is_empty());

        // A payload of before ADR-0228 gets its addresses when sent again.
        let old = ConfigureSources {
            mode: Mode::Replace as i32,
            apt: vec![AptRepository {
                mirror: "vendor".into(),
                ..AptRepository::default()
            }],
            ..ConfigureSources::default()
        };
        let filled = fill_replaces(old.encode_to_vec(), own("http://apt.example.com/v"));
        let filled = ConfigureSources::decode(filled.as_slice()).unwrap();
        assert_eq!(filled.replaces, ["http://apt.example.com/v"]);
        assert_eq!(filled.apt, old.apt);
        // Add mode, one that has them, or nothing known: as it was.
        let add = ConfigureSources {
            mode: Mode::Add as i32,
            ..old.clone()
        }
        .encode_to_vec();
        assert_eq!(fill_replaces(add.clone(), own("http://a.example")), add);
        let done = filled.encode_to_vec();
        assert_eq!(fill_replaces(done.clone(), own("http://b.example")), done);
        let unknown = old.encode_to_vec();
        assert_eq!(fill_replaces(unknown.clone(), |_| None), unknown);
        assert_eq!(fill_replaces(vec![0xff], |_| None), [0xff]);
    }

    #[test]
    fn mismatched_or_repeated_mirrors_are_refused() {
        let apt = mirror("debian-12", Family::Apt);
        let dnf = mirror("rocky-9", Family::Dnf);
        let refused = |os: &str, list: &[Selected]| {
            build("http://m", Mode::Replace, os, list, &key()).unwrap_err()
        };
        assert!(refused("debian", &[]).contains("at least one"));
        assert!(refused(
            "debian",
            &[
                selected(apt.clone(), "current"),
                selected(dnf.clone(), "current")
            ]
        )
        .contains("same family"));
        assert!(refused(
            "debian",
            &[selected(apt.clone(), "current"), selected(apt.clone(), "x")]
        )
        .contains("repeated"));
        assert_eq!(
            refused("rhel", &[selected(apt, "current")]),
            "apt mirrors cannot serve a rhel server"
        );
        let many: Vec<_> = (0..=MAX_MIRRORS)
            .map(|i| selected(mirror(&format!("m{i}"), Family::Dnf), "current"))
            .collect();
        assert!(refused("rhel", &many).contains("at most"));
    }

    #[test]
    fn the_relay_url_is_used_when_the_relay_holds_every_snapshot() {
        let public = Some("http://mf.example:7480/");
        let debian = selected(mirror("debian-12", Family::Apt), "current");
        let security = selected(mirror("debian-12-security", Family::Apt), "s1");
        assert_eq!(base_url(None, None, std::slice::from_ref(&debian)), None);
        assert_eq!(
            base_url(public, None, std::slice::from_ref(&debian)).as_deref(),
            Some("http://mf.example:7480")
        );
        let relay = relays::Served {
            url: "http://relay.example:7480".into(),
            mirrors: vec![relays::ServedMirror {
                family: Family::Apt,
                name: "debian-12".into(),
                current: Some("s2".into()),
                snapshots: vec!["s1".into(), "s2".into()],
            }],
        };
        let base = |list: &[Selected]| base_url(public, Some(&relay), list);
        assert_eq!(
            base(std::slice::from_ref(&debian)).as_deref(),
            Some("http://relay.example:7480")
        );
        assert_eq!(
            base(&[selected(mirror("debian-12", Family::Apt), "s1")]).as_deref(),
            Some("http://relay.example:7480")
        );
        // A snapshot or a mirror the relay lacks: the server for all.
        for list in [
            vec![selected(mirror("debian-12", Family::Apt), "s3")],
            vec![debian.clone(), security],
            vec![selected(mirror("debian-12", Family::Dnf), "current")],
        ] {
            assert_eq!(base(&list).as_deref(), Some("http://mf.example:7480"));
        }
        // Without a server URL, the relay alone.
        assert_eq!(
            base_url(None, Some(&relay), &[debian]).as_deref(),
            Some("http://relay.example:7480")
        );
    }
}
