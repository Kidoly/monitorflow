//! Dependencies (ADR-0152): a server, a device or one of its checks is
//! behind a parent, a server, a device, a relay or a check. While a parent
//! is down, what is behind it opens no incident and notifies nobody; it is
//! unreachable, and the parent's incident speaks for it.
//!
//! [`graph`] refuses cycles, [`links`] sets those between the checks of a
//! server that fail for the same cause (ADR-0249), [`holds`] decides from the facts what is held
//! and why, and [`store`] reads the dependencies and those facts from
//! PostgreSQL. The threshold engine, the offline rule and the dispatcher
//! each read a [`Holds`] and leave the rest of their rules as they were.

pub mod graph;
pub mod holds;
pub mod links;
pub mod store;

use std::fmt;

use jiff::SignedDuration;
use monitorflow_common::time::Timestamp;
use serde::Serialize;
use uuid::Uuid;

use crate::ingest::validate::METRIC_PREFIX;
pub use crate::notify::silence::CheckRef;
pub use holds::{Facts, Hold, Holds};

/// How long after a parent's incident resolves its children are judged
/// again: two runs of a probe check at its default minute, and the time a
/// switch's links take to settle.
pub const SETTLE: SignedDuration = SignedDuration::from_mins(2);

/// How far back a resolved incident still counts as a recovery, for the
/// offline rule, whose servers get 5 minutes after it to reconnect.
pub const RECENT: SignedDuration = SignedDuration::from_mins(10);

/// How long the parent of a link stays in doubt at most (ADR-0249): two
/// runs of a check that runs every 5 minutes. After that a check that fails
/// speaks for itself, whatever its parent decides.
pub const LINK_DOUBT: SignedDuration = SignedDuration::from_mins(6);

/// One end of a dependency.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Node {
    /// A server or a device, as a whole.
    Server(Uuid),
    /// One check of a server or device; an instance of `""` is every
    /// instance of it.
    Check(Uuid, String, String),
    Relay(Uuid),
}

impl Node {
    pub fn check(server: Uuid, check: &CheckRef) -> Self {
        Self::Check(server, check.name.clone(), check.instance.clone())
    }

    /// The server or device the node is or belongs to.
    pub fn server(&self) -> Option<Uuid> {
        match self {
            Self::Server(id) | Self::Check(id, ..) => Some(*id),
            Self::Relay(_) => None,
        }
    }

    pub fn check_ref(&self) -> Option<CheckRef> {
        match self {
            Self::Check(_, name, instance) => Some(CheckRef {
                name: name.clone(),
                instance: instance.clone(),
            }),
            _ => None,
        }
    }
}

impl fmt::Display for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Server(id) => write!(f, "server {id}"),
            Self::Check(id, name, instance) if instance.is_empty() => {
                write!(f, "check {name} of {id}")
            }
            Self::Check(id, name, instance) => write!(f, "check {name} ({instance}) of {id}"),
            Self::Relay(id) => write!(f, "relay {id}"),
        }
    }
}

/// A child behind a parent. `id` is the row of `dependencies`, `None` for
/// the automatic ones: a server behind its relay, a check behind the relay
/// that runs it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Edge {
    pub id: Option<Uuid>,
    pub child: Node,
    pub parent: Node,
    /// Set when MonitorFlow added it itself (ADR-0249).
    pub link: Option<Link>,
}

/// A dependency between two checks of one server that MonitorFlow added
/// itself, as they fail for the same cause (ADR-0249). It hides less than
/// one a person set: see [`holds`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Link {
    pub reason: LinkReason,
    pub since: Timestamp,
}

/// Why MonitorFlow linked two checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, utoipa::ToSchema)]
#[schema(as = DependencyReason)]
#[serde(rename_all = "snake_case")]
pub enum LinkReason {
    /// The parent watches the service that listens on the child's port.
    SameService,
    /// Both connect to the same port of the server itself.
    SameAddress,
}

impl LinkReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SameService => "same_service",
            Self::SameAddress => "same_address",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::SameService, Self::SameAddress]
            .into_iter()
            .find(|r| r.as_str() == text)
    }
}

/// Whether a critical value of `metric` of `instance` says that what the
/// check `parent` watches is stopped: `active` of a service, `up` of a
/// port. A link reads nothing else of its parent: a slow answer or many
/// restarts explain no other failure.
pub fn says_stopped(parent: &CheckRef, metric: &str, instance: &str) -> bool {
    let suffix = metric
        .strip_prefix(METRIC_PREFIX)
        .and_then(|m| m.strip_prefix(parent.name.as_str()));
    matches!(suffix, Some("_active" | "_up"))
        && (parent.instance.is_empty() || parent.instance == instance)
}

impl Edge {
    pub fn automatic(child: Node, parent: Node) -> Self {
        Self {
            id: None,
            child,
            parent,
            link: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_stopped_service_or_a_closed_port_speaks_for_links() {
        let nginx = |instance: &str| CheckRef {
            name: "service_nginx".into(),
            instance: instance.into(),
        };
        let says = |check: &CheckRef, metric: &str| says_stopped(check, metric, "nginx.service");
        assert!(says(&nginx(""), "monitorflow_service_nginx_active"));
        assert!(says(
            &nginx("nginx.service"),
            "monitorflow_service_nginx_up"
        ));
        assert!(!says(
            &nginx("other.service"),
            "monitorflow_service_nginx_active"
        ));
        assert!(!says(
            &nginx(""),
            "monitorflow_service_nginx_restarts_per_hour"
        ));
        assert!(!says(&nginx(""), "monitorflow_service_nginx_2_active"));
        assert!(!says(&nginx(""), "monitorflow_service_active"));
    }
}
