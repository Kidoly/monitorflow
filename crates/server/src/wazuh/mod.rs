//! Wazuh beside monitoring (ADR-0247): MonitorFlow reads the agents, the
//! vulnerabilities and the serious alerts Wazuh holds, and never writes
//! to it. One connection per installation, managed by global
//! administrators; its passwords are sealed at rest (ADR-0125) and never
//! returned.

pub mod client;
pub mod security;

pub use client::{Certificate, Endpoint, Generation, Indexer, Reason, ServerApi, WazuhError};
