//! Check suggestions by the AI (ADR-0239): on a person's ask, the AI
//! reads what the server runs and what it checks already, and suggests
//! the checks it lacks. Each suggestion is checked as a check added by
//! hand, then waits for a person to add it, change it or refuse it.

pub mod catalogue;
pub mod check;
pub mod context;
