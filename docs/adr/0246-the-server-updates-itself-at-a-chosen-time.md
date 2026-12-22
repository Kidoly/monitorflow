# ADR-0246: The server updates itself at a chosen time

Date: 2026-12-22
Status: accepted; extends ADR-0056 (updating the server from the web interface) and ADR-0061 (update available)

## Context

Agents and relays follow the server's version by themselves (ADR-0055), but the server only updates when a global administrator clicks "Update to". The owner asked for an option to update MonitorFlow automatically, at a set hour, so that the restart happens when nobody needs it.

## Decision

**One setting, off by default: on or off, a local time, a time zone.** It lives in the table `server_auto_update`, one row, on the Server update page and in `PUT /api/v1/server-update/automatic`. Global administrators only, audited as `server.automatic_update`.

**At that time the server does what the two buttons do.** It asks the release source for the latest release of its channel (ADR-0147), verified with the built-in keys, and leaves the updater the same request as a person would. The updater still verifies the release itself, backs up and rolls back (ADR-0056). The history and the audit log name `automatic-update`, a `system` actor.

**It has one hour to start.** If the source or the updater does not answer, or an update runs already, it tries again every 5 minutes within the hour, then waits for the next day. A server that was off at 03:00 and starts at noon does not restart again at noon. A time that already started when the setting is saved counts from the next day.

**A version that was rolled back is never installed again by itself.** Each try stops the server for minutes, and nothing says the next one would end better. A person may still ask for it; the next release is tried normally. An update that failed before changing anything, like a download cut short, is tried again the next day.

**Every central server runs the timer, not only the leader (ADR-0089).** Only the first central server shares a volume with an updater, and the leader may be another one. The day's run is closed in the database before the request is written, so it is never sent twice.

Rejected:

- **On by default.** An update restarts the server and may migrate its database: the owner of the server chooses it.
- **Days of the week, or a delay after a release.** Not asked for. The tested channel already gives releases that ran for longer.

## Consequences

- A release published by mistake reaches servers with the option on the next night. Its signature, the backup and the rollback are the protections, as for a click.
- Agents that update automatically follow the server the same night.
- Added central servers (ADR-0100) are not updated by the updater: they still need the installer after each update, so the guide advises against the option with several central servers.
