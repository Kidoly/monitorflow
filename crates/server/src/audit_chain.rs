//! Verification of the audit log's hash chain (ADR-0236).
//!
//! A database trigger chains every new `audit_log` row: `seq` numbers rows
//! from 1, `hash` is the SHA-256 of `prev_hash` followed by the row's
//! canonical text (`audit_log_canonical`, format 1), and the first row's
//! `prev_hash` is the anchor, a hash of every row written before the chain
//! began. [`verify`] recomputes all of it here, apart from the trigger, in
//! one snapshot, reading rows a page at a time rather than all at once.
//!
//! Nothing in the database names the newest row, so removing the newest
//! rows leaves a chain that verifies: the newest hash, copied elsewhere
//! earlier, is what shows that.

use monitorflow_common::time::Timestamp;
use ring::digest::{Context, SHA256};
use serde::Serialize;
use sqlx::PgPool;

/// Where the anchor's hash starts, and the anchor of a log that was empty
/// when the chain began.
pub const GENESIS: [u8; 32] = [0; 32];

/// Rows read per statement by [`verify`].
const PAGE: i64 = 5000;

const CANONICAL: &str = "audit_log_canonical(seq, id, occurred_at, actor_kind, actor_id, \
                         action, target_kind, target_id, details)";

#[derive(Debug, thiserror::Error)]
pub enum ChainError {
    #[error("the audit log has no chain: its anchor row is missing")]
    NoAnchor,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Why the chain does not check out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[schema(as = AuditChainBreak)]
#[serde(rename_all = "snake_case")]
pub enum ChainBreak {
    /// The entries from before the chain no longer match its anchor: one
    /// of them was changed, removed or added.
    Anchor,
    /// Sequence numbers are missing before the entry: entries were removed.
    Gap,
    /// The entry does not follow the one before it, which was replaced, or
    /// entries were reordered.
    PrevHash,
    /// The entry no longer matches its hash: it was changed.
    Hash,
    /// The entry has no hash: it was written with the chain switched off.
    Unchained,
}

/// The entry where the chain breaks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[schema(as = AuditChainEntry)]
pub struct BrokenEntry {
    /// The entry's ID.
    pub id: i64,
    /// Its place in the chain; `null` for an entry without one.
    pub seq: Option<i64>,
    pub occurred_at: Timestamp,
    pub action: String,
}

/// What a check of the audit log's hash chain found. Field names are part of
/// the API contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[schema(as = AuditChain)]
pub struct ChainReport {
    /// `false` when an entry was changed, removed or added behind the
    /// database's protections.
    pub valid: bool,
    /// Chained entries checked.
    pub entries: u64,
    /// Entries from before the chain, which its anchor covers.
    pub anchored: u64,
    /// When the chain began.
    pub anchored_at: Timestamp,
    /// `null` when valid.
    pub reason: Option<ChainBreak>,
    /// The first entry that does not check out; `null` when valid, and for
    /// `anchor`, which no single entry shows.
    pub broken_at: Option<BrokenEntry>,
    /// Hash of the newest entry that checks out (the anchor before there is
    /// one), hex. Kept somewhere else, it shows later whether entries went
    /// missing.
    pub head_hash: String,
    /// When this check read the log.
    pub checked_at: Timestamp,
}

impl ChainReport {
    /// What the command line prints: one sentence.
    pub fn summary(&self) -> String {
        if self.valid {
            return format!(
                "Audit log intact: {} entries chained since {}, {} entries from before covered by the anchor. Hash of the newest entry: {}.",
                self.entries,
                self.anchored_at.rfc3339_seconds(),
                self.anchored,
                self.head_hash,
            );
        }
        let entry = self.broken_at.as_ref().map(|e| {
            let seq = e.seq.map(|s| format!("seq {s}, ")).unwrap_or_default();
            format!(
                "entry {} ({seq}{}, {})",
                e.id,
                e.occurred_at.rfc3339_seconds(),
                e.action
            )
        });
        let entry = entry.as_deref().unwrap_or("an entry");
        let what = match self.reason {
            Some(ChainBreak::Anchor) => format!(
                "the {} entries from before the chain no longer match its anchor: one of them was changed, removed or added",
                self.anchored
            ),
            Some(ChainBreak::Gap) => format!("entries are missing before {entry}"),
            Some(ChainBreak::PrevHash) => format!(
                "{entry} does not follow the entry before it, which was replaced, or entries were reordered"
            ),
            Some(ChainBreak::Hash) => format!("{entry} was changed after it was written"),
            Some(ChainBreak::Unchained) => {
                format!("{entry} was written with the chain switched off")
            }
            None => "the chain does not check out".to_owned(),
        };
        format!("Audit log broken: {what}.")
    }
}

/// SHA-256 of `prev` followed by `canonical`.
pub fn row_hash(prev: &[u8], canonical: &str) -> [u8; 32] {
    let mut context = Context::new(&SHA256);
    context.update(prev);
    context.update(canonical.as_bytes());
    let mut out = [0; 32];
    out.copy_from_slice(context.finish().as_ref());
    out
}

/// The anchor as stored in `audit_log_chain`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Stored {
    pub anchor_rows: i64,
    pub anchor_last_id: Option<i64>,
    pub anchor_hash: Vec<u8>,
    pub anchored_at: Timestamp,
}

/// A chained row as the verifier reads it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ChainRow {
    pub id: i64,
    pub seq: i64,
    pub occurred_at: Timestamp,
    pub action: String,
    pub prev_hash: Vec<u8>,
    pub hash: Vec<u8>,
    /// `audit_log_canonical` of the row.
    pub canonical: String,
}

impl ChainRow {
    fn entry(&self) -> BrokenEntry {
        BrokenEntry {
            id: self.id,
            seq: Some(self.seq),
            occurred_at: self.occurred_at,
            action: self.action.clone(),
        }
    }
}

/// Checks a log fed in the order [`verify`] reads it: the rows without a
/// `seq` in `id` order, then the chained rows in `seq` order.
pub struct Verifier {
    stored: Stored,
    anchor: [u8; 32],
    anchored: u64,
    unchained: Option<BrokenEntry>,
    prev: Vec<u8>,
    entries: u64,
    broken: Option<(ChainBreak, Option<BrokenEntry>)>,
}

impl Verifier {
    pub fn new(stored: Stored) -> Self {
        let prev = stored.anchor_hash.clone();
        Self {
            stored,
            anchor: GENESIS,
            anchored: 0,
            unchained: None,
            prev,
            entries: 0,
            broken: None,
        }
    }

    /// A row without a `seq`: from before the chain when the anchor covers
    /// its ID, otherwise written with the chain switched off.
    pub fn unchained_row(
        &mut self,
        id: i64,
        occurred_at: Timestamp,
        action: &str,
        canonical: &str,
    ) {
        if self.stored.anchor_last_id.is_some_and(|last| id <= last) {
            self.anchor = row_hash(&self.anchor, canonical);
            self.anchored += 1;
        } else if self.unchained.is_none() {
            self.unchained = Some(BrokenEntry {
                id,
                seq: None,
                occurred_at,
                action: action.to_owned(),
            });
        }
    }

    /// Whether the rows from before the chain match its anchor; checked
    /// once they have all been fed.
    fn anchor_holds(&self) -> bool {
        self.anchored == u64::try_from(self.stored.anchor_rows).unwrap_or(u64::MAX)
            && self.anchor[..] == self.stored.anchor_hash[..]
    }

    /// The next chained row. Returns `false` once the chain broke, when
    /// the rest need not be read.
    pub fn chained_row(&mut self, row: &ChainRow) -> bool {
        if self.broken.is_some() {
            return false;
        }
        let expected = i64::try_from(self.entries).unwrap_or(i64::MAX) + 1;
        let reason = if row.seq != expected {
            Some(ChainBreak::Gap)
        } else if row.prev_hash != self.prev {
            Some(ChainBreak::PrevHash)
        } else if row.hash[..] != row_hash(&self.prev, &row.canonical)[..] {
            Some(ChainBreak::Hash)
        } else {
            None
        };
        if let Some(reason) = reason {
            self.broken = Some((reason, Some(row.entry())));
            return false;
        }
        self.prev.clone_from(&row.hash);
        self.entries += 1;
        true
    }

    /// Ends the check: the anchor first, then the chain, then rows without
    /// a hash.
    pub fn finish(self, checked_at: Timestamp) -> ChainReport {
        let (reason, broken_at) = if !self.anchor_holds() {
            (Some(ChainBreak::Anchor), None)
        } else if let Some((reason, entry)) = self.broken {
            (Some(reason), entry)
        } else if let Some(entry) = self.unchained {
            (Some(ChainBreak::Unchained), Some(entry))
        } else {
            (None, None)
        };
        ChainReport {
            valid: reason.is_none(),
            entries: self.entries,
            anchored: self.anchored,
            anchored_at: self.stored.anchored_at,
            reason,
            broken_at,
            head_hash: hex(&self.prev),
            checked_at,
        }
    }
}

/// Recomputes the whole chain from the rows, in one read-only snapshot so
/// that rows written meanwhile do not look like a broken chain.
pub async fn verify(pool: &PgPool) -> Result<ChainReport, ChainError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let checked_at = Timestamp::now();
    let stored: Stored = sqlx::query_as(
        "SELECT anchor_rows, anchor_last_id, anchor_hash, anchored_at FROM audit_log_chain",
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ChainError::NoAnchor)?;
    let mut verifier = Verifier::new(stored);

    // Pages of a bounded size, so that no statement runs long and memory
    // stays flat; the snapshot is the same for all of them.
    let mut after = i64::MIN;
    loop {
        // SQL-safe: interpolates only the constant CANONICAL.
        let page: Vec<(i64, Timestamp, String, String)> =
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT id, occurred_at, action, {CANONICAL} FROM audit_log
                 WHERE seq IS NULL AND id > $1 ORDER BY id LIMIT $2"
            )))
            .bind(after)
            .bind(PAGE)
            .fetch_all(&mut *tx)
            .await?;
        for (id, occurred_at, action, canonical) in &page {
            verifier.unchained_row(*id, *occurred_at, action, canonical);
        }
        match page.last() {
            Some(last) if page.len() == PAGE as usize => after = last.0,
            _ => break,
        }
    }
    let mut after = 0;
    loop {
        // SQL-safe: interpolates only the constant CANONICAL.
        let page: Vec<ChainRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT id, seq, occurred_at, action, prev_hash, hash, {CANONICAL} AS canonical
             FROM audit_log WHERE seq IS NOT NULL AND seq > $1 ORDER BY seq LIMIT $2"
        )))
        .bind(after)
        .bind(PAGE)
        .fetch_all(&mut *tx)
        .await?;
        if !page.iter().all(|row| verifier.chained_row(row)) {
            break;
        }
        match page.last() {
            Some(last) if page.len() == PAGE as usize => after = last.seq,
            _ => break,
        }
    }
    tx.commit().await?;
    Ok(verifier.finish(checked_at))
}

/// Lowercase hexadecimal.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at() -> Timestamp {
        Timestamp::from_second(1_800_000_000).unwrap()
    }

    /// Chained rows for `contents` after `anchor`, with IDs from 10.
    fn chain(anchor: &[u8], contents: &[&str]) -> Vec<ChainRow> {
        let mut prev = anchor.to_vec();
        contents
            .iter()
            .zip(1..)
            .map(|(canonical, seq)| {
                let hash = row_hash(&prev, canonical).to_vec();
                ChainRow {
                    id: seq + 9,
                    seq,
                    occurred_at: at(),
                    action: format!("action.{seq}"),
                    prev_hash: std::mem::replace(&mut prev, hash.clone()),
                    hash,
                    canonical: (*canonical).to_owned(),
                }
            })
            .collect()
    }

    /// The anchor the database stores for rows `old`, with IDs from 1.
    fn stored(old: &[&str]) -> Stored {
        Stored {
            anchor_rows: old.len() as i64,
            anchor_last_id: (!old.is_empty()).then_some(old.len() as i64),
            anchor_hash: old.iter().fold(GENESIS, |h, c| row_hash(&h, c)).to_vec(),
            anchored_at: at(),
        }
    }

    fn check(stored: Stored, old: &[&str], rows: &[ChainRow]) -> ChainReport {
        let mut verifier = Verifier::new(stored);
        for (id, canonical) in (1..).zip(old) {
            verifier.unchained_row(id, at(), "old", canonical);
        }
        for row in rows {
            if !verifier.chained_row(row) {
                break;
            }
        }
        verifier.finish(at())
    }

    fn anchor_of(old: &[&str]) -> Vec<u8> {
        stored(old).anchor_hash
    }

    #[test]
    fn intact_logs_verify_with_or_without_older_rows() {
        let report = check(stored(&[]), &[], &[]);
        assert!(report.valid, "{report:?}");
        assert_eq!((report.entries, report.anchored), (0, 0));
        assert_eq!(report.head_hash, hex(&GENESIS));

        let old = ["x", "y"];
        let rows = chain(&anchor_of(&old), &["a", "b", "c"]);
        let report = check(stored(&old), &old, &rows);
        assert!(report.valid, "{report:?}");
        assert_eq!((report.entries, report.anchored), (3, 2));
        assert_eq!(report.head_hash, hex(&rows[2].hash));
        assert!(report.summary().starts_with(
            "Audit log intact: 3 entries chained since 2027-01-15T08:00:00Z, 2 entries"
        ));
    }

    #[test]
    fn every_kind_of_tampering_is_located() {
        let old = ["x", "y"];
        let rows = chain(&anchor_of(&old), &["a", "b", "c"]);
        // What the verifier finds when it reads `fed_old` and `fed` where
        // the anchor covers `old`.
        let found = |fed_old: &[&str], fed: &[ChainRow]| {
            let report = check(stored(&old), fed_old, fed);
            assert!(!report.valid);
            (report.reason.unwrap(), report.broken_at.map(|e| e.id))
        };

        assert_eq!(found(&["x", "Y"], &rows), (ChainBreak::Anchor, None));
        assert_eq!(found(&["x"], &rows), (ChainBreak::Anchor, None));

        let mut changed = rows.clone();
        changed[1].canonical = "B".into();
        assert_eq!(found(&old, &changed), (ChainBreak::Hash, Some(11)));
        // Rehashing the changed row breaks the link to the next one.
        changed[1].hash = row_hash(&changed[1].prev_hash, "B").to_vec();
        assert_eq!(found(&old, &changed), (ChainBreak::PrevHash, Some(12)));

        let gap = [rows[0].clone(), rows[2].clone()];
        assert_eq!(found(&old, &gap), (ChainBreak::Gap, Some(12)));

        // A missing tail does not show: the newest hash says where it ends.
        let report = check(stored(&old), &old, &rows[..2]);
        assert!(report.valid);
        assert_eq!(report.head_hash, hex(&rows[1].hash));
    }

    #[test]
    fn rows_without_a_hash_after_the_anchor_are_reported_last() {
        let rows = chain(&GENESIS, &["a"]);
        let mut verifier = Verifier::new(stored(&[]));
        verifier.unchained_row(40, at(), "forged", "f");
        verifier.unchained_row(41, at(), "forged", "g");
        assert!(verifier.chained_row(&rows[0]));
        let report = verifier.finish(at());
        assert_eq!(report.reason, Some(ChainBreak::Unchained));
        assert_eq!(
            report.broken_at.as_ref().map(|e| (e.id, e.seq)),
            Some((40, None))
        );
        assert_eq!(
            report.summary(),
            "Audit log broken: entry 40 (2027-01-15T08:00:00Z, forged) was written with the chain switched off."
        );
    }

    #[test]
    fn summaries_name_the_entry_and_why() {
        let rows = chain(&GENESIS, &["a", "b"]);
        let mut changed = rows.clone();
        changed[1].canonical = "B".into();
        let report = check(stored(&[]), &[], &changed);
        assert_eq!(
            report.summary(),
            "Audit log broken: entry 11 (seq 2, 2027-01-15T08:00:00Z, action.2) was changed after it was written."
        );
        let report = check(stored(&["x"]), &["y"], &[]);
        assert_eq!(
            report.summary(),
            "Audit log broken: the 1 entries from before the chain no longer match its anchor: one of them was changed, removed or added."
        );
        let report = check(stored(&[]), &[], &rows);
        assert_eq!(
            report.summary(),
            format!(
                "Audit log intact: 2 entries chained since 2027-01-15T08:00:00Z, 0 entries from before covered by the anchor. Hash of the newest entry: {}.",
                hex(&rows[1].hash)
            )
        );
        assert_eq!(
            serde_json::to_value(ChainBreak::PrevHash).unwrap(),
            "prev_hash"
        );
    }

    #[test]
    fn hashes_are_sha256_of_the_previous_hash_and_the_text() {
        assert_eq!(
            hex(&row_hash(&GENESIS, "abc")),
            hex(ring::digest::digest(&SHA256, &[&GENESIS[..], b"abc"].concat()).as_ref())
        );
        assert_eq!(hex(&[0x00, 0xab, 0x0f]), "00ab0f");
    }
}
