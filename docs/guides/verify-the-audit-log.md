---
title: "How to check that nobody changed MonitorFlow's audit log"
description: "Check that every audit log entry is still as it was written, on the Audit log page, with one command or through the API, and keep a hash elsewhere to see later whether entries went missing."
slug: verify-the-audit-log
lang: en
translation: verifier-le-journal-d-audit
---

# How to check that nobody changed MonitorFlow's audit log

MonitorFlow writes every change to its audit log: who did what, when, and to what. The central server's database role can add entries and read them, never change or delete them. Someone with the database owner's password, or with the database's files, could still change the log behind MonitorFlow's back. That is why each entry carries the hash of the entry before it and its own: an entry changed, removed or added outside MonitorFlow breaks the chain, and a check finds where.

## What you get

- **A plain answer on the Audit log page**, for global administrators: "Audit log intact", or the first entry where the chain breaks and why.
- **One command on the central server** that says the same and exits 1 when the chain breaks, for a script or a scheduled job.
- **The same answer in the public API**: `GET /api/v1/audit-log/chain`.
- **Nothing to set up.** Every new entry is chained as it is written.

## Before you start

- A global administrator account. An API key needs the Administration area.
- For the command, a terminal on the central server's machine, as root or as a member of its `docker` group.

## Check the chain

**On the page.** Open **Remediation › Audit log**. Above the list, a line says either "Audit log intact: 2,252 entries verified." or where the chain breaks: the entry's number, when it was written, its action, and why. A check reads the whole log, so the central server checks at most once a minute and gives the same answer meanwhile.

**With a command.** From `/opt/monitorflow` on the central server's machine:

```sh
sudo docker compose -f deploy/docker-compose.yml exec server monitorflow-server audit verify
```

It changes nothing and takes about a second per 200,000 entries:

```
Audit log intact: 1840 entries chained since 2027-01-13T17:00:00Z, 412 entries from before covered by the anchor. Hash of the newest entry: 5f1d0c3be2a94c7781f6e0d2b8a31c4e9d07f6a2b5c8e1d4f7a0b3c6d9e2f5a8.
```

**Through the API.** `GET /api/v1/audit-log/chain` answers `valid`, the number of entries, and for a break `reason` and `broken_at`. `head_hash` is the hash of the newest entry.

## When the chain breaks

Nothing done in MonitorFlow can break it: someone wrote to the database directly. The reason says how:

| On the page | In the API | What happened |
| --- | --- | --- |
| it was changed after it was written | `hash` | The entry no longer matches its own hash. |
| it does not follow the entry before it | `prev_hash` | The entry before it was changed and given a new hash, or entries between them were removed. |
| entries before it were removed | `gap` | Entries were deleted in the middle of the log. |
| it was written with the chain switched off | `unchained` | The entry was added with the chain's trigger turned off. |
| breaks among the entries written before it began | `anchor` | An entry older than the chain was changed, removed or added. |

What to check first:

1. Who has the database owner's password (`POSTGRES_PASSWORD` in `deploy/.env`), a shell on the machine, or a copy of its disks.
2. The entry in the newest backup taken before the time shown, restored on another machine, to see what it said.

MonitorFlow never rewrites the log, so the break stays and the check keeps reporting it. It shows only the first break: keep a backup from before it.

## Keep a hash somewhere else

A chain whose newest entries were removed is shorter, and still verifies. To notice it, copy the hash of the newest entry (the end of the command's answer, or `head_hash`) outside the central server from time to time, for example from a nightly job. Later, check that the entry is still there:

```sh
sudo docker compose -f deploy/docker-compose.yml exec postgres psql -U monitorflow -d monitorflow \
  -c "SELECT seq, id, occurred_at FROM audit_log WHERE hash = decode('<hash>', 'hex')"
```

No row means that this entry, and maybe the ones after it, was removed or rewritten.

## After a restore

Restoring a backup brings the log back as it was, chain included, and it still verifies. Entries written after the backup are gone, and only a hash kept earlier shows it. Restore whole backups only: tables restored on their own, or entries loaded by hand, break the chain.

## Entries from before the chain

Entries written before the update that brought the chain have no hash of their own. When that update ran, one hash was taken over all of them, in order, and the first chained entry follows it. A check therefore says that one of them changed, not which.

The design is in [ADR-0236](../adr/0236-hash-chained-audit-log.md).
