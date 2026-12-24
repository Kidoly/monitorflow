//! Which agent runs on which server (ADR-0247). A wrong match shows one
//! customer's weaknesses to another, so doubt is never settled by
//! guessing: it is left to a person.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::IpAddr;

use uuid::Uuid;

/// A server an agent can run on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub id: Uuid,
    pub name: String,
    pub addresses: BTreeSet<IpAddr>,
}

/// An agent of Wazuh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub addresses: BTreeSet<IpAddr>,
}

/// How a server stands, as `wazuh_links.state` says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Auto,
    Proposed,
    Ambiguous,
    Manual,
    None,
    Excluded,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Proposed => "proposed",
            Self::Ambiguous => "ambiguous",
            Self::Manual => "manual",
            Self::None => "none",
            Self::Excluded => "excluded",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [
            Self::Auto,
            Self::Proposed,
            Self::Ambiguous,
            Self::Manual,
            Self::None,
            Self::Excluded,
        ]
        .into_iter()
        .find(|s| s.as_str() == text)
    }

    /// Whether a person decided it.
    pub fn chosen(self) -> bool {
        matches!(self, Self::Manual | Self::None | Self::Excluded)
    }

    /// Whether the agent's state is the server's.
    pub fn holds(self) -> bool {
        matches!(self, Self::Auto | Self::Manual)
    }
}

/// A server's row of `wazuh_links`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub state: State,
    pub agent_id: Option<String>,
    pub agent_name: Option<String>,
    /// `name`, `address` (and name) or `person`.
    pub matched_by: Option<&'static str>,
}

impl Link {
    fn ambiguous() -> Self {
        Self {
            state: State::Ambiguous,
            agent_id: None,
            agent_name: None,
            matched_by: None,
        }
    }

    fn found(state: State, agent: &Agent, matched_by: &'static str) -> Self {
        Self {
            state,
            agent_id: Some(agent.id.clone()),
            agent_name: Some(agent.name.clone()),
            matched_by: Some(matched_by),
        }
    }
}

/// An address that can tell machines apart: not a loopback, which every
/// one has.
pub fn telling(text: &str) -> Option<IpAddr> {
    // An inventory writes `192.0.2.4/24`, Wazuh `any` for unknown.
    let address = text.trim().split('/').next()?.parse::<IpAddr>().ok()?;
    let link_local = match address {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_unicast_link_local(),
    };
    (!address.is_loopback() && !address.is_unspecified() && !link_local).then_some(address)
}

fn full(name: &str) -> String {
    name.trim().trim_end_matches('.').to_lowercase()
}

/// The first label, `web-01` of `web-01.example.com`; an address has none.
fn first_label(name: &str) -> String {
    let full = full(name);
    if full.parse::<IpAddr>().is_ok() {
        return full;
    }
    full.split('.').next().unwrap_or_default().to_owned()
}

/// Whether `name` says which machine it is.
fn names_a_machine(name: &str) -> bool {
    !name.is_empty() && name != "localhost"
}

/// The link of every server that has one, from what a person chose and
/// what was matched before (`stored`). `several`: whether the servers
/// belong to several customers, when a name alone is not enough.
pub fn links(
    servers: &[Server],
    agents: &[Agent],
    stored: &HashMap<Uuid, Link>,
    several: bool,
) -> BTreeMap<Uuid, Link> {
    let mut links = BTreeMap::new();
    let mut taken: HashSet<&str> = HashSet::new();

    // What a person chose always wins.
    for server in servers {
        let Some(link) = stored.get(&server.id).filter(|l| l.state.chosen()) else {
            continue;
        };
        let mut link = link.clone();
        if link.state == State::Manual {
            let agent = follow(agents, &link);
            link.agent_id = agent.map(|a| a.id.clone());
            taken.extend(agent.map(|a| a.id.as_str()));
        }
        links.insert(server.id, link);
    }

    // The full name first, then the first label.
    for (pass, key) in [full, first_label].into_iter().enumerate() {
        let mut names: BTreeMap<String, (Vec<&Server>, Vec<&Agent>)> = BTreeMap::new();
        for server in servers {
            names.entry(key(&server.name)).or_default().0.push(server);
        }
        for agent in agents {
            names.entry(key(&agent.name)).or_default().1.push(agent);
        }
        for (name, (all_servers, all_agents)) in names {
            if !names_a_machine(&name) {
                continue;
            }
            // Counted before those already matched are left out: a first
            // label two machines share tells neither.
            let alone = all_servers.len() == 1 && all_agents.len() == 1;
            let servers: Vec<&Server> = all_servers
                .into_iter()
                .filter(|s| {
                    links
                        .get(&s.id)
                        .is_none_or(|l| pass == 1 && l.state == State::Ambiguous)
                })
                .collect();
            let agents: Vec<&Agent> = all_agents
                .into_iter()
                .filter(|a| !taken.contains(a.id.as_str()))
                .collect();
            if agents.is_empty() {
                continue;
            }
            for server in &servers {
                let link = match fitting(server, &servers, &agents) {
                    Some(agent) => Link::found(State::Auto, agent, "address"),
                    None if alone => {
                        let agent = agents[0];
                        let before = stored.get(&server.id).is_some_and(|l| {
                            l.state == State::Auto && l.agent_id.as_deref() == Some(&agent.id)
                        });
                        // An address that changed does not undo a match.
                        let sure = !several || before;
                        let state = if sure { State::Auto } else { State::Proposed };
                        Link::found(state, agent, "name")
                    }
                    None => Link::ambiguous(),
                };
                links.insert(server.id, link);
            }
            for server in &servers {
                if let Some(id) = links.get(&server.id).and_then(|l| l.agent_id.as_deref()) {
                    taken.extend(agents.iter().map(|a| a.id.as_str()).find(|a| *a == id));
                }
            }
        }
    }
    // Every agent it could have been is another server's: it has none.
    let left: HashSet<String> = agents
        .iter()
        .filter(|a| !taken.contains(a.id.as_str()))
        .map(|a| first_label(&a.name))
        .collect();
    for server in servers {
        let label = first_label(&server.name);
        if links
            .get(&server.id)
            .is_some_and(|l| l.state == State::Ambiguous)
            && !left.contains(&label)
        {
            links.remove(&server.id);
        }
    }
    links
}

/// The one agent sharing an address with `server`, which shares one with
/// no other of `servers`.
fn fitting<'a>(server: &Server, servers: &[&Server], agents: &[&'a Agent]) -> Option<&'a Agent> {
    let shares = |s: &Server, a: &Agent| !s.addresses.is_disjoint(&a.addresses);
    let mut fit = agents.iter().filter(|a| shares(server, a));
    let agent = fit.next()?;
    let alone = fit.next().is_none() && servers.iter().filter(|s| shares(s, agent)).count() == 1;
    alone.then_some(*agent)
}

/// The agent a person chose: by its ID while it names the same machine,
/// else the only one of its name, as a reinstalled agent gets a new ID.
fn follow<'a>(agents: &'a [Agent], link: &Link) -> Option<&'a Agent> {
    let name = full(link.agent_name.as_deref()?);
    let mut same = agents.iter().filter(|a| full(&a.name) == name);
    let by_id = agents
        .iter()
        .find(|a| Some(&a.id) == link.agent_id.as_ref() && full(&a.name) == name);
    by_id.or_else(|| same.next().filter(|_| same.next().is_none()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addresses(list: &[&str]) -> BTreeSet<IpAddr> {
        list.iter().filter_map(|a| telling(a)).collect()
    }

    fn server(n: u128, name: &str, ips: &[&str]) -> Server {
        Server {
            id: Uuid::from_u128(n),
            name: name.into(),
            addresses: addresses(ips),
        }
    }

    fn agent(id: &str, name: &str, ips: &[&str]) -> Agent {
        Agent {
            id: id.into(),
            name: name.into(),
            addresses: addresses(ips),
        }
    }

    fn chosen(state: State, agent: Option<(&str, &str)>) -> Link {
        Link {
            state,
            agent_id: agent.map(|a| a.0.into()),
            agent_name: agent.map(|a| a.1.into()),
            matched_by: agent.map(|_| "person"),
        }
    }

    /// `n:state:agent` of each link.
    fn said(links: &BTreeMap<Uuid, Link>) -> Vec<String> {
        links
            .iter()
            .map(|(id, l)| {
                let agent = l.agent_id.as_deref().unwrap_or("-");
                format!("{}:{}:{agent}", id.as_u128(), l.state.as_str())
            })
            .collect()
    }

    #[test]
    fn with_one_customer_a_name_is_enough() {
        let servers = [
            server(1, "WEB-01", &[]),
            server(2, "db-01.example.com", &[]),
            server(3, "alone", &[]),
        ];
        let agents = [agent("001", "web-01", &[]), agent("002", "db-01", &[])];
        let links = links(&servers, &agents, &HashMap::new(), false);
        assert_eq!(said(&links), ["1:auto:001", "2:auto:002"]);
    }

    #[test]
    fn with_several_customers_an_address_must_agree() {
        let servers = [
            server(1, "web-01", &["192.0.2.4/24", "127.0.0.1"]),
            server(2, "db-01", &["192.0.2.5"]),
        ];
        let agents = [
            agent("001", "web-01", &["192.0.2.4"]),
            agent("002", "db-01", &["198.51.100.7", "127.0.0.1"]),
        ];
        let first = links(&servers, &agents, &HashMap::new(), true);
        assert_eq!(said(&first), ["1:auto:001", "2:proposed:002"]);

        // A new address later does not undo what was sure.
        let stored = first.into_iter().collect();
        let moved = [agent("001", "web-01", &["203.0.113.9"])];
        assert_eq!(
            said(&links(&servers, &moved, &stored, true)),
            ["1:auto:001"]
        );
    }

    #[test]
    fn homonyms_are_told_apart_by_address_or_not_at_all() {
        let servers = [
            server(1, "web-01", &["192.0.2.4"]),
            server(2, "web-01", &["198.51.100.4"]),
        ];
        let one = [agent("001", "web-01", &["198.51.100.4"])];
        let found = links(&servers, &one, &HashMap::new(), false);
        assert_eq!(said(&found), ["2:auto:001"]);
        let unknown = [agent("001", "web-01", &["203.0.113.1"])];
        let found = links(&servers, &unknown, &HashMap::new(), false);
        assert_eq!(said(&found), ["1:ambiguous:-", "2:ambiguous:-"]);
        // The same private address on both sides tells nothing.
        let twins = [
            server(1, "web-01", &["10.0.0.4"]),
            server(2, "web-01", &["10.0.0.4"]),
        ];
        let agents = [agent("001", "web-01", &["10.0.0.4"])];
        let found = links(&twins, &agents, &HashMap::new(), true);
        assert_eq!(said(&found), ["1:ambiguous:-", "2:ambiguous:-"]);
    }

    #[test]
    fn a_shared_first_label_is_no_match() {
        let servers = [
            server(1, "web-01.a.example.com", &[]),
            server(2, "web-01.b.example.com", &[]),
        ];
        let agents = [
            agent("001", "web-01.a.example.com", &[]),
            agent("002", "web-01", &[]),
        ];
        let found = links(&servers, &agents, &HashMap::new(), false);
        assert_eq!(said(&found), ["1:auto:001", "2:ambiguous:-"]);
        let hosts = [server(1, "localhost", &[]), server(2, "192.0.2.4", &[])];
        let agents = [agent("001", "localhost", &[]), agent("002", "192", &[])];
        assert!(links(&hosts, &agents, &HashMap::new(), false).is_empty());
    }

    #[test]
    fn what_a_person_chose_wins_and_is_followed() {
        let servers = [
            server(1, "web-01", &[]),
            server(2, "db-01", &[]),
            server(3, "old", &[]),
        ];
        let stored = HashMap::from([
            (
                Uuid::from_u128(1),
                chosen(State::Manual, Some(("007", "frontend"))),
            ),
            (Uuid::from_u128(2), chosen(State::None, None)),
            (Uuid::from_u128(3), chosen(State::Excluded, None)),
        ]);
        let ask = |agents: &[Agent]| said(&links(&servers, agents, &stored, false));
        let names = [agent("001", "web-01", &[]), agent("002", "db-01", &[])];

        let mut agents = names.to_vec();
        agents.push(agent("007", "frontend", &[]));
        assert_eq!(ask(&agents), ["1:manual:007", "2:none:-", "3:excluded:-"]);
        // Reinstalled: a new ID, and the old one names another machine.
        let mut agents = names.to_vec();
        agents.push(agent("007", "other", &[]));
        agents.push(agent("012", "frontend", &[]));
        assert_eq!(ask(&agents)[0], "1:manual:012");
        // Gone: nothing takes its place, not even the server's own name.
        assert_eq!(ask(&names)[0], "1:manual:-");
    }

    #[test]
    fn an_agent_chosen_for_one_server_is_not_matched_to_another() {
        let servers = [server(1, "web-01", &[]), server(2, "web-02", &[])];
        let stored = HashMap::from([(
            Uuid::from_u128(2),
            chosen(State::Manual, Some(("001", "web-01"))),
        )]);
        let agents = [agent("001", "web-01", &[])];
        assert_eq!(
            said(&links(&servers, &agents, &stored, false)),
            ["2:manual:001"]
        );
    }
}
