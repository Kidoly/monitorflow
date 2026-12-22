//! What the probes of the discovery rules found (ADR-0229), bounded: only
//! the paths and commands that the rules of this release name are kept,
//! so an agent cannot store anything else under them.

use std::collections::BTreeSet;

use monitorflow_common::proto::v1::DiscoveryProbes;
use monitorflow_discovery_rules::{self as rules, Probes};
use serde::{Deserialize, Serialize};

/// The probes' findings, as stored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Probed {
    /// Paths that exist.
    pub files: Vec<String>,
    pub sockets: Vec<Socket>,
    /// Commands that exited with 0, as `docker ps --quiet`.
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Socket {
    pub path: String,
    /// The agent's user may connect to it.
    pub usable: bool,
}

impl Probed {
    /// Nothing found.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.sockets.is_empty() && self.commands.is_empty()
    }

    /// Every socket's path.
    pub fn socket_paths(&self) -> Vec<String> {
        self.sockets.iter().map(|s| s.path.clone()).collect()
    }

    /// The paths of the sockets the agent may use.
    pub fn usable_sockets(&self) -> Vec<String> {
        self.sockets
            .iter()
            .filter(|s| s.usable)
            .map(|s| s.path.clone())
            .collect()
    }
}

/// What `probes` says of the targets the rules name, once each, and how
/// many entries were dropped.
pub fn bound(probes: Option<&DiscoveryProbes>) -> (Probed, usize) {
    bound_to(probes, &rules::probes(rules::rules(), None))
}

fn bound_to(probes: Option<&DiscoveryProbes>, known: &Probes) -> (Probed, usize) {
    let Some(probes) = probes else {
        return (Probed::default(), 0);
    };
    let commands: BTreeSet<String> = known
        .commands
        .iter()
        .map(|words| rules::command_line(words))
        .collect();
    let mut dropped = 0;
    let mut seen = BTreeSet::new();
    let mut keep = |kind: &str, entry: &String, known: bool| {
        let ok = known && seen.insert((kind.to_owned(), entry.clone()));
        dropped += usize::from(!ok);
        ok
    };
    let probed = Probed {
        files: probes
            .files
            .iter()
            .filter(|f| keep("file", f, known.files.contains(*f)))
            .cloned()
            .collect(),
        sockets: probes
            .sockets
            .iter()
            .filter(|s| keep("socket", &s.path, known.sockets.contains(&s.path)))
            .map(|s| Socket {
                path: s.path.clone(),
                usable: s.usable,
            })
            .collect(),
        commands: probes
            .commands
            .iter()
            .filter(|c| keep("command", c, commands.contains(*c)))
            .cloned()
            .collect(),
    };
    (probed, dropped)
}

#[cfg(test)]
mod tests {
    use monitorflow_common::proto::v1::DiscoveredSocket;

    use super::*;

    #[test]
    fn keeps_only_what_the_rules_name_once() {
        let known = Probes {
            files: BTreeSet::from(["/etc/pve".to_owned()]),
            sockets: BTreeSet::from(["/run/docker.sock".to_owned()]),
            commands: BTreeSet::from([vec!["docker".into(), "ps".into(), "--quiet".into()]]),
        };
        let socket = |path: &str, usable| DiscoveredSocket {
            path: path.into(),
            usable,
        };
        let report = DiscoveryProbes {
            files: ["/etc/pve", "/etc/shadow", "/etc/pve"]
                .map(String::from)
                .to_vec(),
            sockets: vec![
                socket("/run/docker.sock", false),
                socket("/tmp/x.sock", true),
            ],
            commands: ["docker ps --quiet", "rm -rf /"].map(String::from).to_vec(),
        };
        let (probed, dropped) = bound_to(Some(&report), &known);
        assert_eq!(probed.files, ["/etc/pve"]);
        assert_eq!(probed.socket_paths(), ["/run/docker.sock"]);
        assert!(probed.usable_sockets().is_empty());
        assert_eq!(probed.commands, ["docker ps --quiet"]);
        assert_eq!(dropped, 4);
        // An agent before the probes.
        assert_eq!(bound_to(None, &known), (Probed::default(), 0));
        assert!(Probed::default().is_empty() && !probed.is_empty());
    }
}
