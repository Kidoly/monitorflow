//! The networks a site's servers and devices are on, to suggest what a
//! network scan of the site could cover (ADR-0154): the blocks of the
//! addresses agents report for their interfaces in their inventory
//! (ADR-0187), and those around devices' addresses. Private IPv4 only,
//! never larger than one scan covers.

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;

use serde::Serialize;

/// The largest block one scan covers: a /22 (see [`super::targets::MAX_ADDRESSES`]).
pub const WIDEST: u8 = 22;
/// The prefix taken when it is not known: Windows agents report
/// addresses without one, devices have a single address.
pub const ASSUMED: u8 = 24;
/// Most networks listed.
pub const MAX_NETWORKS: usize = 20;
/// Most names given for one network.
const MAX_NAMES: usize = 3;

/// Interfaces of containers and virtual bridges: their networks are on
/// the host only, nothing a scan of the site should try.
const VIRTUAL: [&str; 11] = [
    "lo", "docker", "br-", "veth", "virbr", "cni", "flannel", "cali", "vxlan", "kube-", "podman",
];

/// One address seen on the site: an agent's interface or a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// The server's host name or the device's name.
    pub name: String,
    pub device: bool,
    /// The interface, for an agent; `None` for a device.
    pub interface: Option<String>,
    /// What was reported: `192.0.2.10/24`, `192.0.2.10`, or a list of
    /// them separated by commas, as an inventory's `addresses`.
    pub addresses: String,
}

/// A network of the site.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[schema(as = SiteNetwork)]
pub struct Network {
    /// An IPv4 block one scan covers, like `192.0.2.0/24`.
    #[schema(example = "192.0.2.0/24")]
    pub network: String,
    /// Servers with an agent that have an interface on it.
    pub servers: usize,
    /// Devices with an address in it.
    pub devices: usize,
    /// Up to three of their names, servers first, each kind by name.
    pub names: Vec<String>,
    /// Whether the block is a /24 taken around the addresses, as no
    /// prefix was reported for any of them (Windows agents, devices).
    pub assumed: bool,
}

/// Whether `ip` is in a private range: RFC 1918, or the shared address
/// space of RFC 6598. Public blocks are never suggested: a server's public
/// neighbours are not the site's.
fn private(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_private() || (a == 100 && (64..128).contains(&b))
}

/// The block of one reported address, and whether its prefix was taken
/// as [`ASSUMED`]; `None` for what is never suggested.
fn block(address: &str) -> Option<(Ipv4Addr, u8, bool)> {
    let (ip, prefix) = match address.trim().split_once('/') {
        Some((ip, prefix)) => (ip, Some(prefix.parse::<u8>().ok()?)),
        None => (address.trim(), None),
    };
    let ip: Ipv4Addr = ip.parse().ok()?;
    if !private(ip) {
        return None;
    }
    let (prefix, assumed) = match prefix {
        // Point-to-point links and single addresses: nothing around them.
        Some(p) if p > 30 => return None,
        Some(p) => (p.max(WIDEST), false),
        None => (ASSUMED, true),
    };
    let mask = u32::MAX << (32 - u32::from(prefix));
    Some((Ipv4Addr::from(u32::from(ip) & mask), prefix, assumed))
}

#[derive(Default)]
struct Found {
    servers: BTreeSet<String>,
    devices: BTreeSet<String>,
    assumed: bool,
}

/// The networks of `seen`, those with the most servers and devices first,
/// then by address, at most [`MAX_NETWORKS`].
pub fn networks(seen: &[Seen]) -> Vec<Network> {
    let mut found: BTreeMap<(Ipv4Addr, u8), Found> = BTreeMap::new();
    for s in seen {
        if s.interface
            .as_deref()
            .is_some_and(|name| VIRTUAL.iter().any(|v| name.starts_with(v)))
        {
            continue;
        }
        for (base, prefix, assumed) in s.addresses.split(',').filter_map(block) {
            let entry = found.entry((base, prefix)).or_insert_with(|| Found {
                assumed: true,
                ..Found::default()
            });
            // Assumed only while no address of it came with its prefix.
            entry.assumed &= assumed;
            if s.device {
                entry.devices.insert(s.name.clone());
            } else {
                entry.servers.insert(s.name.clone());
            }
        }
    }
    let mut out: Vec<((Ipv4Addr, u8), Found)> = found.into_iter().collect();
    out.sort_by_key(|(key, f)| (std::cmp::Reverse(f.servers.len() + f.devices.len()), *key));
    out.into_iter()
        .take(MAX_NETWORKS)
        .map(|((base, prefix), f)| Network {
            network: format!("{base}/{prefix}"),
            servers: f.servers.len(),
            devices: f.devices.len(),
            names: f
                .servers
                .iter()
                .chain(&f.devices)
                .take(MAX_NAMES)
                .cloned()
                .collect(),
            assumed: f.assumed,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(name: &str, interface: &str, addresses: &str) -> Seen {
        Seen {
            name: name.into(),
            device: false,
            interface: Some(interface.into()),
            addresses: addresses.into(),
        }
    }

    fn device(name: &str, address: &str) -> Seen {
        Seen {
            name: name.into(),
            device: true,
            interface: None,
            addresses: address.into(),
        }
    }

    #[test]
    fn networks_come_from_interfaces_and_devices() {
        let seen = [
            agent("web-01", "eno1", "10.1.10.16/24, fe80::1/64"),
            agent("web-01", "docker0", "172.17.0.1/16"),
            agent("web-02", "ens18", "10.1.10.17/24"),
            agent("dc-01", "Ethernet", "10.1.10.20, fe80::2"),
            agent("vpn-01", "wg0", "10.9.0.1/32"),
            agent("vps-01", "eth0", "203.0.113.7/24"),
            agent("big-01", "eth1", "10.200.3.4/16"),
            device("sw-core", "10.1.10.2"),
            device("printer", "10.1.20.5"),
            device("by-name", "printer.lan"),
        ];
        let found = networks(&seen);
        let names: Vec<&str> = found.iter().map(|n| n.network.as_str()).collect();
        // Container bridges, /32 links and public blocks are left out; a
        // /16 shrinks to the /22 around its address.
        assert_eq!(names, ["10.1.10.0/24", "10.1.20.0/24", "10.200.0.0/22"]);
        assert_eq!(
            found[0],
            Network {
                network: "10.1.10.0/24".into(),
                servers: 3,
                devices: 1,
                names: vec!["dc-01".into(), "web-01".into(), "web-02".into()],
                assumed: false,
            }
        );
        assert!(found[1].assumed, "a device's /24 is assumed");
        assert!(!found[2].assumed);
    }

    #[test]
    fn shared_address_space_counts_and_the_list_is_bounded() {
        assert_eq!(
            networks(&[device("cgnat", "100.64.1.9")])[0].network,
            "100.64.1.0/24"
        );
        assert!(networks(&[device("public", "100.128.1.9")]).is_empty());
        let many: Vec<Seen> = (0..30)
            .map(|n| device(&format!("d{n}"), &format!("10.0.{n}.1")))
            .collect();
        assert_eq!(networks(&many).len(), MAX_NETWORKS);
    }
}
