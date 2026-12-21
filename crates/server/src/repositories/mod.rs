//! Package repositories of any kind (ADR-0238): an apt source or a dnf
//! repository with its signing key and optional login, which servers
//! download from directly or through a mirror of this install.
//! [`model`] holds the technical checks a repository must pass and
//! [`store`] keeps them in PostgreSQL, with their login sealed.

pub mod model;
pub mod store;

pub use model::{Credentials, Delivery, Source};
pub use store::{Repository, StoreError};
