//! Moves of the compose deployment's database to another PostgreSQL major
//! version (ADR-0196): what the updater reports of the last one in
//! `status.json`, which the server shows on the update page and in the
//! public API.

use serde::{Deserialize, Serialize};

use crate::time::Timestamp;

/// How long the previous version's data is kept after a move that
/// succeeded, at least: the updater removes it once this has passed and a
/// backup of the new database succeeded.
pub const KEEP_PREVIOUS: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);

/// The last move of the database to another PostgreSQL major version,
/// running or finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DatabaseUpgrade {
    /// PostgreSQL's major version before, read from its data.
    pub from: u32,
    /// The major version of the release's PostgreSQL image.
    pub to: u32,
    pub state: DatabaseUpgradeState,
    /// Why it did not happen or was undone, in plain words.
    pub error: Option<String>,
    /// File name of the backup whose dump was loaded into the new version.
    pub backup: Option<String>,
    /// Tables counted row by row on both versions, all equal; 0 until then.
    pub tables_checked: u32,
    /// The rows of those tables.
    pub rows_checked: u64,
    /// The Docker volume that holds the previous version's data, untouched;
    /// `null` once removed, and while none is kept.
    pub previous_volume: Option<String>,
    /// When the updater removes `previous_volume`, once a backup of the new
    /// database succeeded too.
    pub previous_kept_until: Option<Timestamp>,
    pub started_at: Timestamp,
    /// `null` while running.
    pub finished_at: Option<Timestamp>,
}

/// Where a move stands; the last three are final.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DatabaseUpgradeState {
    /// Under way: the server and the web interface are stopped.
    Running,
    /// The new version runs with the data.
    Succeeded,
    /// Refused before anything stopped: nothing changed.
    Failed,
    /// Failed after the server stopped and undone: the previous version's
    /// data was never written, and runs again.
    RolledBack,
}

impl DatabaseUpgradeState {
    pub fn is_final(self) -> bool {
        self != Self::Running
    }
}
