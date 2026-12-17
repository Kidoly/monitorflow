//! The addresses of a scan (ADR-0154): IP addresses, CIDR blocks and
//! ranges, expanded to at most [`MAX_ADDRESSES`]. Never DNS names: what a
//! name resolves to is not what the person read.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Most addresses one scan tries: a /22.
pub const MAX_ADDRESSES: usize = 1024;
/// Most entries in a scan's list.
pub const MAX_ENTRIES: usize = 64;
/// The ports a scan tries when not told: remote access, web, file
/// sharing and Windows management.
pub const DEFAULT_PORTS: [u16; 11] = [22, 23, 80, 135, 139, 443, 445, 3389, 5985, 8080, 8443];
/// Most ports a scan tries.
pub const MAX_PORTS: usize = 32;

/// Why an address may not be scanned, or `None` when it may.
fn refused(ip: IpAddr) -> Option<&'static str> {
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_loopback() {
                Some("a loopback address")
            } else if v4.is_multicast() || v4 == Ipv4Addr::BROADCAST {
                Some("a multicast or broadcast address")
            } else if v4.is_unspecified() {
                Some("the unspecified address")
            } else if v4.is_link_local() {
                Some("a link-local address")
            } else {
                None
            }
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return refused(IpAddr::V4(v4));
            }
            if v6.is_loopback() {
                Some("a loopback address")
            } else if v6.is_multicast() {
                Some("a multicast address")
            } else if v6.is_unspecified() {
                Some("the unspecified address")
            } else if v6.segments()[0] & 0xffc0 == 0xfe80 {
                Some("a link-local address")
            } else {
                None
            }
        }
    }
}

fn too_many() -> String {
    format!("a scan tries at most {MAX_ADDRESSES} addresses, a /22")
}

/// The hosts one entry stands for, whatever their number.
struct Span {
    v4: bool,
    /// The first and last host, as integers.
    first: u128,
    last: u128,
    /// For a block: its base and how many bits its addresses take.
    block: Option<(IpAddr, u32)>,
    /// A lone address, neither block nor range.
    single: bool,
}

const fn number(ip: IpAddr) -> u128 {
    match ip {
        IpAddr::V4(v4) => v4.to_bits() as u128,
        IpAddr::V6(v6) => v6.to_bits(),
    }
}

fn address(v4: bool, n: u128) -> IpAddr {
    if v4 {
        // A v4 span never holds more than 32 bits.
        IpAddr::V4(Ipv4Addr::from(n as u32))
    } else {
        IpAddr::V6(Ipv6Addr::from(n))
    }
}

/// Reads one entry: a block, a range or an address. The error is for the
/// client.
fn span(entry: &str) -> Result<Span, String> {
    let quoted = entry.escape_debug();
    if let Some((base, prefix)) = entry.split_once('/') {
        let base: IpAddr = base
            .trim()
            .parse()
            .map_err(|_| format!("`{quoted}` is not an IP address block like 192.168.1.0/24"))?;
        let bits = if base.is_ipv4() { 32 } else { 128 };
        let prefix: u32 = prefix
            .trim()
            .parse()
            .ok()
            .filter(|p| *p <= bits)
            .ok_or_else(|| format!("`{quoted}`: the prefix must be 0 to {bits}"))?;
        let size_bits = bits - prefix;
        // The offsets inside the block: all ones over its size.
        let inside = u128::MAX.checked_shr(128 - size_bits).unwrap_or(0);
        let first = number(base) & !inside;
        // Network and broadcast addresses of IPv4 blocks are not hosts.
        let edges = u128::from(base.is_ipv4() && prefix < 31);
        return Ok(Span {
            v4: base.is_ipv4(),
            first: first + edges,
            last: first + inside - edges,
            block: Some((base, size_bits)),
            single: false,
        });
    }
    if let Some((from, to)) = entry.split_once('-') {
        let start: IpAddr = from
            .trim()
            .parse()
            .map_err(|_| format!("`{quoted}` is not a range like 192.168.1.10-50"))?;
        let to = to.trim();
        let end: IpAddr = match (start, to.parse::<u8>()) {
            (IpAddr::V4(v4), Ok(last)) => {
                let o = v4.octets();
                IpAddr::V4(Ipv4Addr::new(o[0], o[1], o[2], last))
            }
            _ => to
                .parse()
                .map_err(|_| format!("`{quoted}` is not a range like 192.168.1.10-50"))?,
        };
        if start.is_ipv4() != end.is_ipv4() {
            return Err(format!("`{quoted}` mixes IPv4 and IPv6"));
        }
        let (a, b) = (number(start), number(end));
        if b < a {
            return Err(format!("`{quoted}` ends before it starts"));
        }
        return Ok(Span {
            v4: start.is_ipv4(),
            first: a,
            last: b,
            block: None,
            single: false,
        });
    }
    let ip: IpAddr = entry
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse()
        .map_err(|_| {
            format!("`{quoted}` is not an IP address: a scan takes addresses, blocks and ranges, never names")
        })?;
    Ok(Span {
        v4: ip.is_ipv4(),
        first: number(ip),
        last: number(ip),
        block: None,
        single: true,
    })
}

/// Adds the addresses of one entry to `out`.
fn expand_one(entry: &str, out: &mut BTreeSet<IpAddr>) -> Result<(), String> {
    let quoted = entry.escape_debug();
    let span = span(entry)?;
    match span.block {
        Some((_, size_bits)) if size_bits > 10 => return Err(too_many()),
        Some((base, _)) => {
            if let Some(why) = refused(base) {
                return Err(format!("`{quoted}` is {why}, which is never scanned"));
            }
        }
        None if span.single => {
            let ip = address(span.v4, span.first);
            if let Some(why) = refused(ip) {
                return Err(format!("`{quoted}` is {why}, which is never scanned"));
            }
            out.insert(ip);
            return Ok(());
        }
        None if span.last - span.first >= MAX_ADDRESSES as u128 => return Err(too_many()),
        None => {}
    }
    let hosts: Vec<IpAddr> = (span.first..=span.last)
        .map(|n| address(span.v4, n))
        .collect();
    // The base alone is not enough: `0.0.0.1/31` holds 0.0.0.0.
    if let Some(why) = hosts.iter().find_map(|ip| refused(*ip)) {
        return Err(format!("`{quoted}` holds {why}, which is never scanned"));
    }
    out.extend(hosts);
    Ok(())
}

/// How many addresses `entries` stand for, overlaps counted once, past
/// [`MAX_ADDRESSES`] too: what [`expand`] would return were there no
/// limit. `None` when an entry does not read.
pub fn count(entries: &[String]) -> Option<u128> {
    let mut spans = entries
        .iter()
        .map(|e| e.trim())
        .filter(|e| !e.is_empty())
        .map(|e| span(e).ok().map(|s| (s.v4, s.first, s.last)))
        .collect::<Option<Vec<_>>>()?;
    spans.sort_unstable();
    let mut total: u128 = 0;
    let mut end: Option<(bool, u128)> = None;
    for (v4, first, last) in spans {
        let from = match end {
            Some((family, e)) if family == v4 && first <= e => {
                if last <= e {
                    continue;
                }
                e + 1
            }
            _ => first,
        };
        total = total.saturating_add(last - from).saturating_add(1);
        end = Some((v4, last));
    }
    Some(total)
}

/// Checks `entries` and returns them trimmed, with every address they
/// stand for, sorted. The error is for the client.
pub fn expand(entries: &[String]) -> Result<(Vec<String>, Vec<IpAddr>), String> {
    let entries: Vec<String> = entries
        .iter()
        .map(|e| e.trim().to_owned())
        .filter(|e| !e.is_empty())
        .collect();
    if entries.is_empty() {
        return Err("`targets` must name at least one address, block or range".into());
    }
    if entries.len() > MAX_ENTRIES {
        return Err(format!("`targets` holds at most {MAX_ENTRIES} entries"));
    }
    let mut out = BTreeSet::new();
    for entry in &entries {
        if entry.len() > 100 || entry.chars().any(char::is_control) {
            return Err("an entry of `targets` is too long".into());
        }
        expand_one(entry, &mut out)?;
        if out.len() > MAX_ADDRESSES {
            return Err(too_many());
        }
    }
    Ok((entries, out.into_iter().collect()))
}

/// Checks the ports to try: 1 to 65535, at most [`MAX_PORTS`], sorted
/// without repeats; [`DEFAULT_PORTS`] when `None`.
pub fn ports(ports: Option<&[u16]>) -> Result<Vec<u16>, String> {
    let Some(ports) = ports else {
        return Ok(DEFAULT_PORTS.to_vec());
    };
    let set: BTreeSet<u16> = ports.iter().copied().collect();
    if set.contains(&0) {
        return Err("`ports` must be between 1 and 65535".into());
    }
    if set.len() > MAX_PORTS {
        return Err(format!("`ports` holds at most {MAX_PORTS} ports"));
    }
    Ok(set.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(entries: &[&str]) -> Result<Vec<IpAddr>, String> {
        let entries: Vec<String> = entries.iter().map(|e| (*e).to_owned()).collect();
        expand(&entries).map(|(_, ips)| ips)
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn blocks_leave_out_network_and_broadcast() {
        let ips = of(&["192.0.2.0/24"]).unwrap();
        assert_eq!(ips.len(), 254);
        assert_eq!(ips[0], ip("192.0.2.1"));
        assert_eq!(ips[253], ip("192.0.2.254"));
        // A base inside the block counts from the block's start.
        assert_eq!(
            of(&["192.0.2.77/30"]).unwrap(),
            [ip("192.0.2.77"), ip("192.0.2.78")]
        );
        assert_eq!(of(&["192.0.2.8/31"]).unwrap().len(), 2);
        assert_eq!(of(&["192.0.2.8/32"]).unwrap(), [ip("192.0.2.8")]);
        assert_eq!(of(&["10.0.0.0/22"]).unwrap().len(), 1022);
        assert_eq!(of(&["2001:db8::/120"]).unwrap().len(), 256);
    }

    #[test]
    fn ranges_and_lists() {
        let ips = of(&["192.0.2.10-12", " 192.0.2.12 ", "192.0.2.250-198.51.100.1"]);
        let err = ips.unwrap_err();
        assert!(err.contains("at most"), "{err}");
        let ips = of(&["192.0.2.10-12", "192.0.2.12", "198.51.100.5"]).unwrap();
        assert_eq!(
            ips,
            [
                ip("192.0.2.10"),
                ip("192.0.2.11"),
                ip("192.0.2.12"),
                ip("198.51.100.5")
            ]
        );
        assert_eq!(of(&["192.0.2.254-198.51.100.0"]).unwrap_err(), too_many());
        assert_eq!(of(&["2001:db8::1-2001:db8::3"]).unwrap().len(), 3);
        assert_eq!(of(&["[2001:db8::9]"]).unwrap(), [ip("2001:db8::9")]);
    }

    #[test]
    fn blocks_at_the_end_of_the_space() {
        assert_eq!(
            of(&["255.255.255.252/30"]).unwrap(),
            [ip("255.255.255.253"), ip("255.255.255.254")]
        );
    }

    #[test]
    fn what_is_refused() {
        for bad in [
            &[][..],
            &["  "],
            &["printer.lan"],
            &["192.0.2.0/21"],
            &["10.0.0.0/8"],
            &["2001:db8::/64"],
            &["192.0.2.0/33"],
            &["192.0.2.20-10"],
            &["192.0.2.1-2001:db8::1"],
            &["127.0.0.1"],
            &["127.0.0.0/24"],
            &["224.0.0.1"],
            &["169.254.1.1"],
            &["0.0.0.0"],
            &["::1"],
            &["fe80::1"],
            &["::ffff:127.0.0.1"],
            &["255.255.255.255"],
            &["10.0.0.0/22", "10.1.0.0/24"],
            // Blocks whose first address is fine but that hold others.
            &["0.0.0.1/31"],
            &["255.255.255.254/31"],
            &["::2/126"],
            &["::ffff:0.0.0.1/127"],
        ] {
            assert!(of(bad).is_err(), "{bad:?}");
        }
        let many: Vec<String> = (0..65).map(|i| format!("192.0.2.{i}")).collect();
        assert!(expand(&many).is_err());
    }

    #[test]
    fn counts_past_the_limit_and_overlaps_once() {
        let n =
            |entries: &[&str]| count(&entries.iter().map(|e| (*e).to_owned()).collect::<Vec<_>>());
        assert_eq!(n(&["192.0.2.0/24"]), Some(254));
        assert_eq!(n(&["10.0.0.0/8"]), Some(16_777_214));
        assert_eq!(
            n(&["192.0.2.0/24", "192.0.2.10-20", " 192.0.2.5 "]),
            Some(254)
        );
        assert_eq!(n(&["192.0.2.0/31", "2001:db8::/126"]), Some(6));
        assert_eq!(n(&["2001:db8::/64"]), Some(1 << 64));
        assert_eq!(n(&["::/0", "2001:db8::1"]), Some(u128::MAX));
        assert_eq!(n(&["printer.lan"]), None);
        // What expand takes, it counts the same.
        let entries = vec!["192.0.2.0/28".to_owned(), "192.0.2.10-40".to_owned()];
        assert_eq!(
            count(&entries),
            Some(expand(&entries).unwrap().1.len() as u128)
        );
    }

    #[test]
    fn ports_are_checked() {
        assert_eq!(ports(None).unwrap(), DEFAULT_PORTS);
        assert_eq!(ports(Some(&[443, 22, 443])).unwrap(), [22, 443]);
        assert!(ports(Some(&[])).unwrap().is_empty());
        assert!(ports(Some(&[0])).is_err());
        let many: Vec<u16> = (1..=33).collect();
        assert!(ports(Some(&many)).is_err());
    }
}
