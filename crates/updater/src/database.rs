//! Moving the database to another PostgreSQL major version (ADR-0196).
//! PostgreSQL refuses data written by another major version, so a compose
//! file that changes the image's major version also gives PostgreSQL a
//! volume of its own. While that file is put in place (ADR-0087), before
//! it is applied, the updater stops the server, takes a backup as any
//! other, and loads its dump into the new version on the new volume. The
//! previous volume is never written: if anything fails, the new one goes,
//! and the previous compose file brings the previous version back on its
//! data.

use std::collections::BTreeMap;
use std::path::Path;

use monitorflow_common::server_update::backup::{BackupKind, DATABASE};
use monitorflow_common::server_update::database::{
    DatabaseUpgrade, DatabaseUpgradeState, KEEP_PREVIOUS,
};
use monitorflow_common::server_update::{read_small, write_atomic, MAX_STATE_FILE};
use monitorflow_common::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::backup::extract_database;
use crate::update::Updater;

/// The updater's private record of a move under way, in its own volume:
/// what to undo after a restart.
const RECORD_FILE: &str = "database-move.json";
/// Where the dump is extracted, in the backups directory: an interrupted
/// backup's leftovers are removed the same way (`.staging-*`).
const WORK_DIR: &str = ".staging-database-move";

/// Where PostgreSQL keeps its data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Location {
    /// A Docker volume, by its full name, like `monitorflow_pgdata-19`.
    Volume(String),
    /// A directory of the host, mounted into the container.
    Directory(String),
}

impl std::fmt::Display for Location {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Volume(name) => write!(f, "volume {name}"),
            Self::Directory(path) => write!(f, "directory {path}"),
        }
    }
}

/// The PostgreSQL that runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Current {
    /// From `PG_VERSION` in its data directory.
    pub major: u32,
    pub location: Location,
}

/// The PostgreSQL the compose files in place would run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    /// Of its image, from `postgres --version`.
    pub major: u32,
    pub location: Location,
}

/// What [`decide`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// No PostgreSQL in the files, as on an added central server.
    NoDatabase,
    /// The files run the version that runs, on its data.
    Same,
    Move,
    /// Nothing may be applied: why, in plain words.
    Refuse(String),
}

/// Compares what runs with what the files would run. `target_exists`:
/// the planned volume exists already.
pub fn decide(
    current: Option<&Current>,
    planned: Option<&Planned>,
    target_exists: bool,
) -> Decision {
    let Some(planned) = planned else {
        return Decision::NoDatabase;
    };
    let Some(current) = current else {
        // Nothing to compare with: the data must be where the files say.
        return if target_exists {
            Decision::Same
        } else {
            Decision::Refuse(format!(
                "PostgreSQL does not run, so its data cannot be moved to the {} the compose file \
                 names: start MonitorFlow with its previous compose file, then update again",
                planned.location
            ))
        };
    };
    if current.location == planned.location {
        return if current.major == planned.major {
            Decision::Same
        } else {
            Decision::Refuse(format!(
                "PostgreSQL {} cannot read the data of PostgreSQL {}, and the compose file keeps \
                 both in the {}: a new major version needs a volume of its own",
                planned.major, current.major, current.location
            ))
        };
    }
    if planned.major < current.major {
        return Decision::Refuse(format!(
            "PostgreSQL {} is older than the PostgreSQL {} that runs: a database cannot go back \
             to an older major version",
            planned.major, current.major
        ));
    }
    match &planned.location {
        Location::Directory(path) => Decision::Refuse(format!(
            "the compose file keeps PostgreSQL's data in {path}, a directory of the host: \
             move it by hand"
        )),
        Location::Volume(name) if target_exists => Decision::Refuse(format!(
            "the volume {name} exists already: remove it if it holds nothing you need, then \
             update again"
        )),
        Location::Volume(_) => Decision::Move,
    }
}

/// The major version in `PG_VERSION`: `17`.
pub fn parse_pg_version(text: &str) -> Option<u32> {
    text.trim().parse().ok().filter(|major| *major >= 10)
}

/// The major version in `postgres --version`:
/// `postgres (PostgreSQL) 19.0 (Debian 19.0-2.pgdg13+1)`, or `19beta1`.
pub fn parse_version_output(text: &str) -> Option<u32> {
    let version = text.split("(PostgreSQL) ").nth(1)?;
    let digits: String = version.chars().take_while(char::is_ascii_digit).collect();
    parse_pg_version(&digits)
}

/// Where the data directory `pgdata` is among `mounts`, each a target
/// path in the container and what is mounted there: the deepest mount
/// holding it.
pub fn data_location(mounts: &[(String, Location)], pgdata: &str) -> Option<Location> {
    let pgdata = pgdata.trim_end_matches('/');
    mounts
        .iter()
        .filter(|(target, _)| {
            let target = target.trim_end_matches('/');
            pgdata == target || pgdata.starts_with(&format!("{target}/"))
        })
        .max_by_key(|(target, _)| target.len())
        .map(|(_, location)| location.clone())
}

/// Bytes available, from the last line of `df -Pk`:
/// `/dev/sda1 102400 51200 40960 56% /var/lib/postgresql`.
pub fn parse_df(output: &str) -> Option<u64> {
    let line = output.lines().rev().find(|l| !l.trim().is_empty())?;
    let available: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
    available.checked_mul(1024)
}

/// The rows of each table, from lines `schema.table|count`.
pub fn parse_rows(output: &str) -> Result<BTreeMap<String, u64>, String> {
    let mut rows = BTreeMap::new();
    for line in output.lines().filter(|l| !l.trim().is_empty()) {
        let (table, count) = line
            .rsplit_once('|')
            .ok_or_else(|| format!("unexpected row count `{line}`"))?;
        let count = count
            .trim()
            .parse()
            .map_err(|_| format!("unexpected row count `{line}`"))?;
        rows.insert(table.to_owned(), count);
    }
    Ok(rows)
}

/// Checks that `after` has the tables of `before` with as many rows each;
/// returns how many tables and rows that is.
pub fn compare_rows(
    before: &BTreeMap<String, u64>,
    after: &BTreeMap<String, u64>,
) -> Result<(u32, u64), String> {
    for (table, count) in before {
        match after.get(table) {
            None => return Err(format!("the table {table} is missing after the move")),
            Some(found) if found != count => {
                return Err(format!(
                    "the table {table} has {found} rows after the move, {count} before"
                ))
            }
            Some(_) => {}
        }
    }
    if let Some(table) = after.keys().find(|t| !before.contains_key(*t)) {
        return Err(format!("the table {table} appeared during the move"));
    }
    let rows = before.values().sum();
    Ok((u32::try_from(before.len()).unwrap_or(u32::MAX), rows))
}

/// The updater's record of a move, written before the server stops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub from: u32,
    pub to: u32,
    pub previous: Location,
    pub new: Location,
    /// The previous PostgreSQL was removed and the new one may exist.
    pub switched: bool,
    /// The whole stack runs on the new version.
    pub confirmed: bool,
}

impl Record {
    /// A record this updater can have written: the volume an undo removes
    /// cannot be the previous one.
    fn check(&self) -> Result<(), String> {
        if self.previous == self.new {
            return Err("the record names one location twice".into());
        }
        match &self.new {
            Location::Volume(name) if valid_volume(name) => Ok(()),
            other => Err(format!("unexpected location {other}")),
        }
    }
}

/// A Docker volume name, as Docker allows them.
fn valid_volume(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

/// The record of a move under way, if there is one; a record that does
/// not parse is removed.
pub fn read_record(state: &Path) -> Option<Record> {
    let bytes = read_small(&state.join(RECORD_FILE), MAX_STATE_FILE).ok()??;
    match serde_json::from_slice::<Record>(&bytes)
        .map_err(|e| e.to_string())
        .and_then(|record| record.check().map(|()| record))
    {
        Ok(record) => Some(record),
        Err(error) => {
            tracing::error!(%error, "the record of the interrupted database move is refused");
            clear_record(state);
            None
        }
    }
}

fn save_record(state: &Path, record: &Record) -> Result<(), String> {
    let bytes = serde_json::to_vec(record).expect("serializes");
    write_atomic(state, RECORD_FILE, &bytes, 0o600)
        .map_err(|e| format!("cannot record the database move: {e}"))
}

fn clear_record(state: &Path) {
    match std::fs::remove_file(state.join(RECORD_FILE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            tracing::error!(error = %e, "cannot remove the record of the database move");
        }
        _ => {}
    }
}

/// Removes a record whose move cannot be undone, as no previous compose
/// files are saved with it: nothing is changed on its word.
pub(crate) fn drop_record(state: &Path) {
    tracing::error!("a record of a database move was left without the previous compose files; nothing is undone");
    clear_record(state);
}

/// The report of a move from `from` to `to` that starts now.
fn started(from: u32, to: u32) -> DatabaseUpgrade {
    DatabaseUpgrade {
        from,
        to,
        state: DatabaseUpgradeState::Running,
        error: None,
        backup: None,
        tables_checked: 0,
        rows_checked: 0,
        previous_volume: None,
        previous_kept_until: None,
        started_at: Timestamp::now(),
        finished_at: None,
    }
}

impl Updater<'_> {
    /// Runs with the release's compose files in place, before they are
    /// applied. When they run another PostgreSQL major version than the one
    /// that runs, or keep its data elsewhere, moves the data there and
    /// leaves the new version running. `Ok(None)`: nothing to move. On
    /// `Err`, the caller puts the previous files back and calls
    /// [`Self::undo_move`], then applies them.
    pub(crate) async fn move_database(&mut self) -> Result<Option<Record>, String> {
        let current = self
            .host
            .postgres_current()
            .await
            .map_err(|e| format!("cannot tell which PostgreSQL runs: {e}"))?;
        let planned = self
            .host
            .postgres_planned()
            .await
            .map_err(|e| format!("cannot read the PostgreSQL of the compose file: {e}"))?;
        let target_exists = match planned.as_ref().map(|p| &p.location) {
            Some(Location::Volume(name)) => self
                .host
                .volume_exists(name)
                .await
                .map_err(|e| e.to_string())?,
            _ => false,
        };
        let (current, planned) = match decide(current.as_ref(), planned.as_ref(), target_exists) {
            Decision::NoDatabase | Decision::Same => return Ok(None),
            Decision::Refuse(reason) => {
                if let (Some(current), Some(planned)) = (&current, &planned) {
                    self.report_refusal(current.major, planned.major, &reason);
                }
                return Err(reason);
            }
            Decision::Move => (current.expect("decided"), planned.expect("decided")),
        };
        let (from, to) = (current.major, planned.major);
        if let Err(reason) = self.check_space().await {
            self.report_refusal(from, to, &reason);
            return Err(reason);
        }

        let mut record = Record {
            from,
            to,
            previous: current.location,
            new: planned.location,
            switched: false,
            confirmed: false,
        };
        if let Err(reason) = save_record(&self.state_dir, &record) {
            self.report_refusal(from, to, &reason);
            return Err(reason);
        }
        self.reporter.status.database = Some(started(from, to));
        self.reporter.note(format!(
            "moving the database from PostgreSQL {from} to {to}, from the {} to the {}; \
             the server stops until it is done",
            record.previous, record.new
        ));

        self.host
            .stop_server()
            .await
            .map_err(|e| format!("cannot stop the server: {e}"))?;
        // Other central servers write through this role too (ADR-0100):
        // nothing may change the data once it is saved.
        self.host
            .server_role_login(false)
            .await
            .map_err(|e| format!("cannot keep the server's role out: {e}"))?;
        let requested_by = self
            .reporter
            .status
            .update
            .as_ref()
            .map(|u| u.requested_by.clone())
            .unwrap_or_default();
        let backup = self
            .backup(
                BackupKind::Update,
                format!("postgres-{from}-to-{to}"),
                &requested_by,
            )
            .await
            .map_err(|e| format!("backup failed: {e}"))?;
        if let Some(database) = &mut self.reporter.status.database {
            database.backup = Some(backup.clone());
        }
        self.reporter
            .note(format!("backup {backup} taken for the move"));
        let before = self
            .host
            .table_rows()
            .await
            .map_err(|e| format!("cannot count the rows of PostgreSQL {from}: {e}"))?;

        let work = self.backup_dir.join(WORK_DIR);
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir(&work).map_err(|e| format!("{}: {e}", work.display()))?;
        let loaded = self.load(&mut record, &backup, &work).await;
        let _ = std::fs::remove_dir_all(&work);
        loaded?;

        let after = self
            .host
            .table_rows()
            .await
            .map_err(|e| format!("cannot count the rows of PostgreSQL {to}: {e}"))?;
        let (tables, rows) = compare_rows(&before, &after)?;
        if let Some(database) = &mut self.reporter.status.database {
            database.tables_checked = tables;
            database.rows_checked = rows;
        }
        self.reporter.note(format!(
            "PostgreSQL {to} holds the same {rows} rows in {tables} tables as PostgreSQL {from}"
        ));
        // The server's role and its rights, which a dump does not hold
        // (ADR-0109).
        self.host
            .migrate()
            .await
            .map_err(|e| format!("db-migrate failed on PostgreSQL {to}: {e}"))?;
        Ok(Some(record))
    }

    /// From the backup to the new version holding its dump.
    async fn load(&mut self, record: &mut Record, backup: &str, work: &Path) -> Result<(), String> {
        extract_database(&self.backup_dir.join(backup), work).await?;
        record.switched = true;
        save_record(&self.state_dir, record)?;
        self.host
            .remove_postgres()
            .await
            .map_err(|e| format!("cannot stop PostgreSQL {}: {e}", record.from))?;
        self.host
            .restore_database(&work.join(DATABASE))
            .await
            .map_err(|e| format!("PostgreSQL {} did not load the backup: {e}", record.to))
    }

    /// Refuses a move that would fill the disk: the new version's data, as
    /// large as the current one at most, and the backup next to it.
    async fn check_space(&self) -> Result<(), String> {
        let (free, size) = self
            .host
            .database_space()
            .await
            .map_err(|e| format!("cannot tell the free disk space: {e}"))?;
        let needed = size.saturating_mul(2);
        if free < needed {
            return Err(format!(
                "not enough free disk space to move the database: {} MB needed, {} MB free",
                needed / 1_000_000,
                free / 1_000_000
            ));
        }
        Ok(())
    }

    fn report_refusal(&mut self, from: u32, to: u32, reason: &str) {
        let mut database = started(from, to);
        database.state = DatabaseUpgradeState::Failed;
        database.error = Some(reason.to_owned());
        database.finished_at = Some(database.started_at);
        self.reporter.status.database = Some(database);
        self.reporter.write();
    }

    /// After a failed move, before the previous compose files are applied
    /// again: the server stops, and the new version and its volume go.
    /// Then, with the previous files in place, [`Self::restart_previous`].
    pub(crate) async fn undo_move(&mut self, record: &Record) {
        if !record.switched {
            return;
        }
        if let Err(e) = self.host.stop_server().await {
            tracing::warn!(error = %e, "cannot stop the server");
        }
        match self.host.remove_postgres().await {
            Err(e) => self.reporter.note(format!(
                "warning: cannot remove PostgreSQL {}: {e}",
                record.to
            )),
            Ok(()) => {
                if let Location::Volume(name) = &record.new {
                    let exists = self.host.volume_exists(name).await.unwrap_or(true);
                    let removed = if exists {
                        self.host.remove_volume(name).await
                    } else {
                        Ok(())
                    };
                    if let Err(e) = removed {
                        self.reporter
                            .note(format!("warning: cannot remove the volume {name}: {e}"));
                    }
                }
            }
        }
    }

    /// With the previous compose files in place: the previous version on
    /// its data, open to the server's role again.
    pub(crate) async fn restart_previous(&mut self, record: &Record) {
        let started = match self.host.start_postgres().await {
            Ok(()) => self.host.server_role_login(true).await,
            Err(e) => Err(e),
        };
        if let Err(e) = started {
            self.reporter.note(format!(
                "warning: PostgreSQL {} did not start again: {e}",
                record.from
            ));
        }
    }

    /// The end of a move: reported, and its record removed. `error`: why
    /// it was undone; `None` when the stack runs on the new version.
    pub(crate) fn finish_move(&mut self, record: &Record, error: Option<String>) {
        let now = Timestamp::now();
        let database = self
            .reporter
            .status
            .database
            .get_or_insert_with(|| started(record.from, record.to));
        database.finished_at = Some(now);
        match error {
            None => {
                database.state = DatabaseUpgradeState::Succeeded;
                database.error = None;
                if let Location::Volume(name) = &record.previous {
                    database.previous_volume = Some(name.clone());
                    database.previous_kept_until = Some(now + KEEP_PREVIOUS);
                }
                let message = match &record.previous {
                    Location::Volume(name) => format!(
                        "PostgreSQL {} runs with the data; the data of PostgreSQL {} stays in the \
                         volume {name} for 7 days",
                        record.to, record.from
                    ),
                    Location::Directory(path) => format!(
                        "PostgreSQL {} runs with the data; the data of PostgreSQL {} stays in \
                         {path}: remove it once you no longer need it",
                        record.to, record.from
                    ),
                };
                self.reporter.note(message);
            }
            Some(error) => {
                database.state = DatabaseUpgradeState::RolledBack;
                database.error = Some(error);
                self.reporter.note(format!(
                    "the database stays on PostgreSQL {}, whose data was not changed",
                    record.from
                ));
            }
        }
        self.reporter.write();
        clear_record(&self.state_dir);
    }

    /// Marks a move confirmed: a restart then finishes it, not undo it.
    pub(crate) fn confirm_move(&self, record: &mut Record) {
        record.confirmed = true;
        if let Err(e) = save_record(&self.state_dir, record) {
            tracing::warn!(error = %e, "cannot record the confirmed database move");
        }
    }

    /// With the files in place already, refuses when they would start
    /// another PostgreSQL than the one that runs, on data of its own.
    pub(crate) async fn database_matches(&self) -> Result<(), String> {
        let current = self
            .host
            .postgres_current()
            .await
            .map_err(|e| e.to_string())?;
        let planned = self
            .host
            .postgres_planned()
            .await
            .map_err(|e| e.to_string())?;
        let target_exists = match planned.as_ref().map(|p| &p.location) {
            Some(Location::Volume(name)) => self
                .host
                .volume_exists(name)
                .await
                .map_err(|e| e.to_string())?,
            _ => false,
        };
        match decide(current.as_ref(), planned.as_ref(), target_exists) {
            Decision::NoDatabase | Decision::Same => Ok(()),
            Decision::Refuse(reason) => Err(reason),
            Decision::Move => Err(format!(
                "the compose files in place would start PostgreSQL {} without the data of the \
                 PostgreSQL {} that runs: put back the files it was started with, then run this \
                 again",
                planned.map_or(0, |p| p.major),
                current.map_or(0, |c| c.major)
            )),
        }
    }

    /// Removes the previous version's volume once it has been kept long
    /// enough and a backup of the new database succeeded. A failure is
    /// tried again a day later.
    pub async fn remove_previous_database(&mut self) {
        let Some(database) = &self.reporter.status.database else {
            return;
        };
        let (Some(volume), Some(until)) = (
            database.previous_volume.clone(),
            database.previous_kept_until,
        ) else {
            return;
        };
        let backed_up = self
            .reporter
            .status
            .backups
            .last_success_at
            .is_some_and(|at| Some(at) > database.finished_at);
        if database.state != DatabaseUpgradeState::Succeeded
            || !backed_up
            || Timestamp::now() < until
        {
            return;
        }
        let from = database.from;
        let result = self.host.remove_volume(&volume).await;
        let database = self.reporter.status.database.as_mut().expect("read above");
        match result {
            Ok(()) => {
                database.previous_volume = None;
                database.previous_kept_until = None;
                self.reporter.note(format!(
                    "the data of PostgreSQL {from} is removed: the volume {volume} is gone"
                ));
            }
            Err(e) => {
                database.previous_kept_until = Some(Timestamp::now() + crate::backup::DAILY);
                self.reporter
                    .note(format!("warning: cannot remove the volume {volume}: {e}"));
            }
        }
        self.reporter.write();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(name: &str) -> Location {
        Location::Volume(name.into())
    }

    fn current(major: u32, name: &str) -> Current {
        Current {
            major,
            location: volume(name),
        }
    }

    fn planned(major: u32, name: &str) -> Planned {
        Planned {
            major,
            location: volume(name),
        }
    }

    #[test]
    fn a_new_major_version_on_a_new_volume_moves() {
        let (c, p) = (current(17, "mf_pgdata"), planned(19, "mf_pgdata-19"));
        assert_eq!(decide(Some(&c), Some(&p), false), Decision::Move);
        // The same data elsewhere moves too.
        let p = planned(17, "mf_pgdata-17");
        assert_eq!(decide(Some(&c), Some(&p), false), Decision::Move);
    }

    #[test]
    fn the_same_version_on_the_same_data_stays() {
        let (c, p) = (current(19, "mf_pgdata-19"), planned(19, "mf_pgdata-19"));
        assert_eq!(decide(Some(&c), Some(&p), true), Decision::Same);
        assert_eq!(decide(Some(&c), None, true), Decision::NoDatabase);
        // Nothing runs, but the files' volume is there.
        assert_eq!(decide(None, Some(&p), true), Decision::Same);
    }

    #[test]
    fn what_could_lose_or_hide_data_is_refused() {
        let refused = |c: Option<&Current>, p: &Planned, exists: bool, why: &str| match decide(
            c,
            Some(p),
            exists,
        ) {
            Decision::Refuse(reason) => assert!(reason.contains(why), "{reason}"),
            other => panic!("{other:?}"),
        };
        let c = current(17, "mf_pgdata");
        // A forgotten volume rename: the new version on the old data.
        refused(
            Some(&c),
            &planned(19, "mf_pgdata"),
            true,
            "needs a volume of its own",
        );
        refused(
            Some(&current(19, "mf_pgdata-19")),
            &planned(17, "mf_pgdata"),
            true,
            "cannot go back",
        );
        refused(
            Some(&c),
            &planned(19, "mf_pgdata-19"),
            true,
            "exists already",
        );
        refused(None, &planned(19, "mf_pgdata-19"), false, "does not run");
        let host_dir = Planned {
            major: 19,
            location: Location::Directory("/srv/pg".into()),
        };
        refused(Some(&c), &host_dir, false, "by hand");
    }

    #[test]
    fn versions_are_read() {
        assert_eq!(parse_pg_version("17\n"), Some(17));
        assert_eq!(parse_pg_version("9.6\n"), None);
        assert_eq!(parse_pg_version(""), None);
        assert_eq!(
            parse_version_output("postgres (PostgreSQL) 19.0 (Debian 19.0-2.pgdg13+1)\n"),
            Some(19)
        );
        assert_eq!(
            parse_version_output("postgres (PostgreSQL) 20beta1\n"),
            Some(20)
        );
        assert_eq!(parse_version_output("bash: postgres: not found"), None);
    }

    #[test]
    fn the_data_is_on_the_deepest_mount_holding_it() {
        let mounts = vec![
            ("/certs".to_owned(), volume("mf_dbcerts")),
            ("/var/lib/postgresql".to_owned(), volume("mf_pgdata-19")),
            (
                "/var/lib/postgresql/19/docker/".to_owned(),
                Location::Directory("/srv/pg".into()),
            ),
        ];
        assert_eq!(
            data_location(&mounts, "/var/lib/postgresql/19/docker"),
            Some(Location::Directory("/srv/pg".into()))
        );
        assert_eq!(
            data_location(&mounts[..2], "/var/lib/postgresql/19/docker"),
            Some(volume("mf_pgdata-19"))
        );
        // A sibling whose name starts the same is not a parent.
        assert_eq!(data_location(&mounts[..1], "/certs2/data"), None);
        let legacy = vec![("/var/lib/postgresql/data".to_owned(), volume("mf_pgdata"))];
        assert_eq!(
            data_location(&legacy, "/var/lib/postgresql/data"),
            Some(volume("mf_pgdata"))
        );
    }

    #[test]
    fn free_space_and_rows_are_read() {
        let df = "Filesystem 1024-blocks Used Available Capacity Mounted on\n\
                  /dev/sda1 102400 51200 40960 56% /var/lib/postgresql\n";
        assert_eq!(parse_df(df), Some(40960 * 1024));
        assert_eq!(parse_df("garbage"), None);
        let rows = parse_rows("public.audit_log|12\npublic.sites|3\n\n").unwrap();
        assert_eq!(rows["public.audit_log"], 12);
        assert!(parse_rows("public.sites").is_err());
        assert!(parse_rows("public.sites|x").is_err());
    }

    #[test]
    fn rows_must_match_table_by_table() {
        let map = |pairs: &[(&str, u64)]| -> BTreeMap<String, u64> {
            pairs.iter().map(|(t, n)| ((*t).to_owned(), *n)).collect()
        };
        let before = map(&[("public.a", 3), ("public.b", 0)]);
        assert_eq!(compare_rows(&before, &before.clone()), Ok((2, 3)));
        let fewer = compare_rows(&before, &map(&[("public.a", 2), ("public.b", 0)]));
        assert!(fewer
            .unwrap_err()
            .contains("2 rows after the move, 3 before"));
        let missing = compare_rows(&before, &map(&[("public.a", 3)]));
        assert!(missing.unwrap_err().contains("public.b is missing"));
        let extra = compare_rows(
            &before,
            &map(&[("public.a", 3), ("public.b", 0), ("public.c", 1)]),
        );
        assert!(extra.unwrap_err().contains("public.c appeared"));
    }

    #[test]
    fn a_record_never_names_the_previous_data_for_removal() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut record = Record {
            from: 17,
            to: 19,
            previous: volume("mf_pgdata"),
            new: volume("mf_pgdata-19"),
            switched: true,
            confirmed: false,
        };
        save_record(dir.path(), &record).unwrap();
        assert_eq!(read_record(dir.path()), Some(record.clone()));
        record.new = record.previous.clone();
        save_record(dir.path(), &record).unwrap();
        assert_eq!(read_record(dir.path()), None);
        assert!(!dir.path().join(RECORD_FILE).exists());
        record.new = volume("../etc");
        save_record(dir.path(), &record).unwrap();
        assert_eq!(read_record(dir.path()), None);
    }

    /// Each compose file that runs PostgreSQL on a volume names the volume
    /// after its major version, so that a new one starts on a volume of its
    /// own: a pull request that only bumps the image fails here (ADR-0196).
    #[test]
    fn postgres_volumes_follow_the_major_version() {
        for (name, text) in [
            (
                "docker-compose.yml",
                include_str!("../../../deploy/docker-compose.yml"),
            ),
            (
                "docker-compose.dev.yml",
                include_str!("../../../deploy/docker-compose.dev.yml"),
            ),
        ] {
            let image = text
                .lines()
                .find_map(|l| l.trim().strip_prefix("image: postgres:"))
                .unwrap_or_else(|| panic!("{name} runs no postgres image"));
            let major: String = image.chars().take_while(char::is_ascii_digit).collect();
            let mount = format!("pgdata-{major}:/var/lib/postgresql");
            assert!(
                text.lines().any(|l| l.contains(&mount)),
                "{name}: PostgreSQL {major} must keep its data in a volume of its own, `{mount}` (ADR-0196)"
            );
        }
    }
}
