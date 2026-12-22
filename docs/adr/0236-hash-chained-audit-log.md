# ADR-0236: The audit log is hash-chained

Date: 2026-12-21
Status: accepted; extends ADR-0042 (the remediation history's chain) and ADR-0109 (database roles)

## Context

`audit_log` is append-only twice over: triggers refuse UPDATE, DELETE and TRUNCATE, and the server's role has INSERT and SELECT only, so it cannot switch the triggers off (ADR-0109). Whoever can switch them off (the role that owns the schema, a superuser, root on the database's machine) can still change or remove a row without a trace. The remediation history is hash-chained (ADR-0042), which makes such changes visible; ADR-0042 left `audit_log` out because a chain over one global table needs one global lock.

The owner wants every action recorded in a tamper-evident audit log, so the whole of `audit_log` is now chained. Three constraints shape how:

- No UPDATE or DELETE on `audit_log`, not even in a migration. Rows written before the chain can never carry a hash.
- `api::audit::record` keeps its signature: it takes any executor and runs one statement, and many callers depend on it.
- A write reads a fixed amount, never the chain.

## Decision

**Three nullable columns.** Migration `20270113170000_audit_log_chain` adds `seq` (1, 2, ... without gaps), `prev_hash` and `hash` (32 bytes each) to `audit_log`, without a default, so no row is rewritten. A check makes the three all set or all null. A unique index on `seq` (where set) gives the newest row to writers and the chain's order to the verifier; a partial index on `id` where `seq` is null holds the rows from before the chain, and new rows never enter it.

**Canonical form, format 1.** A row's hash is `SHA-256(prev_hash || canonical)`, where `canonical` is the UTF-8 text PostgreSQL prints for the `jsonb` array

```
[1, seq, id, occurred_at, actor_kind, actor_id, action, target_kind, target_id, details]
```

`1` is the format version, `occurred_at` is written in UTC as `YYYY-MM-DDTHH:MM:SS.ffffffZ` (microseconds), and an absent value (`seq` before the chain, a row without a target) is `null`. For example: `[1, 2, 57, "2027-01-02T02:04:05.678901Z", "user", "alice", "user.grant", null, null, {"n": 1.50, "role": "admin"}]`. PostgreSQL prints a `jsonb` value the same way every time (keys sorted, numbers as stored), so `details` needs no canonical form of our own, as in ADR-0042. `audit_log_canonical(...)` in the database renders it and `audit_log_hash(prev, row)` hashes it.

**The anchor.** The rows that exist when the migration runs keep null in the three columns. The migration hashes them one after the other in `id` order, each as a row with a null `seq`: `h0` is 32 zero bytes, `hi = SHA-256(h(i-1) || canonical(row i))`. The last value is the anchor; an empty log's anchor is the 32 zero bytes. The first chained row's `prev_hash` is the anchor. `audit_log_chain`, a table of one row that never changes, keeps the anchor with the number of rows it covers, the largest of their IDs and when it was made. The migration's ALTER TABLE holds the table's exclusive lock until it commits, so no row slips in between the anchor and the trigger.

This anchor covers every existing row, in order, without writing to any. It uses the chain's own canonical form and hash, so one definition serves both, and it is computed reading row after row in constant memory, in PL/pgSQL once and in Rust at every check. It cannot say which old row changed, only that one did: telling that would need a hash per old row, in a table of its own, which is more storage for rows that only predate this decision.

**Writing.** A `BEFORE INSERT` trigger on `audit_log` runs in the writer's transaction. It takes a transaction-level advisory lock (`pg_advisory_xact_lock`), reads the newest chained row from the index on `seq` (the anchor while there is none), and sets `seq` to the next number, `prev_hash` to that row's hash and `hash` from the row, whatever the INSERT said. The lock lasts until the writer's transaction ends, so writers queue on it; in READ COMMITTED the read after the lock is a statement of its own, which sees the row the previous writer committed, and within one transaction it sees the rows written before, by earlier statements or earlier rows of the same statement. A write reads one index entry and one row, never the chain. `record`, `by_user` and any other INSERT are chained alike, and `record` is unchanged.

A writer in a REPEATABLE READ or SERIALIZABLE transaction reads with the snapshot it took first, which can miss the newest row; it then takes a number that already exists, and the unique index refuses the row. The chain cannot fork, whatever the isolation level; such a writer fails and can retry. No transaction of the server writes the audit log at those levels today.

The server's role reads `audit_log_chain` but may not insert, update or delete there (`db::roles::WITHHELD`), and a trigger refuses any change of its row, even by the owner.

**Cost.** Audit writes are serialized from their INSERT to the end of their transaction. Every transaction that writes the audit log writes it after its other changes, just before committing, so the wait is short and the lock is never taken before another one, which keeps it out of deadlock cycles. Keep it that way: a transaction that takes other locks after its audit row can deadlock with another writer, and PostgreSQL then aborts one of the two. Measured on a development machine with PostgreSQL 19: 300 audit rows in 300 transactions in half a second, 200,000 rows in one statement in under 6 seconds.

**Verification.** `audit_chain::verify` recomputes everything in Rust (ring's SHA-256), apart from the trigger, in one REPEATABLE READ, READ ONLY snapshot so that rows written meanwhile do not look like a break, reading 5,000 rows per statement so that no statement runs long and memory stays flat. It reads the anchor, then the rows without `seq` in `id` order (those the anchor covers fold into it; any other was written with the chain switched off), then the chained rows in `seq` order. It reports the first break in this order, with the entry's ID, `seq`, time and action where one entry shows it:

| Reason | Meaning |
| --- | --- |
| `anchor` | the rows from before the chain no longer match the anchor (one changed, removed or added) |
| `gap` | sequence numbers are missing before the entry: entries were removed |
| `prev_hash` | the entry does not follow the one before it, which was replaced, or entries were reordered |
| `hash` | the entry no longer matches its hash: it was changed |
| `unchained` | the entry has no hash: it was written with the chain switched off |

It also gives the hash of the newest entry that checks out. A check reads every row once (220,000 rows in under 2 seconds in a debug build); it runs on demand, never as part of a write.

**Where it shows.** `monitorflow-server audit verify` prints one sentence and exits 1 when the chain breaks; it changes nothing and runs with `database_url`. `GET /api/audit-log/chain`, also under `/api/v1` and in the OpenAPI document, returns the same report to global administrators only, since the log spans every customer; each central server checks at most once a minute, concurrent requests waiting for the same check, and `checked_at` says when the answer was made. The Audit log page shows global administrators "Audit log intact" or the first entry where the chain breaks, read once when the page opens rather than at each refresh of its list.

**Backups and restores.** A backup is a `pg_dump` of the whole database and `deploy/restore.sh` restores all of it (ADR-0058). Rows come back with their `seq` and hashes and `audit_log_chain` with its anchor, and PostgreSQL creates triggers after loading data, so nothing is chained again and the chain verifies. The log is then the backup's: entries written after the backup are gone, and the chain cannot show it. A hash of the newest entry written down earlier tells: `SELECT seq, id FROM audit_log WHERE hash = decode('<hash>', 'hex')` finds that entry while it is still there. Restoring only some tables, or loading audit rows by hand, is not supported: rows loaded with INSERT or COPY while the trigger is on are chained again as new entries with new hashes, so their old hashes, the proof of what came before, are lost, and a database without its `audit_log_chain` row cannot be verified. Moving to a new PostgreSQL major version is a backup and a restore (ADR-0196) and keeps the chain the same way.

## Consequences

- A row changed, added, moved or removed from the middle behind the triggers is found, and so is a changed row from before the chain. Removing the newest rows leaves a shorter chain that verifies, and someone who can switch the triggers off and recompute every hash after a point is not found by the database alone: a hash of the newest entry kept outside it is what shows both. Copying it elsewhere on a schedule (logs, a signed export) is the follow-up that closes this, as ADR-0042 already says for the remediation history.
- Nothing may ever remove audit rows. A retention period for the audit log would need a new decision, such as a checkpoint row that anchors what follows.
- The canonical form depends on PostgreSQL's text of `jsonb` and on `to_char`, stable for years. A change there would show as a break on every entry after an upgrade; the version element allows a format 2.
- The rows from before this migration are protected as a block: a check says that one of them changed, not which.

## Alternatives considered

- **A head row updated at every write**, as the incident row of ADR-0042, locked with `SELECT ... FOR UPDATE` instead of the advisory lock. A transaction that writes many audit rows then makes PostgreSQL walk every version of that row it left: 200,000 rows in one transaction took more than ten minutes, against under 6 seconds with the index. Removing the newest rows would show only to someone who did not also fix the head, which whoever can remove them can do.
- **A separate table of links**, written at commit by a deferred trigger, so that the lock lasts only for the commit. Rows of `audit_log` would carry no hash of their own, and a link written apart from its row is one more thing to keep consistent.
- **Hashes computed in Rust in `record`.** It would need the previous hash, so a lock and a second statement in the caller's transaction, which `record`'s single executor cannot give, and writers that skip `record` would break the chain.
- **A chain per customer.** It would serialize less, but many rows (system actions, global settings) belong to no customer, and a row's customer could be argued about later.
