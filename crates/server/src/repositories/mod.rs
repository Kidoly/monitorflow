//! Package repositories of any kind (ADR-0238): an apt source or a dnf
//! repository with its signing key and optional login, which servers
//! download from directly or through a mirror of this install.
//! [`model`] holds the technical checks a repository must pass,
//! [`store`] keeps them in PostgreSQL, with their login sealed, and
//! [`templates`] holds vendors' repositories ready to fill. [`assign`]
//! says which servers get them and [`apply`] sends them there.

pub mod apply;
pub mod assign;
pub mod model;
pub mod store;
pub mod templates;

pub use model::{Credentials, Delivery, Source};
pub use store::{Repository, StoreError};
