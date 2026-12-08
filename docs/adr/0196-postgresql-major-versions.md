# ADR-0196: Moving the database to a new PostgreSQL major version

Date: 2026-12-08
Status: accepted; amends ADR-0087 (the compose file follows the release) and ADR-0065 (the installer)

## Context

Dependabot proposed PostgreSQL 19 for the compose files, which ran PostgreSQL 17. PostgreSQL refuses a data directory that another major version wrote, and the `pgdata` volume of every server holds PostgreSQL 17's. An update from the web interface puts the release's compose file in place (ADR-0087): with the new image alone, PostgreSQL would not start, the previous file would come back, and the server would stay on PostgreSQL 17 for good.

The official image also changed in PostgreSQL 18. It keeps its data in `/var/lib/postgresql/<major>/docker` and declares `/var/lib/postgresql` as its volume. It refuses to start when `/var/lib/postgresql/data`, the mount the compose files used, is a mount point, even an empty one. So the new image alone breaks new installs too.

What the move must guarantee: no data lost; the previous data kept until the new version has proven itself; after any failure, the server back on the previous version, running; a status people can read in the web interface and the public API; and the same for every later major version, not for 19 only.

## Decision

### Dump and restore, through the backup

The data moves by a backup, as the updater takes every day and before each update (ADR-0058), whose dump is loaded into the new version. The dump is a `pg_dump -Fc` run inside the running PostgreSQL container, so by the previous version's `pg_dump`, which a newer `pg_restore` reads. The load is `deploy/restore.sh`'s (`pg_restore --single-transaction --exit-on-error`, ADR-0058). Both are tested already, and both run in the hardened, read-only containers of ADR-0126.

`pg_upgrade` was rejected. It needs the binaries of both versions in one container, which no official image has; third-party images exist for each pair of versions, outside the pinned set. Its fast mode, `--link`, leaves the previous data unusable once the new version starts, so it gives up the way back; its copy mode needs the same disk as a restore. A restore is slower, minutes per gigabyte, but MonitorFlow's database holds configuration, inventory and history: metrics and logs are in VictoriaMetrics and VictoriaLogs.

### One volume per major version

The compose file mounts `pgdata-19` at `/var/lib/postgresql`, the image's own layout. A new major version starts on an empty volume of its own and gets the dump; the previous volume is never written. Putting the previous compose file back runs the previous version on its data, as before the update: that is the way back.

So each major version renames the volume. A unit test of the updater, `postgres_volumes_follow_the_major_version`, fails a pull request that changes the image's major version and not the volume, in `docker-compose.yml` and `docker-compose.dev.yml`. If one slipped through anyway, the updater would refuse the move before stopping anything (below).

### When the updater moves the data

In ADR-0087's sequence, after writing the release's files and before applying them, the updater compares:

- what runs: the running `postgres` container, its `PGDATA`, the volume holding it, and the major version in its `PG_VERSION`;
- what the files run: `docker compose config`, the image (pulled), its `postgres --version` and `PGDATA`, and the volume holding that.

The same version on the same volume needs nothing. Otherwise the updater refuses, with nothing stopped (state `failed`), when the new version is older, when the new volume is the previous one, when the new volume exists already (it never removes a volume it did not create), when the data would be in a directory of the host, when PostgreSQL does not run, or when the free space where PostgreSQL keeps its data is less than twice the size of its databases. Then it puts the previous files back as for any other failure (ADR-0087). Otherwise it:

1. records the move in its own volume (`database-move.json`) and reports it as `running`;
2. stops the server, the web interface and the mirror tools, sets the server's role `NOLOGIN` and ends its sessions: other central servers write through that role (ADR-0100), and nothing may write once the data is saved;
3. takes a backup, as any other, and counts the rows of every table;
4. extracts the dump, removes the PostgreSQL container (the data stays in its volume), starts the new version on its volume, which the image initializes, and loads the dump;
5. counts the rows again: every table must have as many as before. `--single-transaction` already loads all or nothing; equal counts show that the dump held everything and that nothing wrote in between;
6. runs `db-migrate`, which creates the server's role and gives its rights, which a dump does not hold (ADR-0109);
7. applies the files and checks that the server reaches its stores, as before; then records the move as confirmed and reports it as `succeeded`.

### When it fails

After any failure from step 2 on, the server stops, the new version's container and volume go, the previous files come back, the previous version starts on its volume, the server's role may log in again, and the rest starts: state `rolled_back`. Nothing wrote to the previous data. A failure at step 7 comes after the server started on the new version: what it wrote there in that minute (agents coming back, their events) goes with the new volume. The backup stays in either case.

If the updater restarts in the middle, as on a reboot, it undoes the move at its next start, unless the move was already confirmed, in which case it finishes it. A move is not tried again at each start: the next update tries, as for any compose file that did not work (ADR-0087), or `install-compose` (below).

### After the move

The previous volume stays 7 days, and until a backup of the new database succeeds, which reads every row of it. Then the updater removes it and says so in the update's log. The backup taken for the move stays among the 7 newest.

### What people see

`status.json` gains `database`: `from`, `to`, `state` (`running`, `succeeded`, `failed`, `rolled_back`), `error`, `backup`, `tables_checked`, `rows_checked`, `previous_volume`, `previous_kept_until`, `started_at`, `finished_at`. `running` gains `database`, PostgreSQL's version. The update page shows both, and `GET /api/v1/server-update` returns them, documented in the OpenAPI document. The updater's steps go to the last update's log, as ADR-0087's do. The web interface is down while the data moves; the page shows the result when it comes back.

### The installer, the offline path and checkouts

ADR-0087 left updates from the command line out: the installer wrote the compose files itself, then ran `docker compose up`, which would start the new version on an empty volume. On an installed server the installer now asks the updater instead: `docker compose run --rm --no-deps updater install-compose`, with the updater service stopped meanwhile, so one updater writes the status. It is the same code as after an update from the web interface, with the same steps and the same way back. When the release's files are already in place but PostgreSQL still runs from the previous ones, it refuses rather than start the new version without the data. An installer run on a server whose compose file is gone, as after `--uninstall` that kept the data, refuses when only an older version's volume exists: it cannot start that version to save its data.

The offline path of ADR-0056 runs the same command after `update --dir`. A checkout follows git and is not the updater's to change: its documentation says to take a backup before pulling a new major version, and to restore it after.

### Development and tests

`docker-compose.dev.yml` follows the production volume naming; a developer's database starts empty on a new major version. The test compose files that keep PostgreSQL in a tmpfs or an anonymous volume mount it at `/var/lib/postgresql`. The Zabbix fixtures stay on PostgreSQL 16, as Zabbix's own setup does.

`deploy/update-test.sh` starts on PostgreSQL 17 with its data at the root of `pgdata`, as every server has it today, and 5000 rows of its own. After an update from the web interface it checks that the new version runs on a volume of its own with the same rows and checksum, that the previous volume is kept, and what the API reports. At the end, back on PostgreSQL 17 with a `CHECK` whose function reads a table by an unqualified name, which works in PostgreSQL 17 and fails the restore (`pg_restore` runs with an empty `search_path`), `install-compose` fails, and the test checks that PostgreSQL 17 runs again on its data, that the new volume is gone, and that the API says `rolled_back`. CI runs it in the `server-update` job.

### Dependabot

New major versions of `postgres` keep coming as pull requests. The mechanism does not depend on the versions, and CI moves real data from PostgreSQL 17 to whatever version the pull request's compose file runs. Such a pull request fails the volume test until a person renames the volume, which makes them look at the release notes.

## Consequences

- A new major version stops the server for a backup and a restore, minutes for a typical database. Minor versions keep their volume and need no move.
- The disk needs twice the database's size during the move, and keeps the previous volume for 7 days.
- Each major version renames a volume in the compose files, which a test enforces.
- The installer no longer writes the compose files of an installed server itself.
