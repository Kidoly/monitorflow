//! Package mirrors (architecture §7, ADR-0030): full apt and dnf
//! repositories copied from upstream with `aptly` and `reposync` +
//! `createrepo_c`, frozen into signed snapshots that agents and update
//! campaigns point at.
//!
//! Mirrors are global, not per customer. [`model`] holds their rows and
//! naming rules, [`store`] keeps them in PostgreSQL with their snapshots
//! and runs, [`runner`] runs the tools; [`apt`], [`dnf`] and [`signing`]
//! build their command lines over the files of [`layout`], and [`jobs`]
//! syncs and snapshots mirrors with them, on request or from the
//! [`scheduler`]. [`http`] serves the result; [`relays`] records the
//! copies relays serve (ADR-0037). [`tools`] reaches the tools in their
//! sidecar container and [`catalog`] lists the distributions an
//! administrator can add in one click (ADR-0067). [`ondemand`] syncs a
//! mirror's indexes only, its packages fetched when asked for
//! (ADR-0142), [`cache`] keeps what they fetch under a cap and
//! [`prefetch`] fetches pending updates ahead. [`keyring`] keeps the
//! upstream keys of a mirror that has its own (ADR-0238).
//! [`retention`] removes
//! the snapshots nothing needs (ADR-0074), and with them what [`removal`]
//! was asked to delete (ADR-0075).

pub mod apt;
pub mod cache;
pub mod catalog;
pub mod dnf;
pub mod http;
pub mod jobs;
pub mod keyring;
pub mod layout;
pub mod model;
pub mod ondemand;
pub mod prefetch;
pub mod relays;
pub mod removal;
pub mod retention;
pub mod runner;
pub mod scheduler;
pub mod signing;
pub mod store;
pub mod tools;

pub use jobs::{Job, JobError, JobKind, Mirrors};
pub use layout::Layout;
pub use model::{
    Family, Mirror, MirrorSpec, Mode, Run, RunKind, RunState, Snapshot, SnapshotState, Trigger,
};
pub use runner::{CommandRunner, Invocation, Output, RunError, Runner, Tool};
pub use store::{MirrorLock, StoreError};
pub use tools::ToolsRunner;
