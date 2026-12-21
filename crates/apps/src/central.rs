//! What the central server adds to a network check: it serves every
//! customer, so a name someone typed must not lead it to a link-local
//! address (cloud instance metadata and credentials), whatever the name's
//! DNS says. Addresses typed as such are refused when the check is built
//! ([`crate::check_place`]); a name is resolved here, at every connection,
//! and refused if any of its addresses is link-local (ADR-0150).

use std::net::SocketAddr;
use std::sync::Arc;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

use crate::{link_local, Failure, Reason};

/// The addresses of `host`, none of them link-local.
pub(crate) async fn lookup(host: &str, port: u16) -> Result<Vec<SocketAddr>, Failure> {
    let found: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| Failure::new(Reason::Connect, e.to_string()))?
        .collect();
    if found.is_empty() {
        return Err(Failure::new(Reason::Connect, "the name has no address"));
    }
    if found.iter().any(|a| link_local(a.ip())) {
        return Err(Failure::new(
            Reason::Connect,
            "the name resolves to a link-local address, which the central server does not connect to",
        ));
    }
    Ok(found)
}

/// reqwest's resolver for the central server: the connection goes to the
/// addresses checked here, so a name cannot change its answer in between.
pub(crate) fn resolver() -> Arc<Central> {
    Arc::new(Central)
}

pub(crate) struct Central;

impl Resolve for Central {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found = lookup(name.as_str(), 0)
                .await
                .map_err(|f| Box::<dyn std::error::Error + Send + Sync>::from(f.error))?;
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}
