//! The OpenAPI description of what helps choose a server's checks: the
//! values its sensors report now, the checks recommended from what its
//! agent saw (ADR-0134), and how many servers run each check. Merged into
//! the document by [`super::openapi::build`]; the router in `mod.rs`
//! serves the routes.

#![allow(dead_code)] // The functions exist for their `#[utoipa::path]`.

use serde_json::json;
use utoipa::OpenApi;

use super::openapi::{Common, ErrorBody};
use super::openapi_core::ex;
use super::{
    check_templates, checks, devices, jmx_test, recommendation_accept, recommendations,
    sensor_values, website_checks,
};
use crate::recommend;

#[derive(OpenApi)]
#[openapi(
    paths(sensor_values, website_checks, recommendations, dismiss_recommendation, restore_recommendation,
        accept_recommendations, check_usage, list_check_templates, test_jmx),
    components(schemas(recommend::Recommendation, recommend::Proposed, recommend::ProposedAlert, recommend::RecommendationNote,
        recommendation_accept::Accepted, recommendation_accept::CheckChange,
        recommendation_accept::ProposedRef, recommendation_accept::AlertChange,
        recommendation_accept::AddedView,
        check_templates::TemplateView, check_templates::ParamView, check_templates::MetricView,
        check_templates::AlertView, jmx_test::JmxTestRequest, jmx_test::JmxTested,
        devices::TestedCertificate)),
    modifiers(&Common),
)]
pub struct Doc;

fn recommendation() -> serde_json::Value {
    json!({
        "key": "postgresql",
        "title": "PostgreSQL is running",
        "name": {"en": "PostgreSQL", "fr": "PostgreSQL"},
        "evidence": ["postgresql@16-main.service is running", "port 5432 is listening"],
        "checks": [
            {"kind": "systemd", "params": {"units": "postgresql@16-main.service"}, "interval_ms": null,
             "alerts": [{"metric": "active", "comparison": "<", "warning": null, "critical": 1.0, "duration_s": 60}],
             "asks": []},
            {"kind": "postgresql", "params": {"host": "127.0.0.1", "port": "5432", "user": "monitorflow"},
             "interval_ms": null,
             "alerts": [{"metric": "up", "comparison": "<", "warning": null, "critical": 1.0, "duration_s": 120},
                        {"metric": "connections_ratio", "comparison": ">", "warning": 0.8, "critical": 0.95,
                         "duration_s": 300}],
             "asks": ["password"]}
        ],
        "note": {"en": "The PostgreSQL check signs in with a read-only account. Create it as a superuser with \
    `CREATE ROLE monitorflow LOGIN PASSWORD 'choose-a-long-password';` and `GRANT pg_monitor TO monitorflow;`, then \
    give its password in the form.",
                 "fr": "Le contrôle PostgreSQL se connecte avec un compte en lecture seule. Créez-le en \
    superutilisateur avec `CREATE ROLE monitorflow LOGIN PASSWORD 'un-long-mot-de-passe';` et \
    `GRANT pg_monitor TO monitorflow;`, puis donnez son mot de passe dans le formulaire."},
        "dismissed_by": null,
        "dismissed_at": null
    })
}

#[utoipa::path(get, path = "/api/v1/servers/{id}/sensor-values", tag = "sensors",
    summary = "Read the recent values of a server's sensors",
    description = "Every sensor the server runs (its effective configuration), each with the metric that \
stands for it (for an application check, its template's `primary`, with a series per container or node when \
it is `per` one) and, per instance seen, a sparkline of the last hour (30 points, one every two minutes, each the \
worst value of its step: the highest for usage, the lowest for what is left or up), the last value and its \
time. `reason` says why a sensor has no series at all (\"No data yet\") or why an instance's last sample is \
late (\"No data for 5 minutes\"). `failing` is true when the check does not work, and the sensor's `reason` \
then says why, in the agent's words: it refused the check, a permanent error stopped it, or its readings \
keep failing. An older agent does not report the last kind; its check is `failing` once it has had \
no value for three intervals, and at least five minutes, while others have. For other ranges or metrics, use the metric queries.\n\n\
**Who**: any role on the server's site. **Area**: `servers`.",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 200, description = "The sensors and their values", body = sensor_values::SensorValues,
            example = json!({"start": 1_763_290_800, "end": 1_763_294_400, "step": 120, "sensors": [
                {"name": "cpu", "instance": "", "metric": "monitorflow_cpu_usage_ratio", "reason": null, "failing": false,
                 "series": [{"instance": "total", "points": [[1_763_290_800, 0.12], [1_763_290_920, 0.31]],
                             "last_value": 0.18, "last_at": "2026-11-16T12:39:40Z", "reason": null}]},
                {"name": "port_5432", "instance": "", "metric": "monitorflow_port_5432_up", "reason": null, "failing": false,
                 "series": [{"instance": "127.0.0.1:5432", "points": [[1_763_290_800, 1.0], [1_763_290_920, null]],
                             "last_value": 1.0, "last_at": "2026-11-16T12:34:12Z",
                             "reason": "No data for 5 minutes"}]},
                {"name": "service_nginx", "instance": "", "metric": "monitorflow_service_nginx_active",
                 "reason": "No data yet", "failing": false, "series": []},
                {"name": "backup", "instance": "", "metric": "monitorflow_backup_status",
                 "reason": "stopped by a permanent error: the script is not executable", "failing": true,
                 "series": []},
                {"name": "docker", "instance": "", "metric": "monitorflow_docker_container_running",
                 "reason": null, "failing": false,
                 "series": [{"instance": "web", "points": [[1_763_290_800, 1.0], [1_763_290_920, 1.0]],
                             "last_value": 1.0, "last_at": "2026-11-16T12:39:52Z", "reason": null}]}
            ]})),
        (status = 403, description = "Outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`",
            body = ErrorBody),
        (status = 502, description = "The metrics database is unreachable or not configured: \
`metrics_unavailable`", body = ErrorBody),
        (status = 504, description = "The metrics database did not answer in time: `metrics_timeout`",
            body = ErrorBody),
    ))]
fn sensor_values() {}

#[utoipa::path(get, path = "/api/v1/servers/{id}/website-checks", tag = "sensors",
    summary = "Read the last run of a server's website checks",
    description = "Each website check the server has (kind `http`, ADR-0150), whether its agent, the \
central server or a relay (`relay`, its ID) runs it, and what its last run found: `up` and, when not, `reason` (`dns`, `connect`, \
`timeout`, `tls`, `certificate`, `status`, `content`, `redirects`, `refused` or `protocol`), the status code, \
the time from the start to the end of the page, the redirects followed and where they ended, whether the \
text conditions passed, and the certificate of an https site: whether it is trusted, valid now and for the \
name (`reason`: `expired`, `not_yet_valid`, `self_signed`, `untrusted`, `name`, `revoked` or `other`), its \
days left, expiry, issuer and subject. Values are `null` before the first run. Checks are added and changed \
with `POST /api/v1/servers/{id}/sensor_configs` and kind `http`.\n\n\
**Who**: any role on the server's site. **Area**: `servers`.",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 200, description = "The website checks and their last run",
            body = website_checks::WebsiteChecks,
            example = json!({"checks": [{
                "name": "http", "instance": "shop", "entry_id": "0f8e4c1a-6d1b-4c55-9a5e-2b1f8b7a9c10",
                "origin": "server", "url": "https://shop.example.com/", "run_by": "central", "relay": null,
                "interval_ms": 60_000, "last_at": "2026-11-18T09:12:00Z", "up": true, "reason": null,
                "status_code": 200, "response_seconds": 0.212, "redirects": 1,
                "final_url": "https://www.shop.example.com/", "content_ok": true,
                "certificate": {"ok": true, "reason": null, "name_ok": true, "days_left": 41.5,
                    "not_after": "2026-12-30T00:00:00Z", "issuer": "R11", "subject": "www.shop.example.com"}
            }]})),
        (status = 403, description = "Outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`",
            body = ErrorBody),
        (status = 502, description = "The metrics database is unreachable or not configured: \
`metrics_unavailable`", body = ErrorBody),
        (status = 504, description = "The metrics database did not answer in time: `metrics_timeout`",
            body = ErrorBody),
    ))]
fn website_checks() {}

#[utoipa::path(get, path = "/api/v1/servers/{id}/recommendations", tag = "sensors",
    summary = "List the checks recommended for a server",
    description = "What the server's agent saw running (services, listening ports, mounted shares) that \
none of its enabled checks covers yet, one recommendation per thing seen, each with the checks that would \
cover it: a kind and its `params`, as `POST /api/v1/servers/{id}/sensor_configs` takes them, how often it runs \
(`interval_ms`, null for the site's interval) and the `alerts` that come with it, each a threshold on one of its \
metrics by suffix, and the parameters a person gives before it works, which its `params` leave out (`asks`: a \
`password`, the `token` of a `proxmox` check). `note` is a step a person takes by hand, from the rule, in English \
and French, or null: making that Proxmox VE token, or letting the agent use Docker's socket, which MonitorFlow \
never does by itself. MonitorFlow's discovery rules decide what is recognised (ADR-0229). `reported_at` is \
when the agent last reported; it is null before its first report and for agents that do not report (Windows, \
older ones), and the list is then empty. A dismissed recommendation stays listed with `dismissed_by` and \
`dismissed_at` until it is restored or no longer applies.\n\n\
Adding one is accepting it (`POST /api/v1/servers/{id}/recommendations/accept`), which adds its checks \
and their alerts: MonitorFlow adds nothing by itself.\n\n\
**Who**: any role on the server's site. **Area**: `servers`.",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    responses(
        (status = 200, description = "The recommendations", body = recommendations::RecommendationList,
            example = json!({"reported_at": "2026-11-16T08:02:11Z", "recommendations": [
                recommendation(),
                ex::merge(json!({"key": "share:/mnt/backup", "title": "/mnt/backup is a share on nas.lan",
                    "evidence": ["/mnt/backup is mounted from nas.lan (nfs4)"],
                    "checks": [{"kind": "port", "params": {"host": "nas.lan", "port": "2049"}, "interval_ms": null,
                        "alerts": [{"metric": "up", "comparison": "<", "warning": null, "critical": 1.0,
                                    "duration_s": 60}], "asks": []}], "note": null}),
                    json!({"dismissed_by": "alice", "dismissed_at": "2026-11-12T10:20:00Z"}))
            ]})),
        (status = 403, description = "Outside the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`",
            body = ErrorBody),
    ))]
fn recommendations() {}

#[utoipa::path(post, path = "/api/v1/servers/{id}/recommendations/dismiss", tag = "sensors",
    summary = "Dismiss a recommendation of a server",
    description = "Hides a current recommendation of the server for good, for everyone: it is listed as \
dismissed, by whom and when. Only a recommendation the server has now can be dismissed. Audited as \
`check_recommendation.dismiss`. Safe to repeat.\n\n\
**Who**: operator or above (\"Read and change\") on the server's site. **Area**: `servers`.",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    request_body(content = recommendations::KeyRequest, example = json!({"key": "postgresql"})),
    responses(
        (status = 204, description = "Dismissed"),
        (status = 400, description = "Not the expected JSON: `invalid`", body = ErrorBody),
        (status = 403, description = "The key may only read the server's site: `forbidden`; or outside \
the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, outside the key's reach, or no current \
recommendation with this `key`: `not_found`", body = ErrorBody),
    ))]
fn dismiss_recommendation() {}

#[utoipa::path(post, path = "/api/v1/servers/{id}/recommendations/restore", tag = "sensors",
    summary = "Restore a dismissed recommendation of a server",
    description = "Shows a dismissed recommendation of the server again. Audited as \
`check_recommendation.restore`. Repeating it is 404: it is no longer dismissed.\n\n\
**Who**: operator or above (\"Read and change\") on the server's site. **Area**: `servers`.",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    request_body(content = recommendations::KeyRequest, example = json!({"key": "share:/mnt/backup"})),
    responses(
        (status = 204, description = "Shown again"),
        (status = 400, description = "Not the expected JSON: `invalid`", body = ErrorBody),
        (status = 403, description = "The key may only read the server's site: `forbidden`; or outside \
the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, outside the key's reach, or no dismissed \
recommendation with this `key`: `not_found`", body = ErrorBody),
    ))]
fn restore_recommendation() {}

#[utoipa::path(post, path = "/api/v1/servers/{id}/recommendations/accept", tag = "sensors",
    summary = "Accept recommendations of a server",
    description = "Adds the checks of the recommendations named by `key`, with their alerts, in one \
transaction: all of them or none. The server works out again what it recommends now and adds only that: a \
request names recommendations and changes their checks, it never proposes a check. A key not recommended now \
(its checks were added meanwhile, or the agent no longer sees it) is 409, and so is a change naming a check \
or an alert the recommendation no longer proposes. A dismissed recommendation may be accepted.\n\n\
Each check runs on the server's agent, every `interval_ms` as proposed (the site's interval of built-in \
checks when null) unless changed, and is named after what it watches (`service_postgresql_16_main`, \
`port_5432`, `port_2049_nas_example_com` for a port of another host, the kind for other kinds). A name the \
server or its site has already is 409. Its alerts are the server's own, on `monitorflow_<name>_<metric>`, \
as proposed unless changed; both levels `null` adds no alert. An alert the server had on that metric is \
replaced.\n\n\
A change names its check as listed (`kind` and `params`, in any order; the check may be sent whole, its other \
fields are ignored) and replaces its `params`, checked as `POST /api/v1/servers/{id}/sensor_configs` checks \
them, its `interval_ms`, or the levels of some of its `alerts`, named by `metric`. A check that `asks` for \
parameters (a `password`, the `token` of a `proxmox` check) needs a change whose `params` give them, or the \
request is 400: it is never created without them. Audited as \
`check_recommendation.accept`, one row per recommendation with the checks and alerts added.\n\n\
**Who**: operator or above (\"Read and change\") on the server's site. **Area**: `alerts`.",
    params(("id" = uuid::Uuid, Path, description = "The server")),
    request_body(content = recommendation_accept::AcceptRequest, example = json!({"accept": [
        {"key": "postgresql"},
        {"key": "share:/mnt/backup", "changes": [{
            "check": {"kind": "port", "params": {"port": "2049", "host": "nas.example.com"}},
            "interval_ms": 300_000,
            "alerts": [{"metric": "up", "warning": 1, "critical": null}]
        }]}
    ]})),
    responses(
        (status = 201, description = "The checks and alerts added", body = recommendation_accept::AcceptResult,
            example = json!({"added": [{
                "key": "postgresql",
                "check": {"id": "0b8f3c52-6a1e-4d9b-9a40-3f0d2c7e5b11", "site_id": null,
                    "server_id": "6f1c2a52-3b5e-4c43-9a51-0e7f6d1f1a01", "kind": "systemd",
                    "name": "service_postgresql_16_main", "instance": "", "interval_ms": 60_000,
                    "timeout_ms": null, "params": {"units": "postgresql@16-main.service"}, "enabled": true,
                    "probe": null, "probe_relay_id": null, "secret_set": false,
                    "created_at": "2026-12-21T09:30:00Z", "updated_at": "2026-12-21T09:30:00Z"},
                "alerts": [{"id": "5d2e8a10-7c4b-4f3e-8d21-9b6a0c1e2f34", "site_id": null,
                    "server_id": "6f1c2a52-3b5e-4c43-9a51-0e7f6d1f1a01",
                    "metric": "monitorflow_service_postgresql_16_main_active", "instance": null,
                    "comparison": "<", "warning": null, "critical": 1.0, "duration_s": 60, "hysteresis": 0.0,
                    "enabled": true, "kind": "value", "function": null, "window_s": null, "offset_s": null,
                    "target": null, "conditions": [],
                    "created_at": "2026-12-21T09:30:00Z", "updated_at": "2026-12-21T09:30:00Z"}]
            }]})),
        (status = 400, description = "Not the expected JSON, no key or more than 64, a key or a check named \
twice, an alert changed twice, or a check or alert refused: `invalid`", body = ErrorBody),
        (status = 403, description = "The key may only read the server's site: `forbidden`; or outside \
the key's areas: `api_key_scope`", body = ErrorBody),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`",
            body = ErrorBody),
        (status = 409, description = "A key not recommended now, a check or alert it no longer proposes, or \
a check name taken: `conflict`", body = ErrorBody),
    ))]
fn accept_recommendations() {}

#[utoipa::path(get, path = "/api/v1/checks/usage", tag = "sensors",
    summary = "Count the servers running each check",
    description = "Each enabled check with the number of servers that run it, over the sites within the \
key's reach, most servers first, at most 200. A site's check counts every server of the site that is not \
removed; a server's own check counts that server. A server with its own copy of a site's check counts twice. \
The web interface shows the first few as the \"Most used\" checks.\n\n\
**Who**: any role. **Area**: `alerts`.",
    responses(
        (status = 200, description = "Checks by servers", body = checks::UsageList,
            example = json!({"checks": [
                {"kind": "systemd", "name": "service_nginx", "plugin": null, "servers": 42},
                {"kind": "port", "name": "port_443", "plugin": null, "servers": 40},
                {"kind": "plugin", "name": "http_status_shop", "plugin": "http-status", "servers": 3}
            ]})),
        (status = 403, description = "The key's maker has no role: `forbidden`; or outside the key's \
areas: `api_key_scope`", body = ErrorBody),
    ))]
fn check_usage() {}

#[utoipa::path(get, path = "/api/v1/check-templates", tag = "sensors",
    summary = "List the ready-made application checks",
    description = "The templates of the ready-made application checks (ADR-0183): PostgreSQL \
(`postgresql`), MySQL and MariaDB (`mysql`), SQL Server (`mssql`), Redis (`redis`), Java virtual machines \
through Jolokia (`jmx`), Docker containers (`docker`), Kubernetes clusters (`kubernetes`), Proxmox VE \
nodes and clusters (`proxmox`, ADR-0233) and the backup \
jobs of a restic repository (`restic`), a Borg repository (`borg`), a Proxmox Backup Server (`pbs`), \
Windows Server Backup (`windows_backup`), a Veeam Backup & Replication server (`veeam`) or Veeam Agent for \
Linux (`veeam_agent`, ADR-0242). Each says who \
runs it (`agent_or_probe`: the server's agent against `127.0.0.1`, or the central server or a relay against \
the server's or device's address; `agent`: the server's agent only; `probe`: the central server or a relay \
only), its parameters with their defaults, the \
metrics it writes, the alerts that come with it (`kind` `value` on the metric's value, or `nodata` when an \
instance has written nothing for `warning` seconds, ADR-0153), how often it runs when not at the site's \
interval (`interval_ms` and `timeout_ms`, every 10 minutes for backups), and its `primary`: the metric that \
stands for it in a server's sensor list, one row per container, node or backup job when that metric is `per` \
one (ADR-0235). Metrics are named \
after the check: \
`monitorflow_<check name>_<suffix>`, shown here for a check of the default name, its kind.\n\n\
A check is added with `POST /api/v1/servers/{id}/sensor_configs` (or a site's), with its `kind`, its \
`params` (the `password`, or a cluster's `token`, is kept sealed and never returned) and `\"default_alerts\": true` to add the \
template's alerts as ordinary thresholds where the server or site has none on that metric yet. The account \
should be read-only: the guides list the least privileges per application.\n\n\
**Who**: any role. **Area**: `alerts`.",
    responses(
        (status = 200, description = "The templates", body = check_templates::CheckTemplates,
            example = json!({"templates": [{
                "kind": "redis", "title": "Redis", "runs": "agent_or_probe", "default_port": 6379,
                "params": [
                    {"name": "host", "default": "127.0.0.1",
                     "description": "Address or name to connect to; from a probe, the device's address by default"},
                    {"name": "password", "default": null,
                     "description": "Kept sealed by the server, never returned; absent from an update, the stored one is kept"}
                ],
                "metrics": [
                    {"metric": "monitorflow_redis_up", "suffix": "up", "unit": "", "per": null,
                     "description": "1 when it answered and the login worked; 0 with labels `reason` and `error`"},
                    {"metric": "monitorflow_redis_memory_used_bytes", "suffix": "memory_used_bytes",
                     "unit": "bytes", "per": null, "description": "`used_memory`"},
                    {"metric": "monitorflow_redis_memory_usage_ratio", "suffix": "memory_usage_ratio",
                     "unit": "ratio", "per": null, "description": "Used memory against `maxmemory`, when set"}
                ],
                "alerts": [
                    {"metric": "monitorflow_redis_up", "comparison": "<", "warning": null, "critical": 1.0,
                     "duration_s": 120, "kind": "value"},
                    {"metric": "monitorflow_redis_memory_usage_ratio", "comparison": ">", "warning": 0.8,
                     "critical": 0.95, "duration_s": 300, "kind": "value"}
                ],
                "primary": "monitorflow_redis_memory_used_bytes",
                "interval_ms": null, "timeout_ms": null
            }]})),
        (status = 403, description = "Outside the key's areas: `api_key_scope`", body = ErrorBody),
    ))]
fn list_check_templates() {}

const JOLOKIA_PRINT: &str =
    "5C:21:E0:7A:93:4B:D8:1F:66:A2:0C:BE:47:91:3D:F8:2A:C5:70:19:E4:8B:36:D2:0F:A7:5E:C1:98:43:B6:2D";

#[utoipa::path(post, path = "/api/v1/servers/{id}/jmx/test", tag = "sensors",
    summary = "Test a Java check's HTTPS certificate",
    description = "Connects once to Jolokia over HTTPS from the probe that would run the server's Java \
check (`jmx`, ADR-0183), or the one named, and shows its certificate: its SHA-256 fingerprint, subject and \
expiry, and whether the probe's roots trust it. Jolokia's certificates are often self-signed: compare the \
fingerprint with the one the JVM's machine shows (`keytool -list -v`, or `openssl x509 -fingerprint \
-sha256`), then test again with it, and add it to the check as its `fingerprint` param with `tls` `verify` \
(`POST /api/v1/servers/{id}/sensor_configs`, `PUT /api/v1/sensor_configs/{id}`). Jolokia is read, with the \
user and password given, only when the certificate is trusted, by the roots or by the `fingerprint` given: \
the password is never sent to a certificate that is not. Nothing is stored.\n\n\
**Who**: operator or above on the server's site. **Area**: `servers`.",
    params(("id" = uuid::Uuid, Path, description = "The server or device the check is for")),
    request_body(content = jmx_test::JmxTestRequest, example = json!({
        "probe": "central", "host": "192.0.2.40", "port": 8778, "user": "monitorflow",
        "password": "a password", "fingerprint": JOLOKIA_PRINT})),
    responses(
        (status = 200, description = "What answered; also when nothing did: `answers` and `error` say so",
            body = jmx_test::JmxTested, example = json!({
                "answers": true, "error": null,
                "certificate": {"fingerprint": JOLOKIA_PRINT, "trusted": true, "by_roots": false,
                                "subject": "jvm.example.test", "not_after": "2028-03-01T12:00:00Z"},
                "reads": true, "vm": "OpenJDK 64-Bit Server VM", "version": "21.0.5+11-LTS",
                "probe": "central"})),
        (status = 400, description = "Settings that are not valid, or no probe to run the test: `invalid`",
            body = ErrorBody),
        (status = 403, description = "Not an operator of the site, or outside the key's areas", body = ErrorBody),
        (status = 404, description = "No such server, or outside the key's reach: `not_found`", body = ErrorBody),
        (status = 409, description = "The relay is not connected to this central server now: `conflict`",
            body = ErrorBody),
    ))]
fn test_jmx() {}
