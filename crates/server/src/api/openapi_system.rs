//! The public API's description of the central server itself: health,
//! updates of the server, backups, the certificate authority and the
//! audit log's hash chain.
//! Merged into the document by [`super::openapi::build`].

#![allow(dead_code)] // The functions exist for their `#[utoipa::path]`.

use serde_json::json;
use utoipa::openapi::OpenApi as Document;
use utoipa::{Modify, OpenApi, ToSchema};

use super::openapi::{Common, ErrorBody};
use super::{backups, certificate_authority, health, server_update};
use crate::audit_chain::{BrokenEntry, ChainBreak, ChainReport};

#[derive(OpenApi)]
#[openapi(
    paths(
        live, ready, update_status, check_update, start_update, update_history, set_automatic_update, list_backups,
        start_backup,
        download_backup, ca, start_ca_change, next_ca_step, audit_chain,
    ),
    components(schemas(BackupArchive, ChainReport, ChainBreak, BrokenEntry)),
    modifiers(&Common, &Unauthenticated),
    tags(
        (name = "health", description = "Probes for load balancers and monitoring: whether the \
central server's process serves requests and whether its database answers. They need no key and \
say nothing beyond up or down."),
        (name = "server-update", description = "Updates of the central server itself, carried out \
by the updater service of the compose deployment: what runs, whether a newer signed release exists, \
and the request that installs one. The updater takes a backup first and rolls back by itself when \
the new version does not start. A global administrator's; with a key, access \"Administer\", reach \
\"Everything\" and the \"updates\" area."),
        (name = "backups", description = "Backups of the whole central server, taken by the \
updater: once a day, before each update and on request; the 7 latest are kept. A backup holds the \
database of every customer and the server's keys, including the certificate authority's, so only \
a global administrator lists, takes or downloads them; with a key, access \"Administer\", reach \
\"Everything\" and the \"administration\" area. Every download is in the audit log."),
        (name = "certificate-authority", description = "The certificate authority that signs the \
certificates of the central server, relays and agents for mTLS. These operations show when it \
expires and change it, planned or after a suspected compromise; they never hand out a key or a \
certificate. A global administrator's; with a key, access \"Administer\", reach \"Everything\" and \
the \"administration\" area."),
        (name = "audit-log", description = "The audit log is hash-chained (ADR-0236): each entry \
carries the hash of the one before it and its own, so an entry changed, added or removed from the \
middle by someone who can switch the database's protections off breaks the chain. This says \
whether it holds. The log spans every customer, so it is a global administrator's; with a key, \
access \"Administer\", reach \"Everything\" and the \"administration\" area."),
    )
)]
pub(super) struct SystemDoc;

/// Health needs no key: it has no rate limit and is never refused.
struct Unauthenticated;

impl Modify for Unauthenticated {
    fn modify(&self, doc: &mut Document) {
        for path in ["/api/v1/health", "/api/v1/health/ready"] {
            let Some(op) = doc.paths.paths.get_mut(path).and_then(|i| i.get.as_mut()) else {
                continue;
            };
            op.security = Some(vec![
                utoipa::openapi::security::SecurityRequirement::default(),
            ]);
            for status in ["400", "401", "403", "404", "429"] {
                op.responses.responses.remove(status);
            }
        }
    }
}

/// A backup file: a gzip-compressed tar archive.
#[derive(ToSchema)]
#[schema(value_type = String, format = Binary)]
struct BackupArchive(Vec<u8>);

/// Check the server is up
///
/// Answers 200 while the central server's process serves requests. Needs
/// no key and counts against no rate limit; also served at `/api/health`.
#[utoipa::path(get, path = "/api/v1/health", tag = "health",
    responses((status = 200, description = "The process serves requests", body = health::Status, example = json!({ "status": "ok" }))))]
fn live() {}

/// Check the server is ready
///
/// Answers 200 when PostgreSQL answers a trivial query within 2 seconds,
/// 503 otherwise. Needs no key and counts against no rate limit; also
/// served at `/api/health/ready`.
#[utoipa::path(get, path = "/api/v1/health/ready", tag = "health",
    responses(
        (status = 200, description = "The database answers", body = health::Status, example = json!({ "status": "ready" })),
        (status = 503, body = health::Status, description = "The database does not answer",
            example = json!({ "status": "unavailable" })),
    ))]
fn ready() {}

/// Read the server's update status
///
/// The running version, what the updater service last reported, the last
/// update with its steps (the updater's own words), its `milestones` in
/// order (`verified`, `images_pulled`, `backed_up`, `database_migrated`,
/// `server_restarted`, `agents_ready`) each with when it was reached, and
/// a newer release the daily check saw.
/// `updater.running.database` is PostgreSQL's version. `database` is the
/// last move of the database to another PostgreSQL major version, which an
/// update makes when the release's compose file changes that version: the
/// server stops, a backup is taken and loaded into the new version on a
/// volume of its own, and every table is counted on both sides. `state` is
/// `running`, `succeeded`, `failed` (refused before anything stopped,
/// nothing changed) or `rolled_back` (undone: the previous version runs
/// again on its data, which was never written). After a success the
/// previous version's volume, `previous_volume`, is kept until
/// `previous_kept_until` and until a backup of the new database succeeds,
/// then removed. `null` when no move ever ran.
/// `automatic` says whether and when the server installs new releases by
/// itself, as `PUT /api/v1/server-update/automatic` sets it.
/// `enabled` is false when the deployment has no updater (a package
/// install, for one): updates are then done by hand. Changes nothing.
#[utoipa::path(get, path = "/api/v1/server-update", tag = "server-update",
    responses((status = 200, description = "The update status", body = server_update::UpdateView, example = json!({
        "running_version": "0.4.0",
        "enabled": true,
        "source": "https://releases.example.com/monitorflow",
        "updater": {
            "version": "0.4.0",
            "heartbeat_at": "2026-11-14T09:30:12Z",
            "alive": true,
            "running": {
                "version": "0.4.0",
                "server_image": "registry.example.com/monitorflow-server@sha256:5d41402abc4b2a76b9719d911017c592ae2fb4fa6bdd6a8e3f9d22c2f2e6e3a1",
                "web_image": "registry.example.com/monitorflow-web@sha256:7b52009b64fd0a2a49e6d8a939753077792b0554aa1b6c4d13e2c9ab0f5c1e8d",
                "updater_image": "registry.example.com/monitorflow-updater@sha256:e4da3b7fbbce2345d7772b0674a318d5c0a2b3f0e4b8a7d6c5e4f3a2b1c0d9e8",
                "database": "19.0"
            }
        },
        "update": {
            "id": "3f1c2a9e-8b7d-4c6e-9a51-2d0e7f4b6c18",
            "from": "0.3.2",
            "to": "0.4.0",
            "requested_by": "admin",
            "state": "succeeded",
            "steps": [
                { "at": "2026-11-12T20:00:03Z", "message": "release 0.4.0 verified: server, web and updater images" },
                { "at": "2026-11-12T20:00:41Z", "message": "images pulled" },
                { "at": "2026-11-12T20:01:40Z", "message": "database and server data saved to monitorflow-backup-20261112T200005Z-update.tar.gz" },
                { "at": "2026-11-12T20:01:41Z", "message": "new images pinned; migrating the database" },
                { "at": "2026-11-12T20:01:52Z", "message": "recreating server and web" },
                { "at": "2026-11-12T20:02:30Z", "message": "server 0.4.0 is healthy" },
                { "at": "2026-11-12T20:03:05Z", "message": "agent release 0.4.0 cached for agents" }
            ],
            "error": null,
            "backup": "monitorflow-backup-20261112T200005Z-update.tar.gz",
            "migrated": true,
            "started_at": "2026-11-12T20:00:01Z",
            "finished_at": "2026-11-12T20:03:05Z"
        },
        "milestones": [
            { "kind": "verified", "done_at": "2026-11-12T20:00:03Z" },
            { "kind": "images_pulled", "done_at": "2026-11-12T20:00:41Z" },
            { "kind": "backed_up", "done_at": "2026-11-12T20:01:40Z" },
            { "kind": "database_migrated", "done_at": "2026-11-12T20:01:52Z" },
            { "kind": "server_restarted", "done_at": "2026-11-12T20:02:30Z" },
            { "kind": "agents_ready", "done_at": "2026-11-12T20:03:05Z" }
        ],
        "requested": false,
        "database": {
            "from": 17,
            "to": 19,
            "state": "succeeded",
            "error": null,
            "backup": "monitorflow-backup-20261112T200401Z-update.tar.gz",
            "tables_checked": 214,
            "rows_checked": 1843920,
            "previous_volume": "monitorflow_pgdata",
            "previous_kept_until": "2026-11-19T20:06:12Z",
            "started_at": "2026-11-12T20:03:58Z",
            "finished_at": "2026-11-12T20:06:12Z"
        },
        "available": null,
        "channel": "regular",
        "automatic": {
            "enabled": true,
            "time": "03:00",
            "time_zone": "Europe/Paris",
            "next_at": "2026-11-15T02:00:00Z"
        }
    }))))]
fn update_status() {}

/// Check for a newer release
///
/// Fetches the latest release of the server's `channel` from `source` and
/// verifies its signature, as the updater will before installing it, and
/// records what it saw as the daily check does. The `regular` channel is
/// the latest release; the `tested` channel, followed while a license key
/// is valid, is the release named by the signed `tested.json` next to it
/// (ADR-0147). Installs nothing; safe to repeat. Answers 200 even
/// when the source cannot be reached: `reachable` and `error` say so.
#[utoipa::path(post, path = "/api/v1/server-update/check", tag = "server-update",
    responses((status = 200, description = "What the source offers", body = server_update::CheckResult, example = json!({
        "source": "https://releases.example.com/monitorflow",
        "running_version": "0.4.0",
        "channel": "regular",
        "reachable": true,
        "error": null,
        "latest": {
            "version": "0.4.1",
            "newer": true,
            "release_notes_url": "https://releases.example.com/monitorflow/0.4.1/notes",
            "images": {
                "server": "registry.example.com/monitorflow-server@sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
                "web": "registry.example.com/monitorflow-web@sha256:60303ae22b998861bce3b28f33eec1be758a213c86c93c076dbe9f558c11c752",
                "updater": "registry.example.com/monitorflow-updater@sha256:fd61a03af4f77d870fc21e05e7e80678095c92d808cfb3b5c279ee04c74aca13",
                "mirror": null
            },
            "web_changes": true,
            "updater_changes": false,
            "agent_release_cached": false
        }
    }))))]
fn check_update() {}

/// Update the server
///
/// Asks the updater to install `version`: it verifies the release, takes a
/// backup, replaces the images and checks the new server answers, rolling
/// back to the previous images if it does not. The central server restarts
/// meanwhile, so requests may fail for a short while; follow the update with
/// `GET /api/v1/server-update`, whose `update.id` is the `id` answered here.
/// Audited as `server.update` with the versions from and to.
///
/// Errors: 400 `invalid` when `version` is not a release version or not
/// newer than the running one; 409 `conflict` when the deployment has no
/// updater, the updater is not running, or an update is already under
/// way. A second request while the first runs is refused with 409, so a
/// retry never installs twice.
#[utoipa::path(post, path = "/api/v1/server-update", tag = "server-update",
    request_body(content = server_update::StartRequest, example = json!({ "version": "0.4.1" })),
    responses(
        (status = 202, description = "Asked of the updater", body = server_update::Started,
            example = json!({ "id": "8c2f6d1e-4b3a-4f9e-a7c5-0d1b2e3f4a5b" })),
        (status = 409, body = ErrorBody, description = "No updater, updater not running, or an update under way: `conflict`"),
    ))]
fn start_update() {}

/// Set when the server updates itself
///
/// With `enabled`, the central server looks for a new release every day at
/// `time` in `time_zone` and installs it, as `POST /api/v1/server-update`
/// does: release verified, backup first, rolled back when the new version
/// does not start. The server and the web interface restart meanwhile.
/// When the release source or the updater does not answer, it tries again
/// for an hour, then the next day. It never installs by itself a version
/// that was rolled back before; ask for that one with
/// `POST /api/v1/server-update`. It installs the releases of the server's
/// `channel`. A time already past today counts from tomorrow. Replaces the
/// whole setting; safe to repeat. Audited as `server.automatic_update`,
/// and each update as `server.update` by the system.
///
/// Errors: 400 `invalid` for a time not `HH:MM` or an unknown time zone;
/// 409 `conflict` when turning it on in a deployment without an updater.
#[utoipa::path(put, path = "/api/v1/server-update/automatic", tag = "server-update",
    request_body(content = server_update::AutomaticRequest,
        example = json!({ "enabled": true, "time": "03:00", "time_zone": "Europe/Paris" })),
    responses(
        (status = 200, description = "The setting saved", body = server_update::AutomaticView, example = json!({
            "enabled": true,
            "time": "03:00",
            "time_zone": "Europe/Paris",
            "next_at": "2026-11-15T02:00:00Z"
        })),
        (status = 409, body = ErrorBody, description = "Turned on without an updater: `conflict`"),
    ))]
fn set_automatic_update() {}

/// List the server's updates
///
/// The central server's updates, newest first: the versions from and to,
/// who asked (`automatic-update` for the server itself, `null` when the updater started it from the command line, or
/// it is not known), when it started and ended, and its `result`:
/// `in_progress`, `succeeded`, `failed` (nothing changed), `rolled_back`
/// (the previous version runs again, `error` says why) or `unknown`.
/// Updates asked for before this history are copied from the audit log
/// without their end; for those, and for one whose end the server did not
/// see, `result` is `succeeded` with `inferred` when a later update started
/// from the version it installed or the server runs it (ADR-0172).
/// Changes nothing.
#[utoipa::path(get, path = "/api/v1/server-update/history", tag = "server-update",
    params(server_update::HistoryParams),
    responses(
        (status = 200, description = "The updates, newest first", body = server_update::History, example = json!({
            "updates": [{
                "id": "8c2f6d1e-4b3a-4f9e-a7c5-0d1b2e3f4a5b",
                "from": "0.4.0",
                "to": "0.4.1",
                "requested_by": "admin",
                "started_at": "2026-11-21T21:05:57Z",
                "finished_at": "2026-11-21T21:06:56Z",
                "result": "succeeded",
                "error": null,
                "inferred": false
            }, {
                "id": "3f1c2a9e-8b7d-4c6e-9a51-2d0e7f4b6c18",
                "from": "0.3.2",
                "to": "0.4.0",
                "requested_by": "admin",
                "started_at": "2026-11-12T20:00:01Z",
                "finished_at": null,
                "result": "succeeded",
                "error": null,
                "inferred": true
            }]
        })),
        (status = 400, body = ErrorBody, description = "`invalid`: `limit` outside 1 to 200"),
    ))]
fn update_history() {}

/// List backups
///
/// The last backup, running or finished, when the next automatic one is
/// due, and the files kept, newest first. `downloads` says whether the
/// files can be downloaded through the API; when `host_dir` is true they
/// sit in a host directory only root can read, and are copied from there.
/// Changes nothing.
#[utoipa::path(get, path = "/api/v1/backups", tag = "backups",
    responses((status = 200, description = "Backups and their state", body = backups::BackupsView, example = json!({
        "enabled": true,
        "downloads": true,
        "host_dir": false,
        "updater_alive": true,
        "requested": false,
        "keep": 7,
        "last": {
            "id": "daily-20261114",
            "kind": "daily",
            "requested_by": "",
            "state": "succeeded",
            "error": null,
            "warning": null,
            "file": "monitorflow-backup-20261114T030000Z-daily.tar.gz",
            "started_at": "2026-11-14T03:00:00Z",
            "finished_at": "2026-11-14T03:02:41Z"
        },
        "last_success_at": "2026-11-14T03:02:41Z",
        "next_at": "2026-11-15T03:00:00Z",
        "files": [{
            "name": "monitorflow-backup-20261114T030000Z-daily.tar.gz",
            "size": 48_213_771,
            "created_at": "2026-11-14T03:00:00Z",
            "kind": "daily"
        }]
    }))))]
fn list_backups() {}

/// Back up now
///
/// Asks the updater for a backup of the database and the server's data
/// directory. Answers at once; the backup shows as `last` in
/// `GET /api/v1/backups` once the updater takes it, and the oldest file
/// beyond 7 is removed when it ends. Audited as `server.backup`.
///
/// Errors: 409 `conflict` when the deployment has no updater, the updater
/// is not running, or a backup is already running or asked for. A second
/// request while one runs is refused, so a retry never takes two.
#[utoipa::path(post, path = "/api/v1/backups", tag = "backups",
    responses(
        (status = 202, description = "Asked of the updater", body = backups::Started,
            example = json!({ "id": "c7a1e2f3-9d84-4b6a-8e1f-2a3b4c5d6e7f" })),
        (status = 409, body = ErrorBody, description = "No updater, updater not running, or a backup under way: `conflict`"),
    ))]
fn start_backup() {}

/// Download a backup
///
/// The file itself, `application/gzip`, served as an attachment with
/// `Cache-Control: no-store`; `Range` requests are honoured. It is a tar
/// archive of `manifest.json` (format, time, server version, latest
/// migration), `database.dump` (`pg_dump` custom format of the whole
/// database: every customer's servers, sites, incidents, commands, users
/// with their password hashes, API key hashes and the audit log) and
/// `serverdata/`, the server's data directory: the certificate
/// authority's private key, the key that signs commands to agents, the
/// key that opens the stored SMTP passwords, webhook secrets and AI key,
/// and the mirror signing key. Whoever holds the file can read all of
/// that and act as the central server towards every agent and relay;
/// keep it as you would those keys.
///
/// Only a global administrator, or a key with access "Administer", reach
/// "Everything" and the "administration" area, may download one. Each
/// download is audited as `server.backup.download` with the file name.
///
/// Errors: 404 `not_found` for a name the updater did not write or a file
/// already rotated away; 409 `conflict` when the backups volume is not
/// mounted in the server or only root can read it on the host.
#[utoipa::path(get, path = "/api/v1/backups/{name}", tag = "backups",
    params(("name" = String, Path, description = "A `name` from `files`, like `monitorflow-backup-20261114T030000Z-daily.tar.gz`")),
    responses(
        (status = 200, description = "The backup archive", content_type = "application/gzip", body = BackupArchive),
        (status = 409, body = ErrorBody, description = "Backups cannot be read by the server: `conflict`"),
    ))]
fn download_backup() {}

fn ca_example() -> serde_json::Value {
    json!({
    "fingerprint": "3b1f6c0e9a7d2f4b8c5e1a0d9f7b3c6e2a4d8f0b1c3e5a7d9f2b4c6e8a0d1f3b",
    "created_at": "2025-03-01T10:00:00Z",
    "expires_at": "2035-03-01T10:00:00Z",
    "expires_soon": false,
    "auto_change_at": "2034-09-02T10:00:00Z",
    "rotation": {
        "stage": "introduced",
        "emergency": false,
        "started_at": "2026-11-14T09:00:00Z",
        "switched_at": null,
        "distrust_at": null,
        "other_fingerprint": "a9c4e2b7d1f0836e5c2a9b4d7f1e0c3a8b6d2f5e9c1a4b7d0e3f6a9c2b5d8e1f",
        "total": 12,
        "done": 11,
        "waiting": [{
            "role": "agent",
            "peer_id": "6f2d1c4b-8a3e-4d7f-9b0c-1e2a3b4c5d6e",
            "name": "web-1",
            "last_seen_at": "2026-11-14T08:55:10Z",
            "not_after": "2027-02-10T00:00:00Z",
            "moved": false,
            "trusts_all": false,
            "too_old": false,
            "cut_off": false
        }]
    },
    "restored_retired_at": null,
    "cut_off": []
    })
}

/// Read the certificate authority
///
/// Its fingerprint, when it expires and when a planned change starts by
/// itself (180 days before), the change under way with how many servers
/// and relays moved, and those cut off by an emergency change. Shows no
/// key and no certificate. 409 `conflict` when this server has no
/// certificate authority of its own.
#[utoipa::path(get, path = "/api/v1/certificate-authority", tag = "certificate-authority",
    responses(
        (status = 200, description = "The certificate authority", body = certificate_authority::CaView, example = ca_example),
        (status = 409, body = ErrorBody, description = "No certificate authority on this server: `conflict`"),
    ))]
fn ca() {}

/// Change the certificate authority
///
/// Makes a new certificate authority. Planned (`emergency` false), the
/// new one is first only trusted: servers and relays learn to trust it
/// over their next connections, then it issues once all have moved, then the old one is retired
/// and its key destroyed, each step taken by the server by itself. In an
/// emergency the new one issues at once and the old one stops being
/// trusted 24 hours later: servers and relays that have not connected by
/// then must be installed again. An emergency request during a planned
/// change switches it at once. Audited as `ca.rotation.start`; agents and
/// relays receive the new trust over their next connections, no command
/// is sent.
///
/// Errors: 409 `conflict` when a change is already under way, when more
/// than one central server instance is running, or when this server has
/// no certificate authority.
#[utoipa::path(post, path = "/api/v1/certificate-authority/rotation", tag = "certificate-authority",
    request_body(content = certificate_authority::StartRequest, example = json!({ "emergency": false })),
    responses(
        (status = 202, description = "Started; the certificate authority as it now stands", body = certificate_authority::CaView, example = ca_example),
        (status = 409, body = ErrorBody, description = "A change under way, several instances, or no CA: `conflict`"),
    ))]
fn start_ca_change() {}

/// Take the next step of the change now
///
/// Takes the next step without waiting for the servers and relays that
/// have not moved: makes the new certificate authority the one that
/// issues, or retires the old one and destroys its key. Those not moved
/// when the old one is retired must be installed again; `waiting` lists
/// them first. Audited as `ca.rotation.switch` or `ca.rotation.retire`
/// with how many had not moved. Not safe to repeat: a second call takes
/// the step after.
///
/// Errors: 409 `conflict` when no change is under way, more than one
/// central server instance runs, or this server has no certificate
/// authority.
#[utoipa::path(post, path = "/api/v1/certificate-authority/rotation/next", tag = "certificate-authority",
    responses(
        (status = 200, description = "Step taken; the certificate authority as it now stands", body = certificate_authority::CaView, example = ca_example),
        (status = 409, body = ErrorBody, description = "No change under way, several instances, or no CA: `conflict`"),
    ))]
fn next_ca_step() {}

/// Verify the audit log's hash chain
///
/// Recomputes every hash of the audit log and says whether the chain is
/// intact, or gives the first break: `anchor` (an entry from before the
/// chain began was changed, removed or added), `gap` (entries removed
/// before `broken_at`), `prev_hash` (`broken_at` does not follow the entry
/// before it), `hash` (`broken_at` was changed) or `unchained`
/// (`broken_at` was written with the chain switched off). Removing the
/// newest entries leaves a shorter chain that verifies: compare
/// `head_hash` with one kept from an earlier answer.
///
/// A check reads every entry, so each central server checks at most once
/// a minute and gives the same answer meanwhile; `checked_at` says when it
/// read the log. Changes nothing, and is not audited.
#[utoipa::path(get, path = "/api/v1/audit-log/chain", tag = "audit-log",
    responses(
        (status = 200, description = "Whether the chain holds", body = ChainReport, example = json!({
            "valid": false,
            "entries": 1840,
            "anchored": 412,
            "anchored_at": "2027-01-13T17:00:00Z",
            "reason": "hash",
            "broken_at": {
                "id": 2257,
                "seq": 1841,
                "occurred_at": "2027-01-20T09:14:03.120Z",
                "action": "user.grant"
            },
            "head_hash": "5f1d0c3be2a94c7781f6e0d2b8a31c4e9d07f6a2b5c8e1d4f7a0b3c6d9e2f5a8",
            "checked_at": "2027-01-21T08:00:00Z"
        })),
    ))]
fn audit_chain() {}
