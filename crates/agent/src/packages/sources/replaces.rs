//! The addresses a `replace` spec stands in for (ADR-0228): URL prefixes
//! the server sends with the spec, so that only the host's entries of the
//! mirrored distribution are switched off and third-party repositories
//! stay.
//!
//! `http` and `https` are one. The host is compared without case, user or
//! port; a host written `*.debian.org` matches `debian.org` and every name
//! under it. The path matches whole segments: `/debian` matches `/debian/`
//! and `/debian/dists`, not `/debian-security`; a query (`?arch=…`) is not
//! part of it. A bare scheme like `cdrom:` matches every URI of that
//! scheme. Nothing here is ever written to a file.

/// Most addresses in one spec.
const MAX_PREFIXES: usize = 64;
/// Longest address, in bytes.
const MAX_LEN: usize = 512;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Replaces {
    /// As given, sorted and without repeats: what the backup's manifest
    /// records.
    pub given: Vec<String>,
    prefixes: Vec<Prefix>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Prefix {
    Web {
        host: String,
        /// `*.host`: the host and every name under it.
        wildcard: bool,
        /// Without the trailing slash; empty for the whole host.
        path: String,
    },
    /// Every URI of this scheme, lowercase.
    Scheme(String),
}

impl Replaces {
    pub fn parse(values: &[String]) -> Result<Self, String> {
        if values.len() > MAX_PREFIXES {
            return Err(format!("replaces lists at most {MAX_PREFIXES} addresses"));
        }
        let mut given = values.to_vec();
        given.sort();
        given.dedup();
        let prefixes = given
            .iter()
            .map(|value| {
                Prefix::parse(value).ok_or_else(|| {
                    format!("replaces `{}` is not a URL prefix", value.escape_debug())
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { given, prefixes })
    }

    pub fn is_empty(&self) -> bool {
        self.prefixes.is_empty()
    }

    /// Whether the source at `uri` is at one of these addresses.
    pub fn matches(&self, uri: &str) -> bool {
        let Some((scheme, rest)) = scheme(uri) else {
            return false;
        };
        let web = matches!(scheme.as_str(), "http" | "https")
            .then(|| authority_and_path(rest))
            .flatten();
        self.prefixes.iter().any(|prefix| match (prefix, &web) {
            (Prefix::Scheme(wanted), _) => *wanted == scheme,
            (
                Prefix::Web {
                    host,
                    wildcard,
                    path,
                },
                Some((uri_host, uri_path)),
            ) => {
                let host_ok = uri_host == host
                    || (*wildcard
                        && uri_host
                            .strip_suffix(host.as_str())
                            .is_some_and(|sub| sub.ends_with('.')));
                let path_ok = path.is_empty()
                    || uri_path == path
                    || uri_path
                        .strip_prefix(path.as_str())
                        .is_some_and(|rest| rest.starts_with('/'));
                host_ok && path_ok
            }
            (Prefix::Web { .. }, None) => false,
        })
    }
}

impl Prefix {
    fn parse(value: &str) -> Option<Self> {
        if value.is_empty()
            || value.len() > MAX_LEN
            || value.contains(|c: char| c.is_whitespace() || c.is_control() || "?#".contains(c))
        {
            return None;
        }
        let (scheme, rest) = scheme(value)?;
        if !matches!(scheme.as_str(), "http" | "https") {
            return rest.is_empty().then_some(Self::Scheme(scheme));
        }
        let (host, path) = authority_and_path(rest)?;
        let (wildcard, host) = match host.strip_prefix("*.") {
            Some(domain) => (true, domain.to_owned()),
            None => (false, host),
        };
        let host_ok = !host.is_empty()
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-[]:".contains(c));
        host_ok.then(|| Self::Web {
            host,
            wildcard,
            path: path.to_owned(),
        })
    }
}

/// The lowercase scheme of `uri` and what follows its `:`.
fn scheme(uri: &str) -> Option<(String, &str)> {
    let (scheme, rest) = uri.split_once(':')?;
    let ok = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c));
    ok.then(|| (scheme.to_ascii_lowercase(), rest))
}

/// `//user@host:port/path?query` as the lowercase host, without user or
/// port, and the path without its trailing slashes.
fn authority_and_path(rest: &str) -> Option<(String, &str)> {
    let rest = rest.strip_prefix("//")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = match host.find(']') {
        // `[2001:db8::1]:80`
        Some(close) if host.starts_with('[') => &host[..=close],
        _ => host.split(':').next().unwrap_or(host),
    };
    let path = &tail[..tail.find(['?', '#']).unwrap_or(tail.len())];
    Some((host.to_ascii_lowercase(), path.trim_end_matches('/')))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replaces(values: &[&str]) -> Replaces {
        Replaces::parse(&values.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn prefixes_match_whole_segments_whatever_the_scheme_or_port() {
        let debian = replaces(&["https://deb.debian.org/debian"]);
        for uri in [
            "http://deb.debian.org/debian",
            "https://deb.debian.org/debian/",
            "http://DEB.debian.org:80/debian/dists/bookworm",
            "http://user@deb.debian.org/debian",
        ] {
            assert!(debian.matches(uri), "{uri}");
        }
        for uri in [
            "http://deb.debian.org/debian-security",
            "http://deb.debian.org/",
            "http://ftp.debian.org/debian",
            "ftp://deb.debian.org/debian",
            "deb.debian.org/debian",
        ] {
            assert!(!debian.matches(uri), "{uri}");
        }
    }

    #[test]
    fn a_wildcard_host_takes_the_domain_and_the_names_under_it() {
        let ubuntu = replaces(&["http://*.archive.ubuntu.com/ubuntu"]);
        assert!(ubuntu.matches("http://archive.ubuntu.com/ubuntu"));
        assert!(ubuntu.matches("http://fr.archive.ubuntu.com/ubuntu/"));
        assert!(ubuntu.matches("http://eu-west-1.ec2.archive.ubuntu.com/ubuntu"));
        assert!(!ubuntu.matches("http://evilarchive.ubuntu.com/ubuntu"));
        assert!(!ubuntu.matches("http://ppa.launchpadcontent.net/x/ubuntu"));
    }

    #[test]
    fn a_host_alone_takes_every_path_and_a_query_is_not_the_path() {
        let rocky = replaces(&[
            "https://mirrors.rockylinux.org/mirrorlist",
            "http://security.debian.org",
        ]);
        assert!(rocky.matches(
            "https://mirrors.rockylinux.org/mirrorlist?arch=$basearch&repo=BaseOS-$releasever"
        ));
        assert!(rocky.matches("http://security.debian.org/"));
        assert!(rocky.matches("http://security.debian.org/debian-security"));
        assert!(!rocky.matches("https://mirrors.fedoraproject.org/metalink?repo=epel-9"));
    }

    #[test]
    fn a_bare_scheme_takes_every_uri_of_it() {
        let cdrom = replaces(&["cdrom:"]);
        assert!(cdrom.matches("cdrom:[Debian GNU/Linux 12.5.0 _Bookworm_]/"));
        assert!(!cdrom.matches("http://cdrom.example/debian"));
    }

    #[test]
    fn values_are_sorted_and_invalid_ones_refused() {
        let parsed = replaces(&[
            "https://b.example",
            "https://a.example",
            "https://b.example",
        ]);
        assert_eq!(parsed.given, ["https://a.example", "https://b.example"]);
        assert!(Replaces::parse(&[]).unwrap().is_empty());
        for bad in [
            "",
            "deb.debian.org/debian",
            "https://",
            "https://exa mple.org",
            "https://example.org/x?y",
            "https://ex*ample.org",
            "cdrom:x",
            "https://example.org\n",
        ] {
            let error = Replaces::parse(&[bad.to_owned()]).unwrap_err();
            assert!(error.contains("not a URL prefix"), "{bad}: {error}");
        }
        let many: Vec<String> = (0..=MAX_PREFIXES)
            .map(|i| format!("https://m{i}.example"))
            .collect();
        assert!(Replaces::parse(&many).unwrap_err().contains("at most"));
    }
}
