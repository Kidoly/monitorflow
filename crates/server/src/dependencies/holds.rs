//! What is held now, and why (ADR-0152).
//!
//! From the dependencies and a few facts about their parents (which are
//! down, which may be about to be, which recovered lately), [`Holds::new`]
//! decides for every child:
//!
//! - **unreachable** while a parent is down, or is itself unreachable: it
//!   opens no incident and the nearest parent that is down speaks for it;
//! - **in doubt** while a parent may be about to go down, an agent or relay
//!   without a stream or a check whose critical condition has not lasted
//!   its duration yet: it waits for the parent's own decision;
//! - **settling** for [`SETTLE`] after a parent's incident resolved.
//!
//! A check is held when its server is held, not when its server is down:
//! the checks of a device whose ping fails still say what they see, unless
//! they are set to depend on that ping.
//!
//! A link MonitorFlow added itself (ADR-0249) hides less than a dependency
//! a person set, as nobody confirmed it: it reads [`LinkFacts`] rather than
//! the other facts, and a check seen working while its parent was already
//! down does not depend on it, whatever the link says ([`Holds::series`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use monitorflow_common::time::Timestamp;
use uuid::Uuid;

use super::{CheckRef, Edge, Node, SETTLE};
use crate::alerting::offline::OFFLINE_METRIC;
use crate::notify::silence::check_covers;

/// A parent that is down, with the incident that says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Down {
    pub incident: Uuid,
    pub since: Timestamp,
}

/// What [`super::store`] knows of the parents.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub down: HashMap<Node, Down>,
    pub doubt: HashSet<Node>,
    /// The last time a parent's down incident resolved, within
    /// [`super::RECENT`].
    pub recovered: HashMap<Node, Timestamp>,
    /// Every check name the central server knows, to tell which check
    /// wrote a metric.
    pub names: Arc<Vec<String>>,
    /// The same of the parents of links.
    pub links: LinkFacts,
}

/// What is known of the parents of links (ADR-0249): only what says that
/// the service or port they watch is stopped ([`super::says_stopped`]), and
/// nothing a silence of that check alone kept unsaid from the start.
#[derive(Debug, Clone, Default)]
pub struct LinkFacts {
    /// The latest such incident of each.
    pub down: HashMap<Node, Down>,
    /// For [`super::LINK_DOUBT`] at most.
    pub doubt: HashSet<Node>,
    pub recovered: HashMap<Node, Timestamp>,
    /// The children of links that fail now.
    pub failing: HashSet<Node>,
}

/// Why a child is held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hold {
    /// `cause` is the nearest parent that is down, `incident` its incident.
    Unreachable {
        cause: Node,
        incident: Uuid,
        /// Only links lead to `cause` (ADR-0249).
        link: bool,
    },
    Doubt,
    /// Judged again from `until`.
    Settling {
        until: Timestamp,
    },
}

impl Hold {
    fn rank(&self) -> u8 {
        match self {
            Self::Unreachable { .. } => 3,
            Self::Doubt => 2,
            Self::Settling { .. } => 1,
        }
    }

    /// The stronger of two holds; of two settlings, the later; of two
    /// parents down, one a person set.
    fn max(self, other: Self) -> Self {
        match (&self, &other) {
            (Self::Unreachable { link: true, .. }, Self::Unreachable { link: false, .. }) => other,
            (Self::Settling { until: a }, Self::Settling { until: b }) => {
                if b > a {
                    other
                } else {
                    self
                }
            }
            _ if other.rank() > self.rank() => other,
            _ => self,
        }
    }

    pub fn unreachable(&self) -> Option<(&Node, Uuid)> {
        match self {
            Self::Unreachable {
                cause, incident, ..
            } => Some((cause, *incident)),
            _ => None,
        }
    }
}

/// The holds of every child now, from [`Holds::new`].
#[derive(Debug, Clone, Default)]
pub struct Holds {
    held: HashMap<Node, Hold>,
    /// For each child, the last recovery of anything it is behind.
    heard: HashMap<Node, Timestamp>,
    /// Held checks by server, for series.
    checks: HashMap<Uuid, Vec<(CheckRef, Hold)>>,
    /// Children by parent, for what a parent hides, and whether by a link.
    children: HashMap<Node, Vec<(Node, bool)>>,
    /// The checks of each server that are parents.
    parent_checks: HashMap<Uuid, Vec<Node>>,
    down: HashMap<Node, Down>,
    links: LinkFacts,
    names: Arc<Vec<String>>,
}

impl Holds {
    pub fn new(edges: &[Edge], facts: Facts, now: Timestamp) -> Self {
        let mut by_child: HashMap<&Node, Vec<(&Node, bool)>> = HashMap::new();
        let mut children: HashMap<Node, Vec<(Node, bool)>> = HashMap::new();
        for edge in edges {
            let link = edge.link.is_some();
            by_child
                .entry(&edge.child)
                .or_default()
                .push((&edge.parent, link));
            let list = children.entry(edge.parent.clone()).or_default();
            if !list.iter().any(|(child, _)| child == &edge.child) {
                list.push((edge.child.clone(), link));
            }
        }
        let mut parent_checks: HashMap<Uuid, Vec<Node>> = HashMap::new();
        for node in children.keys() {
            if let Node::Check(server, ..) = node {
                parent_checks.entry(*server).or_default().push(node.clone());
            }
        }
        // Every node that may be held: children, and the checks that are
        // parents, which are behind their own server.
        let mut nodes: Vec<Node> = by_child.keys().map(|n| (*n).clone()).collect();
        nodes.extend(
            edges
                .iter()
                .filter(|e| matches!(e.parent, Node::Check(..)))
                .map(|e| e.parent.clone()),
        );
        nodes.sort();
        nodes.dedup();
        let mut walk = Walk {
            by_child: &by_child,
            facts: &facts,
            now,
            held: HashMap::new(),
            heard: HashMap::new(),
            busy: HashSet::new(),
        };
        for node in &nodes {
            walk.hold(node);
        }
        let Walk { held, heard, .. } = walk;
        let held: HashMap<Node, Hold> = held
            .into_iter()
            .filter_map(|(node, hold)| Some((node, hold?)))
            .collect();
        let heard = heard
            .into_iter()
            .filter_map(|(node, at)| Some((node, at?)))
            .collect();
        let mut checks: HashMap<Uuid, Vec<(CheckRef, Hold)>> = HashMap::new();
        for (node, hold) in &held {
            if let (Some(server), Some(check)) = (node.server(), node.check_ref()) {
                checks
                    .entry(server)
                    .or_default()
                    .push((check, hold.clone()));
            }
        }
        Self {
            held,
            heard,
            checks,
            children,
            parent_checks,
            down: facts.down,
            links: facts.links,
            names: facts.names,
        }
    }

    /// How `node` is held, if it is.
    pub fn of(&self, node: &Node) -> Option<&Hold> {
        self.held.get(node)
    }

    /// Whether only links lead `node` to what is down (ADR-0249).
    pub fn linked(&self, node: &Node) -> bool {
        matches!(self.of(node), Some(Hold::Unreachable { link: true, .. }))
    }

    /// The held checks of `server`, without those only a link holds that do
    /// not fail.
    pub fn checks_of(&self, server: Uuid) -> Vec<(CheckRef, Hold)> {
        self.checks
            .get(&server)
            .into_iter()
            .flatten()
            .filter(|(check, hold)| {
                !matches!(hold, Hold::Unreachable { link: true, .. })
                    || self.links.failing.contains(&Node::check(server, check))
            })
            .cloned()
            .collect()
    }

    /// The parent that is down with its incident, when `node` is.
    pub fn down(&self, node: &Node) -> Option<&Down> {
        self.down.get(node).or_else(|| self.links.down.get(node))
    }

    /// How the series `metric` of `instance` of `server` is held: by its
    /// server, or by a held check that wrote it. The offline incident is
    /// about the server only.
    ///
    /// `worked_at` is when the series was last known to be fine, if that is
    /// known. After its parent went down, that disproves a link: the series
    /// does not need what stopped, so it speaks for itself (ADR-0249).
    pub fn series(
        &self,
        server: Uuid,
        metric: &str,
        instance: &str,
        worked_at: Option<Timestamp>,
    ) -> Option<Hold> {
        let disproved = |hold: &Hold| match hold {
            Hold::Unreachable {
                cause, link: true, ..
            } => self
                .links
                .down
                .get(cause)
                .is_some_and(|down| worked_at.is_some_and(|at| at > down.since)),
            _ => false,
        };
        let whole = self.held.get(&Node::Server(server)).cloned();
        let checks = (metric != OFFLINE_METRIC)
            .then(|| self.checks.get(&server))
            .flatten()
            .into_iter()
            .flatten()
            .filter(|(check, _)| check_covers(check, &self.names, metric, instance))
            .map(|(_, hold)| hold.clone())
            .filter(|hold| !disproved(hold));
        whole.into_iter().chain(checks).reduce(Hold::max)
    }

    /// The last recovery of anything `node` is behind, within
    /// [`super::RECENT`]: the offline rule counts it as heard from.
    pub fn heard(&self, node: &Node) -> Option<Timestamp> {
        self.heard.get(node).copied()
    }

    /// Everything behind what the incident `id` says is down, each once. Of
    /// what only links lead to, what fails now.
    pub fn behind_incident(&self, id: Uuid) -> Vec<Node> {
        let says = |down: &HashMap<Node, Down>| {
            let mut nodes: Vec<Node> = down
                .iter()
                .filter(|(_, d)| d.incident == id)
                .map(|(n, _)| n.clone())
                .collect();
            nodes.sort();
            nodes
        };
        let mut found: Vec<Node> = Vec::new();
        let mut add = |nodes: Vec<Node>| {
            for node in nodes {
                if !found.contains(&node) {
                    found.push(node);
                }
            }
        };
        for node in says(&self.down) {
            add(self.walk_down(&node, Some(false)));
        }
        for node in says(&self.links.down) {
            add(self.walk_down(&node, Some(true)));
        }
        found
    }

    /// Everything behind `node`, nearest first, each once. A server's
    /// checks that others depend on are behind it too.
    pub fn behind(&self, node: &Node) -> Vec<Node> {
        self.walk_down(node, None)
    }

    /// [`Self::behind`], or, when `links` is set, for an incident of
    /// `node`: its first step takes links only, or none, and what only
    /// links lead to is left out unless it fails.
    fn walk_down(&self, node: &Node, links: Option<bool>) -> Vec<Node> {
        let mut seen: HashSet<Node> = HashSet::from([node.clone()]);
        // With each node, whether only links lead to it.
        let mut queue = VecDeque::from([(node.clone(), links == Some(true))]);
        let mut found = Vec::new();
        while let Some((at, linked)) = queue.pop_front() {
            let own_checks = match &at {
                Node::Server(id) => self.parent_checks.get(id).cloned().unwrap_or_default(),
                _ => Vec::new(),
            };
            for (child, link) in self.children.get(&at).into_iter().flatten() {
                if &at == node && links.is_some_and(|wanted| wanted != *link) {
                    continue;
                }
                if seen.insert(child.clone()) {
                    let linked = linked && *link;
                    if links.is_none() || !linked || self.links.failing.contains(child) {
                        found.push(child.clone());
                    }
                    queue.push_back((child.clone(), linked));
                }
            }
            // Not listed themselves: their children are.
            for check in own_checks {
                if seen.insert(check.clone()) {
                    queue.push_back((check, false));
                }
            }
        }
        found
    }
}

struct Walk<'a> {
    by_child: &'a HashMap<&'a Node, Vec<(&'a Node, bool)>>,
    facts: &'a Facts,
    now: Timestamp,
    held: HashMap<Node, Option<Hold>>,
    heard: HashMap<Node, Option<Timestamp>>,
    /// Nodes being decided, so a loop that got in anyway ends.
    busy: HashSet<Node>,
}

/// A node being decided by [`Walk::hold`]: what it waits on, in order (its
/// parents, by a link or not, then its server when it is a check), and what
/// it has so far.
struct Frame {
    node: Node,
    waits_on: Vec<(Node, bool)>,
    parents: usize,
    next: usize,
    best: Option<Hold>,
    heard: Option<Timestamp>,
}

impl Walk<'_> {
    /// How `node` is held. Each node is decided once; a chain of parents
    /// is walked with a stack of its own, not the thread's, so its length
    /// is not limited by the thread's stack.
    fn hold(&mut self, node: &Node) -> Option<Hold> {
        if let Some(done) = self.held.get(node) {
            return done.clone();
        }
        let mut stack = vec![self.start(node)?];
        // What the last node waited on turned out to be.
        let mut answer: Option<Option<Hold>> = None;
        loop {
            let frame = stack
                .last_mut()
                .expect("the walk ends when the stack is empty");
            if let Some(found) = answer.take() {
                self.take(frame, found);
            }
            let Some((next, _)) = frame.waits_on.get(frame.next).cloned() else {
                let Frame {
                    node, best, heard, ..
                } = stack.pop().expect("the frame just read");
                self.busy.remove(&node);
                self.held.insert(node.clone(), best.clone());
                self.heard.insert(node, heard);
                if stack.is_empty() {
                    return best;
                }
                answer = Some(best);
                continue;
            };
            frame.next += 1;
            if let Some(done) = self.held.get(&next) {
                answer = Some(done.clone());
            } else if let Some(frame) = self.start(&next) {
                stack.push(frame);
            } else {
                // Being decided further up: a loop that got in anyway.
                answer = Some(None);
            }
        }
    }

    /// The frame of `node`, or `None` when it is already being decided.
    fn start(&mut self, node: &Node) -> Option<Frame> {
        if !self.busy.insert(node.clone()) {
            return None;
        }
        let mut waits_on: Vec<(Node, bool)> = self
            .by_child
            .get(node)
            .into_iter()
            .flatten()
            .map(|(p, link)| ((*p).clone(), *link))
            .collect();
        let parents = waits_on.len();
        // A check is held when its server is.
        if let Node::Check(server, ..) = node {
            waits_on.push((Node::Server(*server), false));
        }
        Some(Frame {
            node: node.clone(),
            waits_on,
            parents,
            next: 0,
            best: None,
            heard: None,
        })
    }

    /// Takes into `frame` how the node it last waited on is held.
    fn take(&self, frame: &mut Frame, found: Option<Hold>) {
        let index = frame.next - 1;
        let (other, link) = &frame.waits_on[index];
        let above = self.heard.get(other).copied().flatten();
        if index >= frame.parents {
            frame.best = [frame.best.clone(), found]
                .into_iter()
                .flatten()
                .reduce(Hold::max);
            frame.heard = [frame.heard, above].into_iter().flatten().max();
            return;
        }
        let parent = other;
        let facts = self.facts;
        let (down, doubt, recovered) = if *link {
            let links = &facts.links;
            (&links.down, &links.doubt, &links.recovered)
        } else {
            (&facts.down, &facts.doubt, &facts.recovered)
        };
        let recovered = recovered.get(parent).copied();
        // Behind something down through a parent a person set: no longer
        // only a link's word.
        let found = found.map(|hold| match hold {
            Hold::Unreachable {
                cause,
                incident,
                link: linked,
            } => Hold::Unreachable {
                cause,
                incident,
                link: linked && *link,
            },
            other => other,
        });
        // Along links the cause is the furthest one: a closed port that is
        // itself explained by its service, or about to be, explains nothing.
        let explained = *link
            && match found {
                Some(Hold::Unreachable { .. }) => true,
                // Its server's own doubt explains no closed port.
                Some(Hold::Doubt) => (self.by_child.get(parent).into_iter().flatten())
                    .any(|(above, link)| *link && facts.links.doubt.contains(above)),
                _ => false,
            };
        let candidate = if explained {
            found
        } else if let Some(down) = down.get(parent) {
            Some(Hold::Unreachable {
                cause: parent.clone(),
                incident: down.incident,
                link: *link,
            })
        } else if doubt.contains(parent) {
            Some(Hold::Doubt)
        } else {
            let settling = recovered
                .map(|at| at + SETTLE)
                .filter(|until| *until > self.now)
                .map(|until| Hold::Settling { until });
            [found, settling].into_iter().flatten().reduce(Hold::max)
        };
        frame.best = [frame.best.clone(), candidate]
            .into_iter()
            .flatten()
            .reduce(Hold::max);
        frame.heard = [frame.heard, recovered, above].into_iter().flatten().max();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(minute: i64) -> Timestamp {
        Timestamp::from_second(1_800_000_000 + minute * 60).unwrap()
    }

    fn server(n: u128) -> Node {
        Node::Server(Uuid::from_u128(n))
    }

    fn check(n: u128, name: &str) -> Node {
        Node::Check(Uuid::from_u128(n), name.into(), String::new())
    }

    fn edge(child: Node, parent: Node) -> Edge {
        Edge {
            id: Some(Uuid::new_v4()),
            child,
            parent,
            link: None,
        }
    }

    fn down(n: u128) -> Down {
        Down {
            incident: Uuid::from_u128(1000 + n),
            since: at(0),
        }
    }

    fn names() -> Arc<Vec<String>> {
        Arc::new(
            ["ping", "https", "service_nginx"]
                .map(String::from)
                .to_vec(),
        )
    }

    #[test]
    fn a_tree_is_unreachable_behind_its_nearest_parent_down() {
        // router (1) <- switch (2) <- web-1 (3) and web-2 (4).
        let edges = [
            edge(server(2), server(1)),
            edge(server(3), server(2)),
            edge(server(4), server(2)),
        ];
        let facts = Facts {
            down: HashMap::from([(server(1), down(1))]),
            ..Facts::default()
        };
        let holds = Holds::new(&edges, facts, at(1));
        for n in [2, 3, 4] {
            assert_eq!(
                holds.of(&server(n)),
                Some(&Hold::Unreachable {
                    cause: server(1),
                    incident: down(1).incident,
                    link: false,
                }),
                "{n}"
            );
        }
        assert_eq!(holds.of(&server(1)), None);
        assert_eq!(holds.behind(&server(1)), [server(2), server(3), server(4)]);
        // The switch down too: its own incident speaks for what is behind it.
        let facts = Facts {
            down: HashMap::from([(server(1), down(1)), (server(2), down(2))]),
            ..Facts::default()
        };
        let holds = Holds::new(&edges, facts, at(1));
        assert_eq!(
            holds.of(&server(3)).unwrap().unreachable().unwrap().0,
            &server(2)
        );
        assert_eq!(
            holds.of(&server(2)).unwrap().unreachable().unwrap().0,
            &server(1)
        );
    }

    #[test]
    fn any_parent_down_is_enough_and_doubt_waits() {
        let edges = [edge(server(3), server(1)), edge(server(3), server(2))];
        let facts = Facts {
            down: HashMap::from([(server(2), down(2))]),
            doubt: HashSet::from([server(1)]),
            ..Facts::default()
        };
        let holds = Holds::new(&edges, facts, at(1));
        assert!(holds.of(&server(3)).unwrap().unreachable().is_some());
        let facts = Facts {
            doubt: HashSet::from([server(1)]),
            ..Facts::default()
        };
        assert_eq!(
            Holds::new(&edges, facts, at(1)).of(&server(3)),
            Some(&Hold::Doubt)
        );
        assert_eq!(
            Holds::new(&edges, Facts::default(), at(1)).of(&server(3)),
            None
        );
    }

    #[test]
    fn children_settle_for_two_minutes_after_the_parent_recovers() {
        let edges = [edge(server(2), server(1)), edge(server(3), server(2))];
        let facts = || Facts {
            recovered: HashMap::from([(server(1), at(10))]),
            ..Facts::default()
        };
        let holds = Holds::new(&edges, facts(), at(11));
        assert_eq!(
            holds.of(&server(2)),
            Some(&Hold::Settling { until: at(12) })
        );
        // Behind the switch too, which was unreachable with them.
        assert_eq!(
            holds.of(&server(3)),
            Some(&Hold::Settling { until: at(12) })
        );
        assert_eq!(holds.heard(&server(3)), Some(at(10)));
        let holds = Holds::new(&edges, facts(), at(12));
        assert_eq!(holds.of(&server(3)), None);
        // Still heard from, for the offline rule's own five minutes.
        assert_eq!(holds.heard(&server(3)), Some(at(10)));
    }

    #[test]
    fn checks_follow_their_server_and_their_own_parents() {
        let device = 2;
        // The device's https behind its own ping; web-1 (3) behind the
        // uplink check of the switch (1).
        let edges = [
            edge(check(device, "https"), check(device, "ping")),
            edge(server(3), check(1, "uplink")),
        ];
        let facts = Facts {
            down: HashMap::from([(check(device, "ping"), down(2))]),
            names: names(),
            ..Facts::default()
        };
        let holds = Holds::new(&edges, facts, at(1));
        let id = Uuid::from_u128(device);
        assert!(holds
            .series(id, "monitorflow_https_up", "", None)
            .unwrap()
            .unreachable()
            .is_some());
        // The ping check itself, and other checks, are not held.
        assert_eq!(holds.series(id, "monitorflow_ping_up", "", None), None);
        assert_eq!(
            holds.series(id, "monitorflow_service_nginx_active", "", None),
            None
        );
        assert_eq!(holds.series(Uuid::from_u128(3), "offline", "", None), None);

        // The switch held by the router: its uplink check is too, and what
        // depends on that check.
        let edges = [
            edge(server(1), server(9)),
            edge(server(3), check(1, "uplink")),
        ];
        let facts = Facts {
            down: HashMap::from([(server(9), down(9))]),
            names: names(),
            ..Facts::default()
        };
        let holds = Holds::new(&edges, facts, at(1));
        assert!(holds.of(&check(1, "uplink")).is_some());
        let web = holds
            .series(Uuid::from_u128(3), "offline", "", None)
            .unwrap();
        assert_eq!(web.unreachable().unwrap().0, &server(9));
        assert_eq!(holds.behind(&server(9)), [server(1), server(3)]);
    }

    #[test]
    fn a_server_down_does_not_hold_its_own_checks() {
        let edges = [edge(server(3), server(2))];
        let facts = Facts {
            down: HashMap::from([(server(2), down(2))]),
            names: names(),
            ..Facts::default()
        };
        let holds = Holds::new(&edges, facts, at(1));
        assert_eq!(
            holds.series(Uuid::from_u128(2), "monitorflow_https_up", "", None),
            None
        );
        assert!(holds
            .series(Uuid::from_u128(3), "monitorflow_https_up", "", None)
            .is_some());
    }

    /// `child` behind `parent` by a link MonitorFlow added.
    fn link(child: Node, parent: Node) -> Edge {
        Edge {
            link: Some(crate::dependencies::Link {
                reason: crate::dependencies::LinkReason::SameService,
                since: at(-1000),
            }),
            ..edge(child, parent)
        }
    }

    #[test]
    fn a_link_holds_what_failed_with_its_parent_only() {
        let web = Uuid::from_u128(1);
        let (nginx, https, ping) = (
            check(1, "service_nginx"),
            check(1, "https"),
            check(1, "ping"),
        );
        let edges = [
            link(https.clone(), nginx.clone()),
            link(ping, nginx.clone()),
        ];
        // The other facts are not read for a link.
        let facts = Facts {
            down: HashMap::from([(nginx.clone(), down(1))]),
            names: names(),
            ..Facts::default()
        };
        let holds = Holds::new(&edges, facts, at(1));
        assert_eq!(holds.series(web, "monitorflow_https_up", "", None), None);

        let facts = Facts {
            names: names(),
            links: LinkFacts {
                down: HashMap::from([(nginx.clone(), down(1))]),
                failing: HashSet::from([https.clone()]),
                ..LinkFacts::default()
            },
            ..Facts::default()
        };
        let holds = Holds::new(&edges, facts, at(3));
        let held = |worked| holds.series(web, "monitorflow_https_up", "", worked);
        assert_eq!(held(Some(at(-1))).unwrap().unreachable().unwrap().0, &nginx);
        assert!(held(None).is_some());
        // Seen fine after the service stopped: it does not need it.
        assert_eq!(held(Some(at(1))), None);
        // Of its children, only the one that fails is shown.
        assert_eq!(holds.behind_incident(down(1).incident), vec![https.clone()]);
        let shown: Vec<String> = holds
            .checks_of(web)
            .into_iter()
            .map(|(c, _)| c.name)
            .collect();
        assert_eq!(shown, ["https"]);

        // A parent a person set speaks whatever the child says.
        let edges = [
            link(https.clone(), nginx.clone()),
            edge(https.clone(), check(1, "ping")),
        ];
        let facts = Facts {
            down: HashMap::from([(check(1, "ping"), down(2))]),
            names: names(),
            links: LinkFacts {
                down: HashMap::from([(nginx, down(1))]),
                ..LinkFacts::default()
            },
            ..Facts::default()
        };
        let holds = Holds::new(&edges, facts, at(3));
        let hold = holds.series(web, "monitorflow_https_up", "", Some(at(1)));
        assert_eq!(hold.unwrap().unreachable().unwrap().1, down(2).incident);
    }

    #[test]
    fn along_links_the_cause_is_the_furthest() {
        let (nginx, port, https) = (
            check(1, "service_nginx"),
            check(1, "ping"),
            check(1, "https"),
        );
        let edges = [
            link(https.clone(), port.clone()),
            link(port.clone(), nginx.clone()),
        ];
        let holds = |links: LinkFacts| {
            let facts = Facts {
                names: names(),
                links,
                ..Facts::default()
            };
            Holds::new(&edges, facts, at(1))
        };
        let both = LinkFacts {
            down: HashMap::from([(nginx.clone(), down(1)), (port.clone(), down(2))]),
            ..LinkFacts::default()
        };
        assert_eq!(
            holds(both).of(&https).unwrap().unreachable().unwrap().0,
            &nginx
        );
        // The port's own incident waits for the service: so does the site.
        let waits = LinkFacts {
            down: HashMap::from([(port.clone(), down(2))]),
            doubt: HashSet::from([nginx]),
            ..LinkFacts::default()
        };
        assert_eq!(holds(waits).of(&https), Some(&Hold::Doubt));
        // Not for its server, whose doubt says nothing of the port.
        let facts = Facts {
            doubt: HashSet::from([server(9)]),
            links: LinkFacts {
                down: HashMap::from([(port.clone(), down(2))]),
                ..LinkFacts::default()
            },
            ..Facts::default()
        };
        let mut wired = edges.to_vec();
        wired.push(edge(server(1), server(9)));
        assert!(Holds::new(&wired, facts, at(1)).linked(&https));
        let alone = LinkFacts {
            down: HashMap::from([(port.clone(), down(2))]),
            ..LinkFacts::default()
        };
        assert_eq!(
            holds(alone).of(&https).unwrap().unreachable().unwrap().0,
            &port
        );
    }

    #[test]
    fn a_long_chain_does_not_overflow_the_stack() {
        // One check behind the next, as many as an operator may create:
        // sorted, the walk starts from the far end of the chain.
        let link = |n: usize| Node::Check(Uuid::from_u128(1), "cpu".into(), format!("{n:08}"));
        let length = 50_000;
        let edges: Vec<Edge> = (0..length).map(|n| edge(link(n), link(n + 1))).collect();
        let facts = Facts {
            down: HashMap::from([(link(length), down(1))]),
            ..Facts::default()
        };
        let holds = Holds::new(&edges, facts, at(1));
        for n in [0, length / 2, length - 1] {
            assert_eq!(
                holds.of(&link(n)).unwrap().unreachable().unwrap().0,
                &link(length),
                "{n}"
            );
        }
    }

    #[test]
    fn a_loop_that_got_in_ends() {
        let edges = [edge(server(1), server(2)), edge(server(2), server(1))];
        let holds = Holds::new(&edges, Facts::default(), at(1));
        assert_eq!(holds.of(&server(1)), None);
        assert_eq!(holds.behind(&server(1)), [server(2)]);
    }
}
