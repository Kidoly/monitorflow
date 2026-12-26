//! Exhaustive tenancy test (ADR-0026): every route of the API router has a
//! case asserting that an administrator of customer A gets 404, 403 or an
//! empty answer for customer B's resources, and that nothing about B
//! reaches VictoriaMetrics.
//!
//! Routes are read from the `.route(...)` calls of `src/api/mod.rs`, and
//! the router itself is probed to confirm that list: a route added without
//! a case here fails [`every_route_keeps_customers_apart`]. Ignored without
//! `DATABASE_URL`.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{OriginalUri, State};
use axum::http::{Request, StatusCode};
use axum::Router;
use jiff::SignedDuration;
use monitorflow_common::redact::Secret;
use monitorflow_common::time::Timestamp;
use monitorflow_server::api::auth::CSRF_HEADER;
use monitorflow_server::api::users::{self, GrantScope};
use monitorflow_server::api::{v1, ApiSettings, ApiState, EnrollmentSettings, Role};
use monitorflow_server::grpc::Registry;
use monitorflow_server::vm_query::VmQuery;
use serde_json::{json, Value};
use sqlx::PgPool;
use tokio::net::TcpListener;
use tower::ServiceExt;
use uuid::Uuid;

const PASSWORD: &str = "correct horse battery";
const ROUTER_SOURCE: &str = include_str!("../src/api/mod.rs");
const METHODS: [&str; 5] = ["get", "post", "put", "delete", "patch"];

#[macro_use]
mod shared;

/// `(METHOD, path)` of every `.route(...)` call in the router source.
fn source_routes() -> BTreeSet<(String, String)> {
    for other in [".nest(", ".merge(", ".route_service(", ".nest_service("] {
        assert!(
            !ROUTER_SOURCE.contains(other),
            "the router uses `{other}`; teach source_routes() to read it"
        );
    }
    let mut routes = BTreeSet::new();
    for (start, _) in ROUTER_SOURCE.match_indices(".route(") {
        let call = &ROUTER_SOURCE[start + ".route(".len()..];
        let mut depth = 1;
        let end = call
            .char_indices()
            .find(|&(_, c)| {
                depth += match c {
                    '(' => 1,
                    ')' => -1,
                    _ => 0,
                };
                depth == 0
            })
            .unwrap()
            .0;
        let call = &call[..end];
        let path = call.split('"').nth(1).unwrap().to_owned();
        let mut found = false;
        for method in METHODS {
            let token = format!("{method}(");
            let used = call.match_indices(&token).any(|(i, _)| {
                !call[..i]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ':')
            });
            if used {
                routes.insert((method.to_uppercase(), path.clone()));
                found = true;
            }
        }
        assert!(found, "no method found in route {path}");
    }
    assert!(routes.len() > 20, "suspiciously few routes: {routes:?}");
    routes
}

/// A path template with `{id}` and `{peer_id}` filled in.
fn concrete(path: &str) -> String {
    path.replace("{id}", &Uuid::from_u128(42).to_string())
        .replace("{peer_id}", "nobody")
}

/// Fake VictoriaMetrics: records the query string of every request and
/// answers an empty success.
#[derive(Clone, Default)]
struct FakeVm {
    seen: Arc<Mutex<Vec<String>>>,
}

impl FakeVm {
    async fn start(&self) -> String {
        async fn answer(State(vm): State<FakeVm>, OriginalUri(uri): OriginalUri) -> String {
            let decoded = reqwest::Url::parse(&format!("http://fake{uri}"))
                .unwrap()
                .query_pairs()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("&");
            vm.seen.lock().unwrap().push(decoded);
            let data = if uri.path().ends_with("/series") || uri.path().contains("/label/") {
                json!([])
            } else {
                json!({ "resultType": "matrix", "result": [] })
            };
            json!({ "status": "success", "data": data }).to_string()
        }
        let app = Router::new().fallback(answer).with_state(self.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        url
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

/// One customer's resources.
#[derive(Debug, Clone, Copy)]
struct Tenant {
    customer: Uuid,
    site: Uuid,
    server: Uuid,
    site_sensor: Uuid,
    server_sensor: Uuid,
    site_threshold: Uuid,
    server_threshold: Uuid,
    incident: Uuid,
    /// A remediation of `incident` (ADR-0042), waiting for approval.
    remediation: Uuid,
    /// Its pending command (ADR-0045).
    pending: Uuid,
    relay: Uuid,
    token: Uuid,
    /// An install key with a host, `pending-<name>`, waiting for approval
    /// (ADR-0073).
    install_key: Uuid,
    command: Uuid,
    /// A draft campaign of one wave with the server (ADR-0033).
    campaign: Uuid,
    /// A customer-wide deny rule; the customer also has a remediation
    /// policy (ADR-0041).
    remediation_rule: Uuid,
    /// An active silence of the server (ADR-0079).
    silence: Uuid,
    /// An active silence of the whole customer.
    customer_silence: Uuid,
    /// A weekly maintenance window of the site (ADR-0151).
    window: Uuid,
    /// A business service of the server (ADR-0155).
    business_service: Uuid,
    /// An email channel of the customer and a monthly report through it.
    report_channel: Uuid,
    report_schedule: Uuid,
    /// The server set behind the relay (ADR-0152).
    dependency: Uuid,
    /// A viewer of the customer with a contact, on its on-call schedule
    /// (ADR-0081), which has an override.
    member: Uuid,
    schedule: Uuid,
    on_call_override: Uuid,
    /// The customer's follow-up, telling its schedule and member (ADR-0082).
    follow_up: Uuid,
    /// Dashboards shared with the site and with the customer, of the
    /// server (ADR-0095).
    site_dashboard: Uuid,
    customer_dashboard: Uuid,
    /// A network scan of the site with a finished run (ADR-0154).
    scan: Uuid,
    /// A network map of the site with a background image (ADR-0185).
    map: Uuid,
    /// A lookup and an uploaded MIB of the customer (ADR-0157), whose one
    /// object is `obja` or `objb`.
    lookup: Uuid,
    mib: Uuid,
    object: &'static str,
    object_oid: &'static str,
    /// A library script of the customer, a run of it on the server waiting
    /// for approval, and a rule running it (ADR-0189).
    script: Uuid,
    script_run: Uuid,
    automation_rule: Uuid,
    /// A tag of the customer put on the server by hand (ADR-0240), with a
    /// check and a threshold.
    tag: Uuid,
    tag_sensor: Uuid,
    tag_threshold: Uuid,
}

async fn tenant(pool: &PgPool, name: &str) -> Tenant {
    let one = |sql: &'static str| sqlx::query_scalar::<_, Uuid>(sql);
    let customer = one("INSERT INTO customers (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
    let site = one("INSERT INTO sites (name, customer_id) VALUES ($1, $2) RETURNING id")
        .bind(format!("site-{name}"))
        .bind(customer)
        .fetch_one(pool)
        .await
        .unwrap();
    let server = one("INSERT INTO servers (peer_id, site_id, hostname, os_family)
         VALUES ($1, $2, $1, 'debian') RETURNING id")
    .bind(format!("agent-{name}"))
    .bind(site)
    .fetch_one(pool)
    .await
    .unwrap();
    let sensor = "INSERT INTO sensor_configs (site_id, server_id, kind, name, interval_ms)
                  VALUES ($1, $2, 'cpu', 'cpu', 10000) RETURNING id";
    let threshold = "INSERT INTO thresholds (site_id, server_id, metric, comparison, warning)
                     VALUES ($1, $2, 'monitorflow_cpu_usage_ratio', '>', 0.9) RETURNING id";
    let mut ids = Vec::new();
    for sql in [sensor, threshold] {
        for (site_id, server_id) in [(Some(site), None), (None, Some(server))] {
            ids.push(
                one(sql)
                    .bind(site_id)
                    .bind(server_id)
                    .fetch_one(pool)
                    .await
                    .unwrap(),
            );
        }
    }
    let incident = one(
        "INSERT INTO incidents (server_id, metric, instance, severity, opened_at, last_value,
                                last_value_at, peak_value, threshold)
         VALUES ($1, 'monitorflow_cpu_usage_ratio', 'total', 'warning', now(), 0.95, now(),
                 0.95, '{}') RETURNING id",
    )
    .bind(server)
    .fetch_one(pool)
    .await
    .unwrap();
    let remediation = one(
        "INSERT INTO remediation_incidents (customer_id, server_id, alert_incident_id, metric,
                                            max_commands, max_duration_s)
         VALUES ($1, $2, $3, 'monitorflow_cpu_usage_ratio', 5, 600) RETURNING id",
    )
    .bind(customer)
    .bind(server)
    .bind(incident)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO remediation_incident_events
             (incident_id, seq, kind, actor_kind, actor_id, payload, prev_hash, hash)
         VALUES ($1, 1, 'ai_proposal', 'ai', 'mock/m', '{\"command\": \"uptime\"}',
                 decode(repeat('00', 32), 'hex'), decode(repeat('00', 32), 'hex'))",
    )
    .bind(remediation)
    .execute(pool)
    .await
    .unwrap();
    let pending = one("INSERT INTO remediation_pending_commands
             (incident_id, proposal_seq, command, diagnosis, reasoning, tier, rule, reason)
         VALUES ($1, 1, 'systemctl restart nginx', 'd', 'r', 'low_impact', '{}', 'restart')
         RETURNING id")
    .bind(remediation)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("UPDATE remediation_incidents SET state = 'awaiting_approval' WHERE id = $1")
        .bind(remediation)
        .execute(pool)
        .await
        .unwrap();
    let relay = one("INSERT INTO relays (peer_id, site_id, name) VALUES ($1, $2, $1) RETURNING id")
        .bind(format!("relay-{name}"))
        .bind(site)
        .fetch_one(pool)
        .await
        .unwrap();
    let token = one(
        "INSERT INTO enrollment_tokens (token_hash, role, peer_id, site_id, expires_at)
         VALUES (sha256(convert_to($1, 'UTF8')), 'agent', $1, $2, now() + interval '1 hour') RETURNING id",
    )
    .bind(format!("agent-{name}-2"))
    .bind(site)
    .fetch_one(pool)
    .await
    .unwrap();
    let install_key = one(
        "INSERT INTO install_keys (key_hash, site_id, expires_at, require_approval)
         VALUES (sha256(convert_to($1, 'UTF8')), $2, now() + interval '1 day', true) RETURNING id",
    )
    .bind(format!("key-{name}"))
    .bind(site)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO pending_hosts (peer_id, site_id, install_key_id, hostname)
         VALUES ($1, $2, $3, $1)",
    )
    .bind(format!("pending-{name}"))
    .bind(site)
    .bind(install_key)
    .execute(pool)
    .await
    .unwrap();
    let command = one("INSERT INTO commands (server_id, kind, payload, expires_at)
         VALUES ($1, 'apply_updates', '', now() + interval '1 hour') RETURNING id")
    .bind(server)
    .fetch_one(pool)
    .await
    .unwrap();
    let campaign = one("INSERT INTO campaigns (customer_id, name) VALUES ($1, $2) RETURNING id")
        .bind(customer)
        .bind(format!("campaign-{name}"))
        .fetch_one(pool)
        .await
        .unwrap();
    sqlx::query(
        "WITH w AS (INSERT INTO campaign_waves (campaign_id, position) VALUES ($1, 0))
         INSERT INTO campaign_targets (campaign_id, server_id, wave) VALUES ($1, $2, 0)",
    )
    .bind(campaign)
    .bind(server)
    .execute(pool)
    .await
    .unwrap();
    let remediation_rule = one(
        "INSERT INTO remediation_rules (customer_id, kind, pattern) VALUES ($1, 'deny', 'reboot')
         RETURNING id",
    )
    .bind(customer)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO remediation_policies (customer_id, low_impact_auto) VALUES ($1, true)",
    )
    .bind(customer)
    .execute(pool)
    .await
    .unwrap();
    let silence = "INSERT INTO silences (server_id, customer_id, starts_at, ends_at, reason)
                   VALUES ($1, $2, now(), now() + interval '1 hour', 'x') RETURNING id";
    let customer_silence = one(silence)
        .bind(None::<Uuid>)
        .bind(customer)
        .fetch_one(pool)
        .await
        .unwrap();
    let silence = one(silence)
        .bind(server)
        .bind(None::<Uuid>)
        .fetch_one(pool)
        .await
        .unwrap();
    let window = one(
        "INSERT INTO maintenance_windows (site_id, repeat, weekdays, start_time,
                                          duration_minutes, time_zone, starts_on, reason)
         VALUES ($1, 'weekly', 64, '02:00', 60, 'UTC', '2026-01-01', 'x') RETURNING id",
    )
    .bind(site)
    .fetch_one(pool)
    .await
    .unwrap();
    let business_service = one(
        "WITH b AS (INSERT INTO business_services (customer_id, name) VALUES ($1, 'Email')
                    RETURNING id),
              m AS (INSERT INTO business_service_members (service_id, server_id)
                    SELECT id, $2 FROM b)
         SELECT id FROM b",
    )
    .bind(customer)
    .bind(server)
    .fetch_one(pool)
    .await
    .unwrap();
    let report_channel = one(
        "INSERT INTO notification_channels (kind, settings, customer_id)
         VALUES ('email', '{\"host\": \"127.0.0.1\", \"port\": 9, \"to\": [\"a@x.example\"]}', $1)
         RETURNING id",
    )
    .bind(customer)
    .fetch_one(pool)
    .await
    .unwrap();
    let report_schedule = one(
        "INSERT INTO report_schedules (customer_id, time_zone, channel_id)
         VALUES ($1, 'UTC', $2) RETURNING id",
    )
    .bind(customer)
    .bind(report_channel)
    .fetch_one(pool)
    .await
    .unwrap();
    let dependency =
        one("INSERT INTO dependencies (server_id, parent_relay_id) VALUES ($1, $2) RETURNING id")
            .bind(server)
            .bind(relay)
            .fetch_one(pool)
            .await
            .unwrap();
    let member = one(
        "WITH u AS (INSERT INTO users (username) VALUES ($1) RETURNING id),
              r AS (INSERT INTO user_roles (user_id, role, customer_id)
                    SELECT id, 'viewer', $2 FROM u),
              c AS (INSERT INTO user_contacts (user_id, email) SELECT id, $1 || '@x.example' FROM u)
         SELECT id FROM u",
    )
    .bind(format!("member-{name}"))
    .bind(customer)
    .fetch_one(pool)
    .await
    .unwrap();
    let schedule = one(
        "WITH s AS (INSERT INTO on_call_schedules (name, customer_id, time_zone, rotation,
                                                   handoff_time, anchor_date)
                    VALUES ('Ops', $1, 'UTC', 'weekly', '09:00', '2026-11-02') RETURNING id),
              m AS (INSERT INTO on_call_members (schedule_id, position, user_id)
                    SELECT id, 0, $2 FROM s)
         SELECT id FROM s",
    )
    .bind(customer)
    .bind(member)
    .fetch_one(pool)
    .await
    .unwrap();
    let on_call_override = one(
        "INSERT INTO on_call_overrides (schedule_id, user_id, starts_at, ends_at)
         VALUES ($1, $2, now() + interval '1 day', now() + interval '2 days') RETURNING id",
    )
    .bind(schedule)
    .bind(member)
    .fetch_one(pool)
    .await
    .unwrap();
    let follow_up = one("INSERT INTO follow_up_policies (customer_id, steps)
         VALUES ($1, jsonb_build_array(jsonb_build_object(
             'after_minutes', 5, 'on_call', jsonb_build_array($2), 'users', jsonb_build_array($3))))
         RETURNING id")
    .bind(customer)
    .bind(schedule)
    .bind(member)
    .fetch_one(pool)
    .await
    .unwrap();
    let dashboard = "INSERT INTO dashboards (name, site_id, customer_id, schema_version, spec)
         VALUES ($1, $2, $3, 1, jsonb_build_object('version', 1, 'range', '6h', 'panels',
             jsonb_build_array(jsonb_build_object('id', 'a', 'title', 'Alerts', 'kind', 'alerts',
                 'count', 5, 'width', 1,
                 'servers', jsonb_build_object('kind', 'list', 'ids', jsonb_build_array($4))))))
         RETURNING id";
    let site_dashboard = one(dashboard)
        .bind(format!("Site {name}"))
        .bind(site)
        .bind(None::<Uuid>)
        .bind(server)
        .fetch_one(pool)
        .await
        .unwrap();
    let customer_dashboard = one(dashboard)
        .bind(format!("Customer {name}"))
        .bind(None::<Uuid>)
        .bind(customer)
        .bind(server)
        .fetch_one(pool)
        .await
        .unwrap();
    let scan = one("INSERT INTO network_scans (site_id, name, targets, probe)
         VALUES ($1, $2, '{192.0.2.0/30}', 'central') RETURNING id")
    .bind(site)
    .bind(format!("Scan {name}"))
    .fetch_one(pool)
    .await
    .unwrap();
    let run = one(
        "INSERT INTO network_scan_runs (scan_id, trigger, state, finished_at)
         VALUES ($1, 'person', 'done', now()) RETURNING id",
    )
    .bind(scan)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO network_scan_hosts (run_id, address, ping) VALUES ($1, '192.0.2.1', true)",
    )
    .bind(run)
    .execute(pool)
    .await
    .unwrap();
    let lookup = one("INSERT INTO snmp_lookups (customer_id, name, definition)
         VALUES ($1, 'State', '{\"entries\": [{\"value\": 1, \"name\": \"OK\", \"state\": \"ok\"}]}') RETURNING id")
    .bind(customer)
    .fetch_one(pool)
    .await
    .unwrap();
    let mib = one("INSERT INTO snmp_mibs (customer_id, module, file_name) VALUES ($1, 'TEST-MIB', 'test.mib') RETURNING id")
        .bind(customer)
        .fetch_one(pool)
        .await
        .unwrap();
    let (object, object_oid) = if name == "a" {
        ("obja", "1.3.6.1.4.1.99991")
    } else {
        ("objb", "1.3.6.1.4.1.99992")
    };
    sqlx::query(
        "INSERT INTO snmp_mib_objects (mib_id, name, oid, kind) VALUES ($1, $2, $3, 'scalar')",
    )
    .bind(mib)
    .bind(object)
    .bind(object_oid)
    .execute(pool)
    .await
    .unwrap();
    let script = one(
        "INSERT INTO scripts (customer_id, name, interpreter, run_role)
         VALUES ($1, 'disk', 'sh', 'operator') RETURNING id",
    )
    .bind(customer)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO script_versions (script_id, version, body) VALUES ($1, 1, 'df -h')")
        .bind(script)
        .execute(pool)
        .await
        .unwrap();
    let script_run = one(
        "INSERT INTO script_runs (script_id, version, customer_id, target, state, tier, rule, reason)
         VALUES ($1, 1, $2, jsonb_build_object('kind', 'site', 'site_id', $3),
                 'awaiting_approval', 'read_only', '{}', 'x')
         RETURNING id",
    )
    .bind(script)
    .bind(customer)
    .bind(site)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO script_run_targets (run_id, server_id) VALUES ($1, $2)")
        .bind(script_run)
        .bind(server)
        .execute(pool)
        .await
        .unwrap();
    let automation_rule = one(
        "INSERT INTO automation_rules (name, customer_id, event, script_id)
         VALUES ('r', $1, 'server_joined', $2) RETURNING id",
    )
    .bind(customer)
    .bind(script)
    .fetch_one(pool)
    .await
    .unwrap();
    let map = one("INSERT INTO network_maps (name, site_id, document)
         VALUES ($1, $2, '{\"version\": 1}') RETURNING id")
    .bind(format!("Map {name}"))
    .bind(site)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO network_map_backgrounds (map_id, content_type, image)
         VALUES ($1, 'image/png', '\\x89504e470d0a1a0a')",
    )
    .bind(map)
    .execute(pool)
    .await
    .unwrap();
    let tag = one(
        "WITH t AS (INSERT INTO tags (customer_id, name) VALUES ($1, 'web') RETURNING id),
              p AS (INSERT INTO server_tags (server_id, tag_id, by_hand) SELECT $2, id, true FROM t)
         SELECT id FROM t",
    )
    .bind(customer)
    .bind(server)
    .fetch_one(pool)
    .await
    .unwrap();
    let tag_sensor = one(
        "INSERT INTO sensor_configs (tag_id, kind, name, interval_ms)
         VALUES ($1, 'memory', 'memory', 10000) RETURNING id",
    )
    .bind(tag)
    .fetch_one(pool)
    .await
    .unwrap();
    let tag_threshold = one(
        "INSERT INTO thresholds (tag_id, metric, comparison, warning)
         VALUES ($1, 'monitorflow_memory_available_ratio', '<', 0.1) RETURNING id",
    )
    .bind(tag)
    .fetch_one(pool)
    .await
    .unwrap();
    Tenant {
        tag,
        tag_sensor,
        tag_threshold,
        script,
        script_run,
        automation_rule,
        map,
        lookup,
        mib,
        object,
        object_oid,
        scan,
        site_dashboard,
        customer_dashboard,
        member,
        schedule,
        on_call_override,
        follow_up,
        silence,
        customer_silence,
        window,
        business_service,
        report_channel,
        report_schedule,
        dependency,
        remediation,
        pending,
        campaign,
        command,
        remediation_rule,
        customer,
        site,
        server,
        relay,
        token,
        install_key,
        site_sensor: ids[0],
        server_sensor: ids[1],
        site_threshold: ids[2],
        server_threshold: ids[3],
        incident,
    }
}

struct Ctx {
    pool: PgPool,
    vm: FakeVm,
    vm_url: String,
    cookie: String,
    a: Tenant,
    b: Tenant,
    /// A global mirror (ADR-0030).
    mirror: Uuid,
    /// When set, every request with the cookie goes through `/api/v1`
    /// with this key of A's administrator instead (ADR-0101).
    key: Option<String>,
    /// Check plugins used at B's site, at B and at A's site (ADR-0103),
    /// made before the rows are compared: plugin changes bump every
    /// site's revision.
    plugins: [Uuid; 3],
}

impl Ctx {
    fn app(&self) -> Router {
        monitorflow_server::secrets::install_for_tests();
        let vm = VmQuery::with_timeout(&self.vm_url, Duration::from_millis(500)).unwrap();
        let mut state = ApiState::new(
            self.pool.clone(),
            Registry::default(),
            // A Proxmox cluster without an owner, serving A and B alike.
            ApiSettings {
                proxmox_enabled: true,
                proxmox_clusters: vec!["pve".into()],
                // Uploads land in a directory of the test's own.
                software_files: monitorflow_server::software_files::Store::in_mirror_dir(
                    &std::env::temp_dir().join(format!("mf-tenancy-{}", std::process::id())),
                ),
                ..ApiSettings::default()
            },
        )
        .with_metrics(vm.clone())
        .with_logs(vm)
        .with_enrollment(EnrollmentSettings {
            ca_fingerprint: [7; 32],
            server_names: vec!["mf.example".into()],
            grpc_port: 7443,
            enroll_port: 7445,
            store_names: Vec::new(),
        });
        state.api_key_limits = Arc::new(v1::Limits::new(u32::MAX));
        v1::app(state)
    }

    async fn send(
        &self,
        method: &str,
        uri: &str,
        cookie: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .header("content-type", "application/json");
        match (&self.key, cookie) {
            (Some(key), Some(_)) => {
                let uri = uri.replacen("/api/", "/api/v1/", 1);
                request = request
                    .uri(uri)
                    .header("authorization", format!("Bearer {key}"));
            }
            (_, cookie) => {
                request = request.uri(uri).header(CSRF_HEADER, "1");
                if let Some(cookie) = cookie {
                    request = request.header("cookie", cookie);
                }
            }
        }
        let request = request
            .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
            .unwrap();
        let response = self.app().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, body)
    }

    /// A request as the customer A administrator.
    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.send(method, uri, Some(&self.cookie), body).await
    }

    async fn status(&self, method: &str, uri: &str, body: Option<Value>) -> StatusCode {
        self.call(method, uri, body).await.0
    }

    /// A webhook channel of `customer`, or for everything when `null`.
    async fn channel(&self, customer: Value) -> Uuid {
        let customer = customer.as_str().map(|id| id.parse::<Uuid>().unwrap());
        sqlx::query_scalar(
            r#"INSERT INTO notification_channels (kind, settings, customer_id)
               VALUES ('webhook', '{"url": "https://x.example/"}', $1) RETURNING id"#,
        )
        .bind(customer)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// A direct repository of `customer` (ADR-0238).
    async fn repository(&self, customer: Uuid) -> Uuid {
        let (armored, fingerprint) = monitorflow_common::openpgp::testing::key(1);
        sqlx::query_scalar(
            "INSERT INTO package_repositories (customer_id, name, slug, family, delivery, url,
                                               suite, components, key_fingerprint, key_armored)
             VALUES ($1, 'Docker CE', $2, 'apt', 'direct',
                     'https://download.docker.com/linux/debian', 'bookworm', '{stable}', $3, $4)
             RETURNING id",
        )
        .bind(customer)
        .bind(format!("r-{}", Uuid::new_v4().simple()))
        .bind(fingerprint)
        .bind(armored)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// A confirmed import into `site` (ADR-0146).
    async fn import(&self, site: Uuid) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO import_runs (source, site_id, input, items, state, confirmed_at)
             VALUES ('test', $1, 'export.yaml', '[]', 'confirmed', now()) RETURNING id",
        )
        .bind(site)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// An integration endpoint of `customer`, or for everything when
    /// `null` (ADR-0102).
    async fn integration(&self, customer: Value) -> Uuid {
        let customer = customer.as_str().map(|id| id.parse::<Uuid>().unwrap());
        sqlx::query_scalar(
            "INSERT INTO integration_endpoints (name, url, secret, events, customer_id)
             VALUES ('psa', 'https://psa.example/', 'mfwh_x', '{incident.opened}', $1)
             RETURNING id",
        )
        .bind(customer)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// A check plugin used at `place`, as `{"customer_id"}` or
    /// `{"site_id"}`, with a stand-in package: nothing runs it here.
    async fn plugin(&self, place: Value) -> Uuid {
        let name = format!("p{}", Uuid::new_v4().simple());
        let manifest =
            json!({ "name": name, "version": "1.0.0", "kind": "check", "title": "P", "abi": 1 });
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO plugins (name, kind, version, title, manifest, package, sha256, public_key, official)
             VALUES ($1, 'check', '1.0.0', 'P', $2, '\\x00', $3, $3, false) RETURNING id",
        )
        .bind(&name)
        .bind(manifest)
        .bind(vec![0u8; 32])
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let id_of = |key: &str| place[key].as_str().map(|v| v.parse::<Uuid>().unwrap());
        sqlx::query(
            "INSERT INTO plugin_places (plugin_id, customer_id, site_id) VALUES ($1, $2, $3)",
        )
        .bind(id)
        .bind(id_of("customer_id"))
        .bind(id_of("site_id"))
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    /// The last query string VictoriaMetrics received.
    fn vm_seen_last(&self) -> String {
        self.vm.seen().pop().unwrap_or_default()
    }

    /// Whether `id` appears anywhere in `body`.
    fn mentions(body: &Value, id: Uuid) -> bool {
        body.to_string().contains(&id.to_string())
    }
}

fn sensor_body() -> Value {
    json!({ "kind": "cpu", "interval_ms": 10000 })
}

fn threshold_body() -> Value {
    json!({ "metric": "monitorflow_cpu_usage_ratio", "comparison": ">", "warning": 0.5 })
}

/// A dashboard of one chart over `servers`, shared with `sharing`.
fn dashboard_body(sharing: Value, servers: Value) -> Value {
    json!({
        "name": "Mine",
        "shared_with": sharing,
        "spec": { "version": 1, "range": "6h", "panels": [
            { "id": "c", "title": "CPU", "kind": "chart", "metric": "monitorflow_cpu_usage_ratio",
              "combine": "avg", "servers": servers }
        ] }
    })
}

/// The tenancy case of one route. A route without one panics.
async fn check(ctx: &Ctx, method: &str, path: &str) {
    let (a, b) = (ctx.a, ctx.b);
    let not_found = StatusCode::NOT_FOUND;
    let metric = "metric=monitorflow_cpu_usage_ratio";
    match (method, path) {
        // Tenant-free: health and session handling.
        ("GET", "/api/health") | ("GET", "/api/health/ready") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(!Ctx::mentions(&body, b.customer));
        }
        ("POST", "/api/auth/login") => {
            let body = json!({ "username": "admin-a", "password": PASSWORD });
            let (status, body) = ctx.send(method, path, None, Some(body)).await;
            assert_eq!(status, StatusCode::OK);
            assert!(!Ctx::mentions(&body, b.customer) && !Ctx::mentions(&body, b.site));
        }
        // First-run setup (ADR-0071): users exist, so it is done and says
        // nothing else.
        ("GET", "/api/setup") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body, json!({ "pending": false }));
        }
        ("POST", "/api/setup") => {
            let body = json!({ "token": "0".repeat(64), "username": "eve", "password": PASSWORD });
            let (status, body) = ctx.send(method, path, None, Some(body)).await;
            assert_eq!(status, StatusCode::CONFLICT);
            assert!(!Ctx::mentions(&body, b.customer) && !Ctx::mentions(&body, b.site));
        }
        ("POST", "/api/auth/logout") => {
            // On a throwaway session, so the shared one stays valid.
            let (_, cookie) = login(&ctx.app(), "admin-a").await;
            let (status, _) = ctx.send(method, path, Some(&cookie), None).await;
            assert_eq!(status, StatusCode::NO_CONTENT);
        }
        ("GET", "/api/auth/me") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(
                body["roles"],
                json!([{ "role": "administrator", "customer_id": a.customer, "site_id": null }])
            );
            // Another customer's existence shows nowhere (ADR-0104).
            assert_eq!(body["multi_customer"], false);
        }
        // Sign-in providers on the login page (ADR-0145): no customer or
        // site in them, and the sign-in itself only redirects.
        ("GET", "/api/auth/providers") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(!Ctx::mentions(&body, b.customer) && !Ctx::mentions(&body, b.site));
        }
        ("GET", "/api/auth/oidc/{id}/start") | ("GET", "/api/auth/oidc/callback") => {
            let (status, _) = ctx.call(method, &concrete(path), None).await;
            assert_eq!(status, StatusCode::SEE_OTHER);
        }
        // Server-wide: only global administrators manage sign-in providers.
        ("GET", "/api/identity-providers")
        | ("POST", "/api/identity-providers")
        | ("POST", "/api/identity-providers/test")
        | ("GET", "/api/identity-providers/{id}")
        | ("PUT", "/api/identity-providers/{id}")
        | ("DELETE", "/api/identity-providers/{id}")
        | ("GET", "/api/identity-providers/{id}/groups")
        | ("PUT", "/api/identity-providers/{id}/groups") => {
            let settings =
                json!({ "kind": "oidc", "issuer": "https://id.example.com", "client_id": "mf" });
            let body = match method {
                "POST" | "PUT" if path.ends_with("groups") => Some(json!({ "mappings": [] })),
                "POST" | "PUT" => Some(json!({ "name": "x", "settings": settings })),
                _ => None,
            };
            assert_eq!(
                ctx.status(method, &concrete(path), body).await,
                StatusCode::FORBIDDEN
            );
        }
        // Server-wide: one PSA connection serves every customer, so only
        // global administrators manage it (ADR-0164).
        ("GET", "/api/psa/connection")
        | ("PUT", "/api/psa/connection")
        | ("DELETE", "/api/psa/connection")
        | ("POST", "/api/psa/connection/test") => {
            let body = matches!(method, "PUT" | "POST").then(|| {
                json!({ "base_url": "https://halo.example.com", "client_id": "x", "client_secret": "y" })
            });
            assert_eq!(ctx.status(method, path, body).await, StatusCode::FORBIDDEN);
        }
        // Server-wide: one Wazuh serves every customer (ADR-0247).
        ("GET", "/api/wazuh/connection")
        | ("PUT", "/api/wazuh/connection")
        | ("DELETE", "/api/wazuh/connection")
        | ("POST", "/api/wazuh/connection/test") => {
            let body = matches!(method, "PUT" | "POST").then(|| {
                json!({"api": {"url": "https://wazuh.example.com", "user": "x", "password": "y"}})
            });
            assert_eq!(ctx.status(method, path, body).await, StatusCode::FORBIDDEN);
        }
        // Agents and matches name every customer's machines.
        ("GET", "/api/wazuh/agents")
        | ("PUT", "/api/wazuh/links/{server_id}")
        | ("DELETE", "/api/wazuh/links/{server_id}")
        | ("POST", "/api/wazuh/links/confirm") => {
            let uri = path.replace("{server_id}", &a.server.to_string());
            let body = Some(json!({ "state": "none" }));
            assert_eq!(ctx.status(method, &uri, body).await, StatusCode::FORBIDDEN);
        }
        ("GET", "/api/wazuh/servers") => {
            sqlx::query(
                "INSERT INTO wazuh_connections (api_url, api_user, api_password)
                 VALUES ('https://wazuh.example.com:55000', 'x', 'y') ON CONFLICT DO NOTHING",
            )
            .execute(&ctx.pool)
            .await
            .unwrap();
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(Ctx::mentions(&body, a.server) && !Ctx::mentions(&body, b.server));
        }
        ("GET", "/api/servers/{id}/wazuh")
        | ("GET", "/api/servers/{id}/wazuh/vulnerabilities")
        | ("GET", "/api/servers/{id}/wazuh/alerts") => {
            let uri = path.replace("{id}", &b.server.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        // Personal (ADR-0137): only the signed-in person's own preferences,
        // no customer or site in them.
        ("GET", "/api/me/preferences") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(!Ctx::mentions(&body, b.customer) && !Ctx::mentions(&body, b.site));
        }
        ("PUT", "/api/me/preferences") => {
            let body = json!({ "theme": "dark" });
            let (status, body) = ctx.call(method, path, Some(body)).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body, json!({ "theme": "dark" }));
        }
        // Personal (ADR-0141): one's own password only. A wrong current
        // password changes nothing, so the shared session lives on.
        ("POST", "/api/me/password") => {
            let body = json!({ "current_password": "not it at all", "new_password": "another long password" });
            let (status, body) = ctx.call(method, path, Some(body)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert!(!Ctx::mentions(&body, b.customer) && !Ctx::mentions(&body, b.site));
        }
        // Personal (ADR-0186): one's own phones only. B's phone is not
        // found, whatever is asked of it, and stays as it was.
        ("GET", "/api/me/phones") | ("POST", "/api/me/phones") => {
            let body = (method == "POST").then(|| json!({ "name": "A's phone" }));
            let (status, body) = ctx.call(method, path, body).await;
            assert!(status.is_success(), "{status} {body}");
            assert!(!body.to_string().contains("member-b"), "{body}");
        }
        ("PUT", "/api/me/phones/{id}")
        | ("DELETE", "/api/me/phones/{id}")
        | ("PUT", "/api/me/phones/{id}/push")
        | ("DELETE", "/api/me/phones/{id}/push")
        | ("POST", "/api/me/phones/{id}/test") => {
            let theirs: Uuid = sqlx::query_scalar(
                "INSERT INTO phones (user_id, name) VALUES ($1, 'member-b phone') RETURNING id",
            )
            .bind(b.member)
            .fetch_one(&ctx.pool)
            .await
            .unwrap();
            let uri = path.replace("{id}", &theirs.to_string());
            let body = match (method, path.ends_with("/push")) {
                ("PUT", true) => Some(json!({
                    "endpoint": "https://push.example.net/x",
                    "keys": {
                        "p256dh": "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
                        "auth": "BTBZMqHH6r4Tts7J_aSIgg",
                    },
                })),
                ("PUT", false) => Some(json!({ "name": "renamed" })),
                _ => None,
            };
            assert_eq!(ctx.status(method, &uri, body).await, StatusCode::NOT_FOUND);
            let (name, endpoint): (String, Option<String>) =
                sqlx::query_as("SELECT name, push_endpoint FROM phones WHERE id = $1")
                    .bind(theirs)
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!((name.as_str(), endpoint), ("member-b phone", None));
        }
        // Global: the agent releases the server holds (ADR-0053).
        ("GET", "/api/agent-releases") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(!Ctx::mentions(&body, b.customer));
        }
        // Global and public: agent release files (ADR-0054), none cached
        // here.
        ("GET", "/agent/{version}/{file}") => {
            let (status, _) = ctx.call(method, "/agent/latest/install.sh", None).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
        }
        // Server-wide install source (ADR-0054): read by customer
        // administrators, changed by global ones only.
        ("GET", "/api/settings/agent-install") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(!Ctx::mentions(&body, b.customer));
        }
        ("PUT", "/api/settings/agent-install") => {
            let body = json!({ "source": "central" });
            assert_eq!(
                ctx.status(method, path, Some(body)).await,
                StatusCode::FORBIDDEN
            );
        }
        // Server-wide public address: the same rule.
        ("GET", "/api/settings/public-address") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(!Ctx::mentions(&body, b.customer));
        }
        ("PUT", "/api/settings/public-address") => {
            let body = json!({ "address": "evil.example" });
            assert_eq!(
                ctx.status(method, path, Some(body)).await,
                StatusCode::FORBIDDEN
            );
        }
        // Listings: B never shows.
        ("GET", "/api/servers") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(
                Ctx::mentions(&body, a.server) && !Ctx::mentions(&body, b.server),
                "{body}"
            );
            // Asking for B's site lists nothing rather than B's servers.
            let (status, body) = ctx
                .call(method, &format!("{path}?site_id={}", b.site), None)
                .await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["servers"], json!([]), "{body}");
            // So does B's tag; A's server shows its own tag.
            let (status, body) = ctx
                .call(method, &format!("{path}?tag_id={}", b.tag), None)
                .await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["servers"], json!([]), "{body}");
            let body = ctx.call(method, path, None).await.1;
            assert!(
                Ctx::mentions(&body, a.tag) && !Ctx::mentions(&body, b.tag),
                "{body}"
            );
            // As they were: the test compares everything before and after.
            sqlx::query("UPDATE servers SET os_version = NULL WHERE id = ANY($1)")
                .bind(vec![a.server, b.server])
                .execute(&ctx.pool)
                .await
                .unwrap();
        }
        ("GET", "/api/servers/summary") => {
            // Counts A's servers only, whatever place it asks for.
            let (status, mine) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            let (_, own) = ctx
                .call(method, &format!("{path}?site_id={}", a.site), None)
                .await;
            assert_eq!(mine["total"], own["total"], "{mine} {own}");
            assert!(mine["total"].as_u64() > Some(0), "{mine}");
            for query in [
                format!("site_id={}", b.site),
                format!("customer_id={}", b.customer),
            ] {
                let (status, theirs) = ctx.call(method, &format!("{path}?{query}"), None).await;
                assert_eq!(
                    (status, theirs["total"].as_u64()),
                    (StatusCode::OK, Some(0)),
                    "{query}"
                );
            }
        }
        ("GET", "/api/sites") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(
                Ctx::mentions(&body, a.site) && !Ctx::mentions(&body, b.site),
                "{body}"
            );
        }
        ("GET", "/api/customers") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(
                Ctx::mentions(&body, a.customer) && !Ctx::mentions(&body, b.customer),
                "{body}"
            );
        }
        ("GET", "/api/relays") | ("GET", "/api/tokens") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            let (mine, theirs) = if path == "/api/relays" {
                (a.relay, b.relay)
            } else {
                (a.token, b.token)
            };
            assert!(
                Ctx::mentions(&body, mine) && !Ctx::mentions(&body, theirs),
                "{body}"
            );
        }
        ("GET", "/api/servers/{id}/packages")
        | ("GET", "/api/servers/{id}/inventory")
        | ("GET", "/api/servers/{id}/inventory/changes")
        | ("GET", "/api/servers/{id}/third-party")
        | ("GET", "/api/servers/{id}/commands")
        | ("GET", "/api/servers/{id}/rollback") => {
            let uri = path.replace("{id}", &b.server.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
            let uri = path.replace("{id}", &a.server.to_string());
            let (status, body) = ctx.call(method, &uri, None).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert!(!Ctx::mentions(&body, b.command), "{body}");
        }
        // Major upgrades (ADR-0182): both servers run Debian 12, and A sees
        // only its own, even when it names B's.
        ("GET", "/api/major-upgrades") => {
            sqlx::query("UPDATE servers SET os_version = 'debian 12' WHERE id = ANY($1)")
                .bind(vec![a.server, b.server])
                .execute(&ctx.pool)
                .await
                .unwrap();
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(
                Ctx::mentions(&body, a.server) && !Ctx::mentions(&body, b.server),
                "{body}"
            );
            let uri = format!("{path}?server_id={}", b.server);
            let (status, body) = ctx.call(method, &uri, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["servers"], json!([]), "{body}");
        }
        // Check suggestions by the AI (ADR-0239): B's server does not
        // exist for A, and nothing is asked for it.
        ("GET", "/api/servers/{id}/ai-suggestions") => {
            let uri = path.replace("{id}", &b.server.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
            let uri = path.replace("{id}", &a.server.to_string());
            let (status, body) = ctx.call(method, &uri, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["suggestions"], json!([]), "{body}");
        }
        ("POST", "/api/servers/{id}/ai-suggestions") => {
            let uri = path.replace("{id}", &b.server.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
        }
        ("POST", "/api/servers/{id}/ai-suggestions/{suggestion}/accept")
        | ("POST", "/api/servers/{id}/ai-suggestions/{suggestion}/refuse") => {
            let uri = path
                .replace("{id}", &b.server.to_string())
                .replace("{suggestion}", &Uuid::new_v4().to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
        }
        // Recommendations: B's server does not exist for A.
        ("GET", "/api/servers/{id}/recommendations") => {
            let uri = path.replace("{id}", &b.server.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
            let uri = path.replace("{id}", &a.server.to_string());
            assert_eq!(
                ctx.status(method, &uri, None).await,
                StatusCode::OK,
                "{uri}"
            );
        }
        // Discovery interval and Scan now (ADR-0232): B's site and server
        // do not exist for A, a change leaves B's interval as it was, and
        // no scan is asked of B's agent.
        ("GET", "/api/sites/{id}/discovery-interval")
        | ("PUT", "/api/sites/{id}/discovery-interval") => {
            let uri = path.replace("{id}", &b.site.to_string());
            let body = method.eq("PUT").then(|| json!({ "interval_s": 3600 }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
            let interval: i32 =
                sqlx::query_scalar("SELECT discovery_interval_s FROM sites WHERE id = $1")
                    .bind(b.site)
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(interval, 300);
            let uri = path.replace("{id}", &a.site.to_string());
            let body = method.eq("PUT").then(|| json!({ "interval_s": 300 }));
            assert_eq!(
                ctx.status(method, &uri, body).await,
                StatusCode::OK,
                "{uri}"
            );
        }
        ("GET", "/api/servers/{id}/discovery") | ("POST", "/api/servers/{id}/discovery/scan") => {
            let uri = path.replace("{id}", &b.server.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
            let asked: i64 =
                sqlx::query_scalar("SELECT count(*) FROM discovery_scans WHERE server_id = $1")
                    .bind(b.server)
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(asked, 0);
        }
        ("POST", "/api/servers/{id}/recommendations/dismiss")
        | ("POST", "/api/servers/{id}/recommendations/restore") => {
            let uri = path.replace("{id}", &b.server.to_string());
            let body = Some(json!({ "key": "postgresql" }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
        }
        // Accepting adds checks to B's server only for B (ADR-0230).
        ("POST", "/api/servers/{id}/recommendations/accept") => {
            let rows = || async {
                sqlx::query_scalar::<_, i64>(
                    "SELECT count(*) FROM sensor_configs WHERE server_id = $1",
                )
                .bind(b.server)
                .fetch_one(&ctx.pool)
                .await
                .unwrap()
            };
            let before = rows().await;
            let uri = path.replace("{id}", &b.server.to_string());
            let body = Some(json!({ "accept": [{ "key": "postgresql" }] }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
            assert_eq!(rows().await, before);
        }
        ("POST", "/api/servers/{id}/commands") => {
            let uri = path.replace("{id}", &b.server.to_string());
            let body = json!({ "kind": "apply_updates" });
            assert_eq!(ctx.status(method, &uri, Some(body)).await, not_found);
            let queued: i64 =
                sqlx::query_scalar("SELECT count(*) FROM commands WHERE server_id = $1")
                    .bind(b.server)
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(queued, 1, "only B's own fixture command");
        }
        ("POST", "/api/servers/{id}/ai-commands")
        | ("POST", "/api/sites/{id}/ai-commands")
        | ("POST", "/api/servers/{id}/software")
        | ("POST", "/api/servers/{id}/major-upgrade/preupgrade") => {
            let id = if path.starts_with("/api/sites") {
                b.site
            } else {
                b.server
            };
            let uri = path.replace("{id}", &id.to_string());
            let body = Some(json!({ "on": false }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
            let queued: i64 =
                sqlx::query_scalar("SELECT count(*) FROM commands WHERE server_id = $1")
                    .bind(b.server)
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(queued, 1, "only B's own fixture command");
        }
        // Remote terminals (ADR-0190): B's server and sessions do not exist
        // for A.
        ("POST", "/api/servers/{id}/remote-sessions")
        | ("GET", "/api/servers/{id}/remote-sessions") => {
            let uri = path.replace("{id}", &b.server.to_string());
            let body = method.eq("POST").then(|| json!({ "kind": "terminal" }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
            let started: i64 = sqlx::query_scalar(
                // Other cases insert B's own sessions, as `bob`.
                "SELECT count(*) FROM remote_sessions WHERE username <> 'bob'",
            )
            .fetch_one(&ctx.pool)
            .await
            .unwrap();
            assert_eq!(started, 0);
        }
        ("GET", "/api/remote-sessions/{id}")
        | ("POST", "/api/remote-sessions/{id}/close")
        | ("GET", "/api/remote-sessions/{id}/recording")
        | ("GET", "/api/remote-sessions/{id}/recording/frames/{seq}") => {
            let session = uuid::Uuid::new_v4();
            sqlx::query(
                "INSERT INTO remote_sessions (id, server_id, kind, username, token_sha256,
                     token_expires_at, recorded, idle_timeout_seconds)
                 VALUES ($1, $2, 'terminal', 'bob', sha256('t'::bytea), now() + interval '1 minute',
                         true, 900)",
            )
            .bind(session)
            .bind(b.server)
            .execute(&ctx.pool)
            .await
            .unwrap();
            // A picture of B's recording, for A to miss.
            sqlx::query(
                "INSERT INTO remote_desktop_frames (session_id, seq, at_ms, x, y, width, height,
                     screen_width, screen_height, image)
                 VALUES ($1, 0, 0, 0, 0, 8, 8, 8, 8, 'png')",
            )
            .bind(session)
            .execute(&ctx.pool)
            .await
            .unwrap();
            let uri = path
                .replace("{id}", &session.to_string())
                .replace("{seq}", "0");
            assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
            let closed: Option<Timestamp> =
                sqlx::query_scalar("SELECT closed_at FROM remote_sessions WHERE id = $1")
                    .bind(session)
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(closed, None, "A cannot close B's session");
        }
        // Files (ADR-0198): B's server does not exist for A, and no files
        // session starts.
        ("GET", "/api/servers/{id}/files")
        | ("DELETE", "/api/servers/{id}/files")
        | ("GET", "/api/servers/{id}/files/roots")
        | ("GET", "/api/servers/{id}/files/preview")
        | ("GET", "/api/servers/{id}/files/content")
        | ("PUT", "/api/servers/{id}/files/content")
        | ("POST", "/api/servers/{id}/files/move")
        | ("POST", "/api/servers/{id}/files/folders") => {
            let uri = format!(
                "{}?path=/etc/hosts",
                path.replace("{id}", &b.server.to_string())
            );
            let body = method
                .eq("POST")
                .then(|| json!({ "path": "/srv/new", "from": "/a", "to": "/b" }));
            let body = match path {
                "/api/servers/{id}/files/move" => Some(json!({ "from": "/a", "to": "/b" })),
                "/api/servers/{id}/files/folders" => Some(json!({ "path": "/srv/new" })),
                _ => body,
            };
            let uri = if method == "POST" {
                path.replace("{id}", &b.server.to_string())
            } else {
                uri
            };
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
            let started: i64 =
                sqlx::query_scalar("SELECT count(*) FROM remote_sessions WHERE kind = 'files'")
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(started, 0);
        }
        // Processes (ADR-0241): B's server does not exist for A, no
        // processes session starts and nothing is ended.
        ("GET", "/api/servers/{id}/processes") | ("POST", "/api/servers/{id}/processes/end") => {
            let uri = path.replace("{id}", &b.server.to_string());
            let body = (method == "POST").then(|| json!({ "pid": 812, "started_at_ms": 0 }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
            let started: i64 =
                sqlx::query_scalar("SELECT count(*) FROM remote_sessions WHERE kind = 'processes'")
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(started, 0);
        }
        // Services (ADR-0241): B's server does not exist for A, no
        // services session starts and nothing changes.
        ("GET", "/api/servers/{id}/services") | ("POST", "/api/servers/{id}/services/actions") => {
            let uri = path.replace("{id}", &b.server.to_string());
            let body =
                (method == "POST").then(|| json!({ "name": "nginx.service", "action": "stop" }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
            let started: i64 =
                sqlx::query_scalar("SELECT count(*) FROM remote_sessions WHERE kind = 'services'")
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(started, 0);
        }
        // Registry (ADR-0241): the same for B's server's keys, read or
        // changed.
        ("GET", "/api/servers/{id}/registry")
        | ("PUT" | "DELETE", "/api/servers/{id}/registry/values")
        | ("POST" | "DELETE", "/api/servers/{id}/registry/keys") => {
            let key = r"HKLM%5CSOFTWARE%5CExample";
            let base = path.replace("{id}", &b.server.to_string());
            let (uri, body) = match method {
                "GET" | "DELETE" => (format!("{base}?key={key}"), None),
                "PUT" => (
                    base,
                    Some(
                        json!({"key": r"HKLM\SOFTWARE\Example", "name": "Level", "type": "REG_DWORD", "data": "3"}),
                    ),
                ),
                _ => (base, Some(json!({"key": r"HKLM\SOFTWARE\Example"}))),
            };
            assert_eq!(
                ctx.status(method, &uri, body).await,
                not_found,
                "{method} {uri}"
            );
            let started: i64 =
                sqlx::query_scalar("SELECT count(*) FROM remote_sessions WHERE kind = 'registry'")
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(started, 0);
        }
        // Not a WebSocket request: refused before any session is touched.
        ("GET", "/api/remote-sessions/{id}/socket") => {
            let uri = path.replace("{id}", &uuid::Uuid::new_v4().to_string());
            let status = ctx.status(method, &uri, None).await;
            assert!(status.is_client_error(), "{uri}: {status}");
        }
        ("POST", "/api/remediation/ai-commands") => {
            // A's administrator switches A's servers, never B's.
            let body = Some(json!({ "on": false }));
            let (status, change) = ctx.call(method, path, body).await;
            assert_eq!(status, StatusCode::OK, "{change}");
            assert!(!Ctx::mentions(&change, b.server), "{change}");
            let queued: i64 =
                sqlx::query_scalar("SELECT count(*) FROM commands WHERE server_id = $1")
                    .bind(b.server)
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(queued, 1, "only B's own fixture command");
        }
        ("POST", "/api/servers/{id}/sources") | ("DELETE", "/api/servers/{id}/sources") => {
            let uri = path.replace("{id}", &b.server.to_string());
            let body = method
                .eq("POST")
                .then(|| json!({ "mirrors": [{ "name": "debian" }], "mode": "replace" }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found);
            let queued: i64 =
                sqlx::query_scalar("SELECT count(*) FROM commands WHERE server_id = $1")
                    .bind(b.server)
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(queued, 1, "only B's own fixture command");
        }
        ("GET", "/api/servers/{id}/sources")
        | ("POST", "/api/servers/{id}/sources/use-mirror")
        | ("GET", "/api/sites/{id}/sources")
        | ("POST", "/api/sites/{id}/sources/use-mirror")
        | ("DELETE", "/api/sites/{id}/sources") => {
            let id = if path.starts_with("/api/sites") {
                b.site
            } else {
                b.server
            };
            let uri = path.replace("{id}", &id.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
            let queued: i64 =
                sqlx::query_scalar("SELECT count(*) FROM commands WHERE server_id = $1")
                    .bind(b.server)
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(queued, 1, "only B's own fixture command");
        }
        // Package exclusions (ADR-0237): B's site and server do not exist
        // for A, and a PUT on them stores nothing.
        ("GET", "/api/sites/{id}/update-exclusions")
        | ("PUT", "/api/sites/{id}/update-exclusions")
        | ("GET", "/api/servers/{id}/update-exclusions")
        | ("PUT", "/api/servers/{id}/update-exclusions") => {
            let id = if path.starts_with("/api/sites") {
                b.site
            } else {
                b.server
            };
            let uri = path.replace("{id}", &id.to_string());
            let body = method.eq("PUT").then(
                || json!({ "exclusions": [{ "manager": "os", "pattern": "linux-image-*" }] }),
            );
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
            let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM package_exclusions")
                .fetch_one(&ctx.pool)
                .await
                .unwrap();
            assert_eq!(stored, 0, "{uri}");
        }
        ("GET", "/api/commands/{id}") => {
            let uri = format!("/api/commands/{}", b.command);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        ("GET", "/api/campaigns") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(
                Ctx::mentions(&body, a.campaign) && !Ctx::mentions(&body, b.campaign),
                "{body}"
            );
            let uri = format!("{path}?customer_id={}", b.customer);
            let (status, body) = ctx.call(method, &uri, None).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["campaigns"], json!([]));
        }
        ("POST", "/api/campaigns") => {
            let body = json!({ "customer_id": b.customer, "name": "x", "site_id": b.site });
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
            // A's campaign cannot reach B's servers or sites.
            for target in [
                json!({ "server_ids": [b.server] }),
                json!({ "site_id": b.site }),
                json!({ "tag_id": b.tag }),
            ] {
                let mut body = json!({ "customer_id": a.customer, "name": "x" });
                body.as_object_mut()
                    .unwrap()
                    .extend(target.as_object().unwrap().clone());
                let (status, answer) = ctx.call(method, path, Some(body)).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
            }
            let count: i64 = sqlx::query_scalar("SELECT count(*) FROM campaigns")
                .fetch_one(&ctx.pool)
                .await
                .unwrap();
            assert_eq!(count, 2, "only the fixtures");
        }
        // Works out a window from the body alone (ADR-0199): it reads no
        // campaign, server or site, so nothing of B's can show in it.
        ("POST", "/api/campaigns/next-window") => {
            let window = json!({ "kind": "weekly", "weekdays": [1, 2, 3, 4, 5, 6, 7],
                "start": "04:00", "end": "05:00", "timezone": "UTC" });
            let body = json!({ "windows": [window] });
            let (status, answer) = ctx.call(method, path, Some(body)).await;
            assert_eq!(status, StatusCode::OK, "{answer}");
            assert!(answer["next_window"]["starts_at"].is_string(), "{answer}");
            assert!(
                !Ctx::mentions(&answer, b.customer) && !Ctx::mentions(&answer, b.site),
                "{answer}"
            );
        }
        ("GET", "/api/campaigns/{id}") => {
            let uri = format!("/api/campaigns/{}", b.campaign);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
            let uri = format!("/api/campaigns/{}", a.campaign);
            let (status, body) = ctx.call(method, &uri, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(
                Ctx::mentions(&body, a.server) && !Ctx::mentions(&body, b.server),
                "{body}"
            );
        }
        ("PUT", "/api/campaigns/{id}") => {
            let uri = format!("/api/campaigns/{}", b.campaign);
            let body = json!({ "customer_id": b.customer, "name": "x", "site_id": b.site });
            assert_eq!(ctx.status(method, &uri, Some(body)).await, not_found);
            // A's campaign can neither move to B nor reach B's servers or sites.
            let uri = format!("/api/campaigns/{}", a.campaign);
            let body = json!({ "customer_id": b.customer, "name": "x", "site_id": b.site });
            assert_eq!(ctx.status(method, &uri, Some(body)).await, not_found);
            for target in [
                json!({ "server_ids": [b.server] }),
                json!({ "site_id": b.site }),
                json!({ "tag_id": b.tag }),
            ] {
                let mut body = json!({ "customer_id": a.customer, "name": "x" });
                body.as_object_mut()
                    .unwrap()
                    .extend(target.as_object().unwrap().clone());
                let (status, answer) = ctx.call(method, &uri, Some(body)).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
            }
            let customers: Vec<Uuid> =
                sqlx::query_scalar("SELECT customer_id FROM campaigns WHERE id = ANY($1)")
                    .bind([a.campaign, b.campaign])
                    .fetch_all(&ctx.pool)
                    .await
                    .unwrap();
            assert!(customers.contains(&a.customer) && customers.contains(&b.customer));
        }
        ("DELETE", "/api/campaigns/{id}") => {
            let uri = format!("/api/campaigns/{}", b.campaign);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
            let left: i64 = sqlx::query_scalar("SELECT count(*) FROM campaigns WHERE id = $1")
                .bind(b.campaign)
                .fetch_one(&ctx.pool)
                .await
                .unwrap();
            assert_eq!(left, 1);
        }
        ("POST", "/api/campaigns/{id}/start")
        | ("POST", "/api/campaigns/{id}/pause")
        | ("POST", "/api/campaigns/{id}/resume")
        | ("POST", "/api/campaigns/{id}/stop")
        | ("POST", "/api/campaigns/{id}/relaunch")
        | ("GET", "/api/campaigns/{id}/runs") => {
            let uri = path.replace("{id}", &b.campaign.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
            let state: String = sqlx::query_scalar("SELECT state FROM campaigns WHERE id = $1")
                .bind(b.campaign)
                .fetch_one(&ctx.pool)
                .await
                .unwrap();
            assert_eq!(state, "draft");
        }
        // The software catalogue (ADR-0188): another customer's entries
        // are neither listed, changed nor removed, nor added for it.
        ("GET", "/api/software")
        | ("POST", "/api/software")
        | ("PUT", "/api/software/{id}")
        | ("DELETE", "/api/software/{id}") => {
            let theirs: Uuid = sqlx::query_scalar(
                "INSERT INTO software_catalog (customer_id, name, manager, package_id, source)
                 VALUES ($1, 'Theirs', 'winget', $2, 'winget') RETURNING id",
            )
            .bind(b.customer)
            .bind(format!("Globex.{}", Uuid::new_v4().simple()))
            .fetch_one(&ctx.pool)
            .await
            .unwrap();
            let body =
                json!({ "customer_id": b.customer, "name": "x", "package_id": "Globex.Mine" });
            match method {
                "GET" => {
                    let (status, list) = ctx.call(method, path, None).await;
                    assert_eq!(status, StatusCode::OK);
                    assert!(!Ctx::mentions(&list, theirs) && !Ctx::mentions(&list, b.customer));
                    let uri = format!("{path}?customer_id={}", b.customer);
                    let (_, list) = ctx.call(method, &uri, None).await;
                    assert!(!Ctx::mentions(&list, theirs), "{list}");
                }
                "POST" => assert_eq!(ctx.status(method, path, Some(body)).await, not_found),
                _ => {
                    let uri = path.replace("{id}", &theirs.to_string());
                    let body = (method == "PUT").then_some(body);
                    assert_eq!(ctx.status(method, &uri, body).await, not_found);
                }
            }
            let name: String =
                sqlx::query_scalar("SELECT name FROM software_catalog WHERE id = $1")
                    .bind(theirs)
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(name, "Theirs");
            let added: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM software_catalog WHERE package_id = 'Globex.Mine'",
            )
            .fetch_one(&ctx.pool)
            .await
            .unwrap();
            assert_eq!(added, 0);
        }
        // An upload names no customer; a file of B's catalogue cannot be
        // named by A without uploading it (ADR-0188).
        ("POST", "/api/software/files") => {
            let sha256 = format!("{:0>64}", Uuid::new_v4().simple().to_string());
            sqlx::query("INSERT INTO software_files (sha256, size) VALUES ($1, 1)")
                .bind(&sha256)
                .execute(&ctx.pool)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO software_catalog (customer_id, name, manager, package_id, source,
                     file_sha256)
                 VALUES ($1, 'Theirs', 'msi', '{6F1C2E7A-3B9D-4C55-A0E2-8D4F7B1A9C30}', '', $2)",
            )
            .bind(b.customer)
            .bind(&sha256)
            .execute(&ctx.pool)
            .await
            .unwrap();
            assert_eq!(
                ctx.status(method, path, Some(json!({}))).await,
                StatusCode::BAD_REQUEST
            );
            let body = json!({ "customer_id": a.customer, "name": "x", "manager": "msi",
                               "file_sha256": sha256 });
            assert_eq!(
                ctx.status("POST", "/api/software", Some(body)).await,
                StatusCode::BAD_REQUEST
            );
            let named: i64 =
                sqlx::query_scalar("SELECT count(*) FROM software_catalog WHERE file_sha256 = $1")
                    .bind(&sha256)
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(named, 1);
        }
        ("GET", "/api/remediation/rules") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(
                Ctx::mentions(&body, a.remediation_rule)
                    && !Ctx::mentions(&body, b.remediation_rule),
                "{body}"
            );
            let uri = format!("{path}?customer_id={}", b.customer);
            let (_, body) = ctx.call(method, &uri, None).await;
            assert_eq!(body["rules"], json!([]));
        }
        ("POST", "/api/remediation/rules") => {
            let body = json!({ "customer_id": b.customer, "kind": "deny", "pattern": "x" });
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
            let body = json!({
                "customer_id": a.customer, "site_id": b.site, "kind": "deny", "pattern": "x"
            });
            assert_eq!(
                ctx.status(method, path, Some(body)).await,
                StatusCode::BAD_REQUEST
            );
            let count: i64 = sqlx::query_scalar("SELECT count(*) FROM remediation_rules")
                .fetch_one(&ctx.pool)
                .await
                .unwrap();
            assert_eq!(count, 2, "only the fixtures");
        }
        ("DELETE", "/api/remediation/rules/{id}") => {
            let uri = format!("/api/remediation/rules/{}", b.remediation_rule);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
            let kept: i64 =
                sqlx::query_scalar("SELECT count(*) FROM remediation_rules WHERE id = $1")
                    .bind(b.remediation_rule)
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(kept, 1);
        }
        ("GET", "/api/remediation/policies") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(
                Ctx::mentions(&body, a.customer) && !Ctx::mentions(&body, b.customer),
                "{body}"
            );
            let uri = format!("{path}?customer_id={}", b.customer);
            let (_, body) = ctx.call(method, &uri, None).await;
            assert_eq!(body["policies"], json!([]));
        }
        ("PUT", "/api/remediation/policies") => {
            let body = json!({ "customer_id": b.customer, "low_impact_auto": false });
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
            let body = json!({
                "customer_id": a.customer, "site_id": b.site, "low_impact_auto": false
            });
            assert_eq!(
                ctx.status(method, path, Some(body)).await,
                StatusCode::BAD_REQUEST
            );
            let auto: bool = sqlx::query_scalar(
                "SELECT low_impact_auto FROM remediation_policies WHERE customer_id = $1",
            )
            .bind(b.customer)
            .fetch_one(&ctx.pool)
            .await
            .unwrap();
            assert!(auto);
        }
        ("POST", "/api/remediation/classify") => {
            let body = json!({ "customer_id": b.customer, "command": "reboot" });
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
            let body = json!({ "customer_id": a.customer, "site_id": b.site, "command": "x" });
            assert_eq!(
                ctx.status(method, path, Some(body)).await,
                StatusCode::BAD_REQUEST
            );
        }
        ("GET", "/api/relays/{id}") => {
            let uri = format!("/api/relays/{}", b.relay);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        ("POST", "/api/servers/{id}/revoke") | ("POST", "/api/relays/{id}/revoke") => {
            let id = if path.starts_with("/api/servers") {
                b.server
            } else {
                b.relay
            };
            let uri = path.replace("{id}", &id.to_string());
            assert_eq!(ctx.status(method, &uri, Some(json!({}))).await, not_found);
        }
        ("POST", "/api/relays/{id}/names") => {
            let uri = path.replace("{id}", &b.relay.to_string());
            let body = Some(json!({ "names": ["evil.example"] }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found);
        }
        ("POST", "/api/relays/{id}/update") => {
            let uri = path.replace("{id}", &b.relay.to_string());
            let body = Some(json!({ "version": "0.2.0" }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found);
        }
        ("GET", "/api/servers/{id}/proxmox")
        | ("GET", "/api/servers/{id}/proxmox/guests")
        | ("PUT", "/api/servers/{id}/proxmox")
        | ("DELETE", "/api/servers/{id}/proxmox") => {
            let uri = path.replace("{id}", &b.server.to_string());
            let body = method
                .eq("PUT")
                .then(|| json!({ "cluster": "pve", "node": "pve1", "vmid": 101 }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found);
            let mapped: i64 = sqlx::query_scalar("SELECT count(*) FROM server_proxmox_vms")
                .fetch_one(&ctx.pool)
                .await
                .unwrap();
            assert_eq!(mapped, 0);
            // On the cluster both customers' servers run on, A's
            // administrator cannot map A's server to B's guest, nor learn
            // from the answer that the guest is mapped (ADR-0093).
            if method == "PUT" {
                let uri = path.replace("{id}", &a.server.to_string());
                sqlx::query(
                    "INSERT INTO server_proxmox_vms (server_id, cluster, node, vmid)
                     VALUES ($1, 'pve', 'pve1', 101)",
                )
                .bind(b.server)
                .execute(&ctx.pool)
                .await
                .unwrap();
                let guest = |vmid: u32| json!({ "cluster": "pve", "node": "pve1", "vmid": vmid });
                let taken = ctx.call(method, &uri, Some(guest(101))).await;
                let free = ctx.call(method, &uri, Some(guest(102))).await;
                assert_eq!(taken.0, StatusCode::BAD_REQUEST, "{}", taken.1);
                assert_eq!(taken, free);
                let mapped: Vec<Uuid> =
                    sqlx::query_scalar("DELETE FROM server_proxmox_vms RETURNING server_id")
                        .fetch_all(&ctx.pool)
                        .await
                        .unwrap();
                assert_eq!(mapped, [b.server]);
            }
        }
        ("POST", "/api/tokens") => {
            let body = json!({ "role": "agent", "peer_id": "intruder", "site_id": b.site });
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
            // An ID removed from B's site cannot enroll in A's, and the
            // refusal says neither where it was nor that it was removed:
            // it is just taken (ADR-0062).
            sqlx::query(
                "INSERT INTO servers (peer_id, site_id, hostname, os_family, revoked_at)
                 VALUES ('gone-from-b', $1, 'gone', 'debian', now())",
            )
            .bind(b.site)
            .execute(&ctx.pool)
            .await
            .unwrap();
            let body = json!({ "role": "agent", "peer_id": "gone-from-b", "site_id": a.site });
            let (status, body) = ctx.call(method, path, Some(body)).await;
            assert_eq!(status, StatusCode::CONFLICT, "{body}");
            let b_site: String = sqlx::query_scalar("SELECT name FROM sites WHERE id = $1")
                .bind(b.site)
                .fetch_one(&ctx.pool)
                .await
                .unwrap();
            let text = body["error"].as_str().unwrap();
            assert!(
                text.contains("already taken")
                    && !text.contains("removed")
                    && !text.contains(&b_site),
                "{text}"
            );
            sqlx::query("DELETE FROM servers WHERE peer_id = 'gone-from-b'")
                .execute(&ctx.pool)
                .await
                .unwrap();
        }
        ("GET", "/api/install-keys") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            let text = body.to_string();
            assert!(
                Ctx::mentions(&body, a.install_key) && !Ctx::mentions(&body, b.install_key),
                "{body}"
            );
            assert!(
                text.contains("pending-a") && !text.contains("pending-b"),
                "{body}"
            );
        }
        ("GET", "/api/imports/sources") => {
            assert_eq!(ctx.status(method, path, None).await, StatusCode::OK);
        }
        ("GET", "/api/imports") => {
            let (mine, other) = (ctx.import(a.site).await, ctx.import(b.site).await);
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            let text = body.to_string();
            assert!(
                text.contains(&mine.to_string()) && !text.contains(&other.to_string()),
                "{body}"
            );
        }
        ("POST", "/api/imports") => {
            let body = json!({ "source": "none", "site_id": b.site, "files": [{"name": "a.yaml", "content": "x"}] });
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
        }
        ("GET", "/api/imports/{id}")
        | ("POST", "/api/imports/{id}/confirm")
        | ("POST", "/api/imports/{id}/undo") => {
            let uri = path.replace("{id}", &ctx.import(b.site).await.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        ("POST", "/api/install-keys") => {
            let body = json!({ "site_id": b.site });
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
        }
        ("DELETE", "/api/install-keys/{id}") => {
            let uri = format!("/api/install-keys/{}", b.install_key);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        ("POST", "/api/pending-hosts/{peer_id}/approve")
        | ("POST", "/api/pending-hosts/{peer_id}/reject") => {
            let uri = path.replace("{peer_id}", "pending-b");
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        ("DELETE", "/api/tokens/{id}") => {
            let uri = format!("/api/tokens/{}", b.token);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        ("GET", "/api/incidents") => {
            for query in [
                String::new(),
                format!("?server_id={}", b.server),
                format!("?site_id={}", b.site),
                format!("?state=open&severity=warning&server_id={}", b.server),
            ] {
                let (status, body) = ctx.call(method, &format!("{path}{query}"), None).await;
                assert_eq!(status, StatusCode::OK, "{query}");
                assert!(!Ctx::mentions(&body, b.incident), "{query}: {body}");
            }
            let (_, body) = ctx.call(method, path, None).await;
            assert!(Ctx::mentions(&body, a.incident));
        }
        // Direct repositories belong to one customer (ADR-0238): B's are
        // neither listed, read, changed nor removed, and A cannot add one
        // for B.
        ("GET", "/api/repositories") => {
            let theirs = ctx.repository(b.customer).await;
            for query in [String::new(), format!("?customer_id={}", b.customer)] {
                let (status, body) = ctx.call(method, &format!("{path}{query}"), None).await;
                assert_eq!(status, StatusCode::OK, "{query}");
                assert!(!Ctx::mentions(&body, theirs), "{query}: {body}");
                assert!(!Ctx::mentions(&body, b.customer), "{query}: {body}");
            }
        }
        ("POST", "/api/repositories") => {
            let (armored, fingerprint) = monitorflow_common::openpgp::testing::key(1);
            let body = json!({
                "customer_id": b.customer, "name": "Docker CE", "family": "apt",
                "url": "https://download.docker.com/linux/debian", "suite": "bookworm",
                "components": ["stable"],
                "key": { "armored": armored, "fingerprint": fingerprint },
            });
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
        }
        // Templates are the same for everyone.
        ("GET", "/api/repositories/templates") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(!Ctx::mentions(&body, b.customer));
        }
        // Reading a key touches no customer's data.
        ("POST", "/api/repositories/key") => {
            let (armored, fingerprint) = monitorflow_common::openpgp::testing::key(1);
            let (status, body) = ctx
                .call(method, path, Some(json!({ "armored": armored })))
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["fingerprint"], fingerprint);
        }
        ("GET", "/api/repositories/{id}")
        | ("PATCH", "/api/repositories/{id}")
        | ("DELETE", "/api/repositories/{id}") => {
            let uri = path.replace("{id}", &ctx.repository(b.customer).await.to_string());
            let body = method.eq("PATCH").then(|| json!({ "name": "Mine" }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found);
        }
        // B's repository on B's server or site: neither read, added, removed
        // nor sent again, and nothing is assigned.
        (_, p)
            if p.starts_with("/api/servers/{id}/repositories")
                || p.starts_with("/api/sites/{id}/repositories") =>
        {
            let theirs = ctx.repository(b.customer).await;
            let id = if path.starts_with("/api/sites") {
                b.site
            } else {
                b.server
            };
            let uri = path
                .replace("{id}", &id.to_string())
                .replace("{repository_id}", &theirs.to_string());
            let adds = method == "POST" && !path.ends_with("/apply");
            let body = adds.then(|| json!({ "repository_id": theirs }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found);
            let assigned: i64 =
                sqlx::query_scalar("SELECT count(*) FROM package_repository_assignments")
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(assigned, 0);
        }
        // Mirrors are global: a customer administrator sees none of them.
        ("GET", "/api/mirrors")
        | ("POST", "/api/mirrors")
        | ("GET", "/api/mirrors/catalog")
        | ("GET", "/api/mirrors/cache")
        | ("PUT", "/api/mirrors/cache")
        | ("GET", "/api/mirrors/{id}")
        | ("PATCH", "/api/mirrors/{id}")
        | ("DELETE", "/api/mirrors/{id}")
        | ("POST", "/api/mirrors/{id}/sync")
        | ("POST", "/api/mirrors/{id}/snapshots") => {
            let uri = path.replace("{id}", &ctx.mirror.to_string());
            let body = match method {
                "POST" => Some(json!({})),
                "PUT" => Some(json!({ "cap_bytes": null })),
                "PATCH" => Some(json!({ "mode": "full" })),
                _ => None,
            };
            assert_eq!(ctx.status(method, &uri, body).await, StatusCode::FORBIDDEN);
        }
        // Tickets of every customer's incidents: global administrators.
        ("GET", "/api/psa/tickets") => {
            assert_eq!(ctx.status(method, path, None).await, StatusCode::FORBIDDEN);
        }
        // The server is shared: updating it is for global administrators.
        ("GET", "/api/server-update")
        | ("GET", "/api/server-update/history")
        | ("POST", "/api/server-update")
        | ("POST", "/api/server-update/check") => {
            let body = method.eq("POST").then(|| json!({ "version": "99.0.0" }));
            assert_eq!(ctx.status(method, path, body).await, StatusCode::FORBIDDEN);
        }
        ("PUT", "/api/server-update/automatic") => {
            let body = Some(json!({ "enabled": true, "time": "03:00", "time_zone": "UTC" }));
            assert_eq!(ctx.status(method, path, body).await, StatusCode::FORBIDDEN);
        }
        // The release cache is shared too.
        ("POST", "/api/agent-releases/import") | ("POST", "/api/agent-releases/import-url") => {
            let body = Some(json!({ "url": "http://files.example/" }));
            assert_eq!(ctx.status(method, path, body).await, StatusCode::FORBIDDEN);
        }
        // Backups hold every customer's data: global administrators only.
        // Plugins run on the central server or every agent they are given
        // to: global administrators only (ADR-0103).
        ("GET", "/api/plugins")
        | ("POST", "/api/plugins")
        | ("POST", "/api/plugins/inspect")
        | ("DELETE", "/api/plugins/{id}")
        | ("PUT", "/api/plugins/{id}/places")
        | ("PUT", "/api/plugins/{id}/enabled")
        | ("GET", "/api/plugins/publishers")
        | ("POST", "/api/plugins/publishers")
        | ("DELETE", "/api/plugins/publishers/{id}") => {
            let id = ctx.plugins[0].to_string();
            let uri = match (method, path) {
                ("POST", "/api/plugins") => "/api/plugins?sha256=00".to_owned(),
                _ => path.replace("{id}", &id),
            };
            let body = match path {
                "/api/plugins/{id}/places" => Some(json!({ "places": [{}] })),
                "/api/plugins/{id}/enabled" => Some(json!({ "enabled": false })),
                "/api/plugins/publishers" => Some(json!({ "name": "x", "public_key": "x" })),
                _ => None,
            };
            assert_eq!(ctx.status(method, &uri, body).await, StatusCode::FORBIDDEN);
        }
        // The templates of application checks: the same for everyone.
        ("GET", "/api/check-templates") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(
                body["templates"].as_array().map(Vec::len),
                Some(14),
                "{body}"
            );
        }
        // Servers running each check: A's site and server rows, not B's.
        ("GET", "/api/checks/usage") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            let cpu = body["checks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == "cpu")
                .unwrap_or_else(|| panic!("{body}"));
            assert_eq!(cpu["servers"], 2, "{body}");
        }
        // Where plugins may be used: only the places A sees.
        ("GET", "/api/plugins/usable") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["plugins"].as_array().unwrap().len(), 1, "{body}");
            assert_eq!(body["plugins"][0]["site_ids"], json!([a.site]), "{body}");
            assert!(
                !Ctx::mentions(&body, b.customer) && !Ctx::mentions(&body, b.site),
                "{body}"
            );
        }
        ("GET", "/api/backups") | ("POST", "/api/backups") | ("GET", "/api/backups/{name}") => {
            let uri = path.replace("{name}", "monitorflow-backup-20261029T030000Z-daily.tar.gz");
            assert_eq!(ctx.status(method, &uri, None).await, StatusCode::FORBIDDEN);
        }
        // The audit log spans every customer: global administrators only
        // (ADR-0236).
        ("GET", "/api/audit-log/chain") => {
            assert_eq!(ctx.status(method, path, None).await, StatusCode::FORBIDDEN);
        }
        // The license covers the central server itself: global
        // administrators only (ADR-0100).
        ("GET", "/api/license")
        | ("PUT", "/api/license")
        | ("DELETE", "/api/license")
        | ("DELETE", "/api/license/servers/{name}") => {
            let body = (method == "PUT").then(|| json!({ "text": "" }));
            let uri = path.replace("{name}", "host2");
            assert_eq!(ctx.status(method, &uri, body).await, StatusCode::FORBIDDEN);
        }
        // The certificate authority serves every customer: global
        // administrators only.
        ("GET", "/api/certificate-authority")
        | ("POST", "/api/certificate-authority/rotation")
        | ("POST", "/api/certificate-authority/rotation/next") => {
            let body = (method == "POST").then(|| json!({}));
            assert_eq!(ctx.status(method, path, body).await, StatusCode::FORBIDDEN);
        }
        // Automatic updates are server-wide: global administrators only.
        ("GET", "/api/auto-update")
        | ("GET", "/api/settings/auto-update")
        | ("PUT", "/api/settings/auto-update")
        | ("GET", "/api/settings/server")
        | ("PUT", "/api/settings/server")
        | ("PUT", "/api/settings/retention")
        | ("GET", "/api/settings/remote-access")
        | ("PUT", "/api/settings/remote-access")
        | ("GET", "/api/auto-update/{kind}/peers")
        | ("GET", "/api/auto-update/{kind}/versions/peers")
        | ("POST", "/api/auto-update/rollouts/{kind}/{version}/resume") => {
            let uri = path
                .replace("{kind}/peers", "agent/peers?state=waiting")
                .replace("{kind}", "agent")
                .replace("{version}", "0.1.0");
            let body = method.ne("GET").then(|| json!({}));
            assert_eq!(ctx.status(method, &uri, body).await, StatusCode::FORBIDDEN);
        }
        // Server-wide, and no customer's data: every user reads whether AI
        // is on, for Approvals; only global administrators change it.
        // The address of a local model is in the operator's network, for
        // global administrators only (ADR-0096).
        ("GET", "/api/settings/ai") => {
            sqlx::query(
                "INSERT INTO server_settings (singleton, ai_provider, ai_base_url, ai_model)
                 VALUES (true, 'openai_compatible', 'http://ollama.operator.lan:11434/v1', 'qwen3')
                 ON CONFLICT (singleton) DO UPDATE
                 SET ai_provider = excluded.ai_provider, ai_base_url = excluded.ai_base_url,
                     ai_model = excluded.ai_model",
            )
            .execute(&ctx.pool)
            .await
            .unwrap();
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["provider"], "openai_compatible");
            assert_eq!(body["model"], "qwen3");
            assert_eq!(body["base_url"], Value::Null, "{body}");
            assert!(!body.to_string().contains("operator.lan"), "{body}");
            sqlx::query(
                "UPDATE server_settings
                 SET ai_provider = 'anthropic', ai_base_url = NULL, ai_model = NULL",
            )
            .execute(&ctx.pool)
            .await
            .unwrap();
        }
        ("PUT", "/api/settings/ai")
        | ("DELETE", "/api/settings/ai")
        | ("POST", "/api/settings/ai/test")
        | ("POST", "/api/settings/ai/models")
        | ("GET", "/api/settings/ai/subscription") => {
            let body = match method {
                "PUT" => Some(json!({ "model": "claude-opus-5-5", "enabled": false })),
                "POST" => Some(json!({})),
                _ => None,
            };
            assert_eq!(ctx.status(method, path, body).await, StatusCode::FORBIDDEN);
        }
        // Check suggestions by the AI (ADR-0239): global administrators.
        ("PUT", "/api/settings/ai/check-suggestions") => {
            let body = Some(json!({ "enabled": true }));
            assert_eq!(ctx.status(method, path, body).await, StatusCode::FORBIDDEN);
        }
        // The language of AI diagnoses (ADR-0181): global administrators.
        ("PUT", "/api/settings/ai/language") => {
            let body = Some(json!({ "language": "fr" }));
            assert_eq!(ctx.status(method, path, body).await, StatusCode::FORBIDDEN);
        }
        // Channels (ADR-0078): those of other customers do not exist for
        // this administrator, and nothing it writes reaches outside A.
        ("GET", "/api/notifications/channels") => {
            let other = ctx.channel(json!(b.customer)).await;
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(!body.to_string().contains(&other.to_string()), "{body}");
        }
        ("POST", "/api/notifications/channels") => {
            let hook = json!({ "kind": "webhook", "settings": { "url": "https://x.example/" } });
            let mut asks = vec![hook.clone()];
            for (field, id) in [("customer_id", b.customer), ("site_id", b.site)] {
                let mut ask = hook.clone();
                ask[field] = json!(id);
                asks.push(ask);
            }
            for ask in asks {
                assert_eq!(
                    ctx.status(method, path, Some(ask)).await,
                    StatusCode::FORBIDDEN
                );
            }
            // B's tag does not exist for A, even on A's own channel.
            let mut ask = hook.clone();
            ask["customer_id"] = json!(a.customer);
            ask["tag_id"] = json!(b.tag);
            assert_eq!(ctx.status(method, path, Some(ask)).await, not_found);
        }
        // Integration endpoints (ADR-0102): channels' rules, and B's events
        // cannot be replayed to A's endpoint.
        // The PSA's clients and the site matching: global administrators
        // only, even for a site of their own customer (ADR-0166).
        ("GET", "/api/psa/clients")
        | ("GET", "/api/psa/clients/{id}/sites")
        | ("GET", "/api/psa/site-links")
        | ("PUT", "/api/psa/site-links/{site_id}")
        | ("DELETE", "/api/psa/site-links/{site_id}") => {
            for site in [a.site, b.site] {
                let uri = path
                    .replace("{id}", "10")
                    .replace("{site_id}", &site.to_string());
                let body = method.eq("PUT").then(|| json!({ "client_id": 10 }));
                assert_eq!(ctx.status(method, &uri, body).await, StatusCode::FORBIDDEN);
            }
        }
        ("GET", "/api/integrations") => {
            let other = ctx.integration(json!(b.customer)).await;
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(!Ctx::mentions(&body, other), "{body}");
        }
        ("POST", "/api/integrations") => {
            let ask = json!({ "name": "psa", "url": "https://psa.example/" });
            for (field, id) in [("customer_id", b.customer), ("site_id", b.site)] {
                let mut to_b = ask.clone();
                to_b[field] = json!(id);
                assert_eq!(
                    ctx.status(method, path, Some(to_b)).await,
                    StatusCode::FORBIDDEN
                );
            }
            assert_eq!(
                ctx.status(method, path, Some(ask.clone())).await,
                StatusCode::FORBIDDEN
            );
            // Only a global administrator allows private addresses.
            let mut private = ask;
            private["customer_id"] = json!(a.customer);
            private["allow_private"] = json!(true);
            assert_eq!(
                ctx.status(method, path, Some(private)).await,
                StatusCode::FORBIDDEN
            );
        }
        ("PUT", "/api/integrations/{id}")
        | ("DELETE", "/api/integrations/{id}")
        | ("POST", "/api/integrations/{id}/state")
        | ("POST", "/api/integrations/{id}/secret")
        | ("POST", "/api/integrations/{id}/test")
        | ("GET", "/api/integrations/{id}/deliveries")
        | ("POST", "/api/integrations/{id}/replay") => {
            let ask = json!({ "name": "psa", "url": "https://psa.example/" });
            let body = match path.rsplit('/').next() {
                Some("{id}") if method == "PUT" => Some(ask.clone()),
                Some("state") => Some(json!({ "state": "paused" })),
                Some("replay") => {
                    Some(json!({ "from": "2026-01-01T00:00:00Z", "to": "2026-01-02T00:00:00Z" }))
                }
                _ => None,
            };
            for owner in [json!(b.customer), Value::Null] {
                let id = ctx.integration(owner).await.to_string();
                let uri = path.replace("{id}", &id);
                assert_eq!(ctx.status(method, &uri, body.clone()).await, not_found);
            }
            let own = ctx.integration(json!(a.customer)).await.to_string();
            let uri = path.replace("{id}", &own);
            if method == "PUT" {
                // Its own endpoint cannot be handed to B or to everything.
                let mut to_b = ask.clone();
                to_b["customer_id"] = json!(b.customer);
                for body in [ask, to_b] {
                    assert_eq!(
                        ctx.status(method, &uri, Some(body)).await,
                        StatusCode::FORBIDDEN
                    );
                }
            }
            if path.ends_with("/replay") {
                // An event of B is not A's to replay.
                sqlx::query("UPDATE integration_endpoints SET events = '{server.added}' WHERE id = $1::uuid")
                    .bind(&own)
                    .execute(&ctx.pool)
                    .await
                    .unwrap();
                let event: Uuid = sqlx::query_scalar(
                    "INSERT INTO integration_events (event, customer_id, subject, details)
                     VALUES ('server.added', $1, 'server:b', jsonb_build_object('site',
                             jsonb_build_object('id', $2::uuid, 'name', 'b')))
                     RETURNING id",
                )
                .bind(b.customer)
                .bind(b.site)
                .fetch_one(&ctx.pool)
                .await
                .unwrap();
                let ask = json!({ "event_id": event });
                assert_eq!(ctx.status(method, &uri, Some(ask)).await, not_found);
                let range = json!({ "from": "2020-01-01T00:00:00Z" });
                let (status, body) = ctx.call(method, &uri, Some(range)).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
                let range = json!({ "from": Timestamp::now() - SignedDuration::from_hours(1) });
                let (status, body) = ctx.call(method, &uri, Some(range)).await;
                assert_eq!(status, StatusCode::OK, "{body}");
                let leaked: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM integration_deliveries d
                     JOIN integration_events v ON v.seq = d.event_seq
                     WHERE d.endpoint_id = $1::uuid AND v.customer_id = $2",
                )
                .bind(&own)
                .bind(b.customer)
                .fetch_one(&ctx.pool)
                .await
                .unwrap();
                assert_eq!(leaked, 0);
            }
        }
        ("PUT", "/api/notifications/channels/{id}")
        | ("DELETE", "/api/notifications/channels/{id}")
        | ("POST", "/api/notifications/channels/{id}/test") => {
            let hook = json!({ "kind": "webhook", "settings": { "url": "https://x.example/" } });
            let body = (method == "PUT").then(|| hook.clone());
            for owner in [json!(b.customer), Value::Null] {
                let id = ctx.channel(owner).await.to_string();
                let uri = path.replace("{id}", &id);
                assert_eq!(
                    ctx.status(method, &uri, body.clone()).await,
                    StatusCode::NOT_FOUND
                );
            }
            // Its own channel cannot be handed to B or to everything.
            if method == "PUT" {
                let id = ctx.channel(json!(a.customer)).await.to_string();
                let uri = path.replace("{id}", &id);
                let mut to_b = hook.clone();
                to_b["customer_id"] = json!(b.customer);
                let mut their_tag = hook.clone();
                their_tag["customer_id"] = json!(a.customer);
                their_tag["tag_id"] = json!(b.tag);
                for body in [hook, to_b] {
                    assert_eq!(
                        ctx.status(method, &uri, Some(body)).await,
                        StatusCode::FORBIDDEN
                    );
                }
                assert_eq!(
                    ctx.status(method, &uri, Some(their_tag)).await,
                    StatusCode::NOT_FOUND
                );
            }
        }
        // Creation: a customer admin cannot create customers, nor sites of B.
        ("POST", "/api/customers") => {
            assert_eq!(
                ctx.status(method, path, Some(json!({ "name": "new" })))
                    .await,
                StatusCode::FORBIDDEN
            );
        }
        ("PUT", "/api/customers/{id}") => {
            let uri = format!("/api/customers/{}", b.customer);
            assert_eq!(
                ctx.status(method, &uri, Some(json!({ "name": "mine" })))
                    .await,
                StatusCode::FORBIDDEN
            );
        }
        // Users (ADR-0059): global administrators only.
        ("GET", "/api/users")
        | ("POST", "/api/users")
        | ("DELETE", "/api/users/{id}")
        | ("POST", "/api/users/{id}/link")
        | ("PUT", "/api/users/{id}/disabled")
        | ("POST", "/api/users/{id}/roles")
        | ("DELETE", "/api/users/{id}/roles") => {
            let body = json!({ "username": "eve", "role": "administrator", "disabled": true });
            let body = method.ne("GET").then_some(body);
            assert_eq!(
                ctx.status(method, &concrete(path), body).await,
                StatusCode::FORBIDDEN
            );
        }
        // Password links: no session, and no valid link.
        ("POST", "/api/password-link") | ("POST", "/api/password-link/use") => {
            let body = json!({ "token": "0".repeat(64), "password": PASSWORD });
            let (status, body) = ctx.send(method, path, None, Some(body)).await;
            assert_eq!(status, StatusCode::GONE);
            assert!(!Ctx::mentions(&body, b.customer) && !Ctx::mentions(&body, b.site));
        }
        ("POST", "/api/customers/{id}/sites") => {
            let uri = format!("/api/customers/{}/sites", b.customer);
            assert_eq!(
                ctx.status(method, &uri, Some(json!({ "name": "intruder" })))
                    .await,
                not_found
            );
        }
        // One resource of B: 404, as if it did not exist.
        ("GET", "/api/servers/{id}") => {
            assert_eq!(
                ctx.status(method, &format!("/api/servers/{}", b.server), None)
                    .await,
                not_found
            );
        }
        ("GET", "/api/remediation/incidents") => {
            for query in [
                String::new(),
                format!("?customer_id={}", b.customer),
                format!("?server_id={}", b.server),
                format!("?site_id={}", b.site),
                format!("?alert_incident_id={}", b.incident),
            ] {
                let (status, body) = ctx.call(method, &format!("{path}{query}"), None).await;
                assert_eq!(status, StatusCode::OK, "{query}");
                assert!(!Ctx::mentions(&body, b.remediation), "{query}: {body}");
            }
            let (_, body) = ctx.call(method, path, None).await;
            assert!(Ctx::mentions(&body, a.remediation));
        }
        ("GET", "/api/remediation/approvals") => {
            for query in [
                String::new(),
                format!("?customer_id={}", b.customer),
                format!("?server_id={}", b.server),
                format!("?site_id={}", b.site),
            ] {
                let (status, body) = ctx.call(method, &format!("{path}{query}"), None).await;
                assert_eq!(status, StatusCode::OK, "{query}");
                assert!(!Ctx::mentions(&body, b.pending), "{query}: {body}");
            }
            let (_, body) = ctx.call(method, path, None).await;
            assert!(Ctx::mentions(&body, a.pending), "{body}");
        }
        ("POST", "/api/remediation/approvals/{id}/approve")
        | ("POST", "/api/remediation/approvals/{id}/reject") => {
            let uri = path.replace("{id}", &b.pending.to_string());
            let body = if path.ends_with("reject") {
                json!({ "reason": "no" })
            } else {
                json!({})
            };
            assert_eq!(
                ctx.status(method, &uri, Some(body)).await,
                not_found,
                "{uri}"
            );
            let state: String =
                sqlx::query_scalar("SELECT state FROM remediation_pending_commands WHERE id = $1")
                    .bind(b.pending)
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(state, "pending");
        }
        // The script library (ADR-0189): B's scripts, runs and rules do
        // not exist for A, and nothing of A's runs on B's servers.
        ("GET", "/api/remediation/scripts")
        | ("GET", "/api/remediation/script-runs")
        | ("GET", "/api/remediation/automation-rules") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            for id in [b.script, b.script_run, b.automation_rule] {
                assert!(!Ctx::mentions(&body, id), "{body}");
            }
            let query = if path.ends_with("script-runs") {
                format!("?server_id={}", b.server)
            } else {
                format!("?customer_id={}", b.customer)
            };
            let uri = format!("{path}{query}");
            assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
        }
        ("POST", "/api/remediation/scripts") => {
            let body = json!({ "customer_id": b.customer, "name": "x", "interpreter": "sh",
                               "run_role": "operator", "body": "df -h" });
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
        }
        ("GET", "/api/remediation/scripts/{id}")
        | ("PUT", "/api/remediation/scripts/{id}")
        | ("DELETE", "/api/remediation/scripts/{id}")
        | ("POST", "/api/remediation/scripts/{id}/runs") => {
            let body = json!({ "customer_id": b.customer, "name": "disk", "interpreter": "sh",
                               "run_role": "operator", "body": "df -h" });
            let body = if path.ends_with("runs") {
                json!({ "target": { "kind": "site", "site_id": b.site } })
            } else {
                body
            };
            let uri = path.replace("{id}", &b.script.to_string());
            let send = (method != "GET" && method != "DELETE").then_some(body);
            assert_eq!(ctx.status(method, &uri, send).await, not_found, "{uri}");
            // A's script on B's servers: B's site, or B's server.
            if path.ends_with("runs") {
                let uri = path.replace("{id}", &a.script.to_string());
                for target in [
                    json!({ "kind": "site", "site_id": b.site }),
                    json!({ "kind": "servers", "server_ids": [b.server] }),
                    json!({ "kind": "business_service", "business_service_id": b.business_service }),
                    json!({ "kind": "tag", "tag_id": b.tag }),
                    json!({ "kind": "tag", "tag_id": a.tag, "customer_id": b.customer }),
                ] {
                    let body = json!({ "target": target });
                    assert_eq!(
                        ctx.status(method, &uri, Some(body)).await,
                        not_found,
                        "{target}"
                    );
                }
            }
            let deleted: Option<Timestamp> =
                sqlx::query_scalar("SELECT deleted_at FROM scripts WHERE id = $1")
                    .bind(b.script)
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert!(deleted.is_none());
        }
        ("GET", "/api/remediation/script-runs/{id}")
        | ("POST", "/api/remediation/script-runs/{id}/approve")
        | ("POST", "/api/remediation/script-runs/{id}/reject")
        | ("POST", "/api/remediation/script-runs/{id}/cancel") => {
            let uri = path.replace("{id}", &b.script_run.to_string());
            let body = path.ends_with("reject").then(|| json!({ "reason": "no" }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
            let state: String = sqlx::query_scalar("SELECT state FROM script_runs WHERE id = $1")
                .bind(b.script_run)
                .fetch_one(&ctx.pool)
                .await
                .unwrap();
            assert_eq!(state, "awaiting_approval");
        }
        ("POST", "/api/remediation/automation-rules") => {
            for (place, script) in [
                (json!({ "customer_id": b.customer }), b.script),
                (json!({ "site_id": b.site }), a.script),
                (json!({ "customer_id": a.customer }), b.script),
                (
                    json!({ "customer_id": a.customer, "tag_id": b.tag }),
                    a.script,
                ),
            ] {
                let mut body =
                    json!({ "name": "x", "event": "server_joined", "script_id": script });
                body.as_object_mut()
                    .unwrap()
                    .extend(place.as_object().unwrap().clone());
                assert_eq!(
                    ctx.status(method, path, Some(body)).await,
                    not_found,
                    "{place}"
                );
            }
        }
        ("GET", "/api/remediation/automation-rules/{id}")
        | ("PUT", "/api/remediation/automation-rules/{id}")
        | ("DELETE", "/api/remediation/automation-rules/{id}") => {
            let uri = path.replace("{id}", &b.automation_rule.to_string());
            let body = (method == "PUT").then(|| {
                json!({ "name": "x", "customer_id": a.customer, "event": "server_joined",
                        "script_id": a.script })
            });
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
            // A's rule cannot move to B.
            if method == "PUT" {
                let uri = path.replace("{id}", &a.automation_rule.to_string());
                let body = json!({ "name": "x", "customer_id": b.customer, "event": "server_joined",
                                   "script_id": a.script });
                assert_eq!(ctx.status(method, &uri, Some(body)).await, not_found);
            }
        }
        ("GET", "/api/remediation/events") => {
            for query in [
                String::new(),
                format!("?customer_id={}", b.customer),
                format!("?server_id={}", b.server),
                format!("?site_id={}", b.site),
                format!("?incident_id={}", b.remediation),
            ] {
                let (status, body) = ctx.call(method, &format!("{path}{query}"), None).await;
                assert_eq!(status, StatusCode::OK, "{query}");
                assert!(!Ctx::mentions(&body, b.remediation), "{query}: {body}");
            }
            let (_, body) = ctx.call(method, path, None).await;
            assert!(Ctx::mentions(&body, a.remediation), "{body}");
        }
        ("GET", "/api/remediation/alerts/{id}") | ("POST", "/api/remediation/alerts/{id}/run") => {
            let uri = path.replace("{id}", &b.incident.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
            let count: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM remediation_incidents WHERE alert_incident_id = $1",
            )
            .bind(b.incident)
            .fetch_one(&ctx.pool)
            .await
            .unwrap();
            assert!(count <= 1, "a new attempt opened across customers: {count}");
        }
        ("GET", "/api/remediation/incidents/{id}") => {
            let uri = format!("/api/remediation/incidents/{}", b.remediation);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        // Writing to the AI (ADR-0223): B's incident does not exist for A,
        // and nothing reaches its chain.
        ("POST", "/api/remediation/incidents/{id}/messages") => {
            let uri = path.replace("{id}", &b.remediation.to_string());
            let body = json!({ "text": "clean the apt cache" });
            assert_eq!(ctx.status(method, &uri, Some(body)).await, not_found);
            let messages: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM remediation_incident_events
                 WHERE incident_id = $1 AND kind = 'message'",
            )
            .bind(b.remediation)
            .fetch_one(&ctx.pool)
            .await
            .unwrap();
            assert_eq!(messages, 0);
        }
        ("GET", "/api/incidents/{id}") => {
            assert_eq!(
                ctx.status(method, &format!("/api/incidents/{}", b.incident), None)
                    .await,
                not_found
            );
        }
        ("GET", "/api/servers/{id}/sensors")
        | ("GET", "/api/servers/{id}/website-checks")
        | ("GET", "/api/servers/{id}/thresholds/effective")
        | ("GET", "/api/servers/{id}/sensor_configs")
        | ("GET", "/api/servers/{id}/thresholds") => {
            let uri = path.replace("{id}", &b.server.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
        }
        ("GET", "/api/servers/{id}/metrics") => {
            let uri = format!("/api/servers/{}/metrics", b.server);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
            let uri = format!("/api/servers/{}/metrics", a.server);
            assert_eq!(ctx.status(method, &uri, None).await, StatusCode::OK);
            let last = ctx.vm_seen_last();
            assert!(
                last.contains("site=\"site-a\"") && last.contains("extra_label=site=site-a"),
                "{last}"
            );
        }
        // Batched sensor values: B is 404 and never queried; A only with
        // A's matchers and filters.
        ("GET", "/api/servers/{id}/sensor-values") => {
            let before = ctx.vm.seen().len();
            let uri = format!("/api/servers/{}/sensor-values", b.server);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
            assert_eq!(ctx.vm.seen().len(), before);
            let uri = format!("/api/servers/{}/sensor-values", a.server);
            assert_eq!(ctx.status(method, &uri, None).await, StatusCode::OK);
            let last = ctx.vm_seen_last();
            assert!(
                last.contains("site=\"site-a\"") && last.contains("extra_label=site=site-a"),
                "{last}"
            );
        }
        // Log proxy (ADR-0091): B is 404 and never queried; A is queried
        // on A's stream only, in the query and as a stream filter.
        ("GET", "/api/servers/{id}/logs") => {
            let before = ctx.vm.seen().len();
            let uri = format!("/api/servers/{}/logs?level=error&q=x", b.server);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
            assert_eq!(ctx.vm.seen().len(), before, "B's logs were queried");
            let uri = format!("/api/servers/{}/logs?level=error&q=x", a.server);
            assert_eq!(ctx.status(method, &uri, None).await, StatusCode::OK);
            let seen = ctx.vm.seen();
            assert_eq!(seen.len(), before + 2, "{seen:?}");
            for query in &seen[before..] {
                assert!(
                    query.contains("site=\"site-a\"")
                        && query.contains("extra_stream_filters={peer=")
                        && !query.contains("site-b"),
                    "{query}"
                );
            }
        }
        ("GET", "/api/silences") => {
            let body = ctx.call(method, path, None).await.1;
            let mine = [a.silence, a.customer_silence];
            let theirs = [b.silence, b.customer_silence];
            assert!(mine.iter().all(|id| Ctx::mentions(&body, *id)), "{body}");
            assert!(!theirs.iter().any(|id| Ctx::mentions(&body, *id)), "{body}");
            for query in [
                format!("server_id={}", b.server),
                format!("relay_id={}", b.relay),
                format!("site_id={}", b.site),
            ] {
                let uri = format!("{path}?{query}");
                assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
            }
        }
        ("POST", "/api/silences") => {
            let ends_at = Timestamp::now() + SignedDuration::from_hours(1);
            for (scope, id) in [
                ("server", b.server),
                ("relay", b.relay),
                ("site", b.site),
                ("customer", b.customer),
            ] {
                let body = json!({
                    "scope": scope, "target_id": id, "ends_at": ends_at, "reason": "x",
                });
                assert_eq!(
                    ctx.status(method, path, Some(body)).await,
                    not_found,
                    "{scope}"
                );
            }
            let body = json!({"scope": "all", "ends_at": ends_at, "reason": "x"});
            assert_eq!(
                ctx.status(method, path, Some(body)).await,
                StatusCode::FORBIDDEN
            );
            // B's tag does not exist for A, even on A's own customer.
            let body = json!({
                "scope": "customer", "target_id": a.customer, "tag_id": b.tag,
                "ends_at": ends_at, "reason": "x",
            });
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
        }
        // On call (ADR-0081): B's schedules, overrides and people do not
        // exist for A's administrator, and none of them can be put on A's.
        ("GET", "/api/on-call/schedules") => {
            let body = ctx.call(method, path, None).await.1;
            assert!(Ctx::mentions(&body, a.schedule), "{body}");
            for id in [b.schedule, b.member, b.on_call_override] {
                assert!(!Ctx::mentions(&body, id), "{body}");
            }
        }
        ("POST", "/api/on-call/schedules") => {
            let ask = |field: &str, id: Option<Uuid>, member: Uuid| {
                let mut ask = json!({
                    "name": "x", "time_zone": "UTC", "rotation": "daily",
                    "handoff_time": "09:00", "members": [member],
                });
                if let Some(id) = id {
                    ask[field] = json!(id);
                }
                ask
            };
            for ask in [
                ask("customer_id", Some(b.customer), b.member),
                ask("site_id", Some(b.site), b.member),
                ask("customer_id", None, a.member),
            ] {
                assert_eq!(
                    ctx.status(method, path, Some(ask)).await,
                    StatusCode::FORBIDDEN
                );
            }
            let theirs = ask("customer_id", Some(a.customer), b.member);
            assert_eq!(
                ctx.status(method, path, Some(theirs)).await,
                StatusCode::BAD_REQUEST
            );
        }
        ("PUT", "/api/on-call/schedules/{id}")
        | ("DELETE", "/api/on-call/schedules/{id}")
        | ("POST", "/api/on-call/schedules/{id}/overrides") => {
            let body = match (method, path.ends_with("overrides")) {
                ("PUT", _) => Some(json!({
                    "name": "x", "customer_id": b.customer, "time_zone": "UTC",
                    "rotation": "daily", "handoff_time": "09:00", "members": [b.member],
                })),
                (_, true) => Some(json!({
                    "user_id": b.member, "ends_at": Timestamp::now() + SignedDuration::from_hours(1),
                })),
                _ => None,
            };
            let uri = path.replace("{id}", &b.schedule.to_string());
            assert_eq!(ctx.status(method, &uri, body.clone()).await, not_found);
            // B's people cannot cover A's schedule, nor A's be handed to B.
            if method == "POST" {
                let uri = path.replace("{id}", &a.schedule.to_string());
                assert_eq!(
                    ctx.status(method, &uri, body).await,
                    StatusCode::BAD_REQUEST
                );
            } else if method == "PUT" {
                let uri = path.replace("{id}", &a.schedule.to_string());
                assert_eq!(ctx.status(method, &uri, body).await, StatusCode::FORBIDDEN);
            }
        }
        ("DELETE", "/api/on-call/overrides/{id}") => {
            let uri = path.replace("{id}", &b.on_call_override.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        ("GET", "/api/on-call/people") => {
            for query in [
                format!("customer_id={}", b.customer),
                format!("site_id={}", b.site),
                String::new(),
            ] {
                let uri = format!("{path}?{query}");
                assert_eq!(
                    ctx.status(method, &uri, None).await,
                    StatusCode::FORBIDDEN,
                    "{uri}"
                );
            }
            let uri = format!("{path}?site_id={}", a.site);
            let body = ctx.call(method, &uri, None).await.1;
            assert!(
                Ctx::mentions(&body, a.member) && !Ctx::mentions(&body, b.member),
                "{body}"
            );
        }
        // One's own contact: nothing of B's is read or written.
        ("GET", "/api/on-call/contact")
        | ("PUT", "/api/on-call/contact")
        | ("POST", "/api/on-call/contact/test") => {
            let body = (method == "PUT").then(|| json!({ "email": "admin-a@x.example" }));
            let (_, answer) = ctx.call(method, path, body).await;
            assert!(!answer.to_string().contains("member-b"), "{answer}");
            let theirs: String =
                sqlx::query_scalar("SELECT email FROM user_contacts WHERE user_id = $1")
                    .bind(b.member)
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(theirs, "member-b@x.example");
        }
        // Follow-up (ADR-0082): B's follow-up, schedules, people and
        // channels are not A's to see or name, and B's incidents not A's
        // to acknowledge, from the page or with a link.
        ("GET", "/api/follow-up/policies") => {
            let body = ctx.call(method, path, None).await.1;
            assert!(Ctx::mentions(&body, a.follow_up), "{body}");
            for id in [b.follow_up, b.schedule, b.member] {
                assert!(!Ctx::mentions(&body, id), "{body}");
            }
        }
        ("PUT", "/api/follow-up/policies") => {
            let step = |field: &str, id: Uuid| json!([{ "after_minutes": 5, field: [id] }]);
            for place in [
                json!({ "customer_id": b.customer }),
                json!({ "site_id": b.site }),
                json!({}),
            ] {
                let mut ask = place;
                ask["steps"] = json!([{ "after_minutes": 5, "administrators": true }]);
                assert_eq!(
                    ctx.status(method, path, Some(ask)).await,
                    StatusCode::FORBIDDEN
                );
            }
            let channel = ctx.channel(json!(b.customer)).await;
            for (field, id) in [
                ("on_call", b.schedule),
                ("users", b.member),
                ("channels", channel),
            ] {
                let ask = json!({ "customer_id": a.customer, "steps": step(field, id) });
                assert_eq!(
                    ctx.status(method, path, Some(ask)).await,
                    StatusCode::BAD_REQUEST,
                    "{field}"
                );
            }
            let steps: Value =
                sqlx::query_scalar("SELECT steps FROM follow_up_policies WHERE id = $1")
                    .bind(a.follow_up)
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert!(
                Ctx::mentions(&steps, a.schedule) && !Ctx::mentions(&steps, b.member),
                "{steps}"
            );
        }
        ("DELETE", "/api/follow-up/policies/{id}") => {
            let uri = path.replace("{id}", &b.follow_up.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        ("POST", "/api/incidents/acknowledge") => {
            for ids in [json!([b.incident]), json!([a.incident, b.incident])] {
                let body = json!({ "incident_ids": ids });
                assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
            }
            let acknowledged: i64 =
                sqlx::query_scalar("SELECT count(*) FROM incident_acknowledgements")
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(acknowledged, 0);
        }
        ("POST", "/api/incidents/{id}/resolve") => {
            let uri = path.replace("{id}", &b.incident.to_string());
            assert_eq!(ctx.status(method, &uri, Some(json!({}))).await, not_found);
            let state: String = sqlx::query_scalar("SELECT state FROM incidents WHERE id = $1")
                .bind(b.incident)
                .fetch_one(&ctx.pool)
                .await
                .unwrap();
            assert_eq!(state, "open");
        }
        ("POST", "/api/acknowledge-link") | ("POST", "/api/acknowledge-link/use") => {
            // A link is its person's: one of A's administrator over B's
            // incident shows nothing of it and acknowledges nothing.
            let token = "ab".repeat(32);
            sqlx::query(
                "INSERT INTO acknowledge_links (token_hash, user_id, incident_ids, expires_at)
                 SELECT sha256(convert_to($1, 'UTF8')), id, ARRAY[$2::uuid], now() + interval '1 hour'
                 FROM users WHERE username = 'admin-a'
                 ON CONFLICT DO NOTHING",
            )
            .bind(&token)
            .bind(b.incident)
            .execute(&ctx.pool)
            .await
            .unwrap();
            let (status, body) = ctx
                .call(method, path, Some(json!({ "token": token })))
                .await;
            assert!(!Ctx::mentions(&body, b.incident), "{body}");
            let expected = if path.ends_with("use") {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::OK
            };
            assert_eq!(status, expected);
            let (status, _) = ctx
                .call(method, path, Some(json!({ "token": "cd".repeat(32) })))
                .await;
            assert_eq!(status, StatusCode::GONE);
            let acknowledged: i64 =
                sqlx::query_scalar("SELECT count(*) FROM incident_acknowledgements")
                    .fetch_one(&ctx.pool)
                    .await
                    .unwrap();
            assert_eq!(acknowledged, 0);
        }
        // Maintenance windows (ADR-0151): B's do not exist for A, and none
        // can be made on B's site, servers or checks.
        ("GET", "/api/maintenance-windows") => {
            let body = ctx.call(method, path, None).await.1;
            assert!(Ctx::mentions(&body, a.window), "{body}");
            assert!(!Ctx::mentions(&body, b.window), "{body}");
            for query in [
                format!("site_id={}", b.site),
                format!("server_id={}", b.server),
            ] {
                let uri = format!("{path}?{query}");
                assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
            }
        }
        ("POST", "/api/maintenance-windows") => {
            let window = |site: Uuid, servers: Vec<Uuid>| {
                json!({
                    "site_id": site, "server_ids": servers, "repeat": "weekly",
                    "weekdays": ["sunday"], "start_time": "02:00", "duration_minutes": 60,
                    "time_zone": "UTC", "reason": "x",
                })
            };
            let body = Some(window(b.site, vec![]));
            assert_eq!(ctx.status(method, path, body).await, not_found);
            // A's site with B's server: refused, nothing made.
            let body = Some(window(a.site, vec![b.server]));
            assert_eq!(
                ctx.status(method, path, body).await,
                StatusCode::BAD_REQUEST
            );
        }
        ("PUT", "/api/maintenance-windows/{id}") => {
            let body = json!({
                "site_id": a.site, "repeat": "weekly", "weekdays": ["sunday"],
                "start_time": "02:00", "duration_minutes": 60, "time_zone": "UTC", "reason": "x",
            });
            let uri = path.replace("{id}", &b.window.to_string());
            assert_eq!(
                ctx.status(method, &uri, Some(body.clone())).await,
                not_found
            );
            // A's window cannot be moved to B's site.
            let mut moved = body;
            moved["site_id"] = json!(b.site);
            let uri = path.replace("{id}", &a.window.to_string());
            assert_eq!(ctx.status(method, &uri, Some(moved)).await, not_found);
        }
        ("DELETE", "/api/maintenance-windows/{id}") => {
            let uri = path.replace("{id}", &b.window.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        // Lookups and MIBs (ADR-0157): B's are not listed, named or
        // changed, and A cannot make one for B.
        ("GET", "/api/snmp-lookups") | ("GET", "/api/snmp-mibs") => {
            let body = ctx.call(method, path, None).await.1;
            let (mine, theirs) = if path.ends_with("mibs") {
                (a.mib, b.mib)
            } else {
                (a.lookup, b.lookup)
            };
            assert!(Ctx::mentions(&body, mine), "{body}");
            assert!(!Ctx::mentions(&body, theirs), "{body}");
            let uri = format!("{path}?customer_id={}", b.customer);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        ("POST", "/api/snmp-lookups") => {
            let body = json!({"customer_id": b.customer, "name": "Mine", "entries": [{"value": 1, "name": "OK", "state": "ok"}]});
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
        }
        ("GET", "/api/snmp-lookups/{id}")
        | ("DELETE", "/api/snmp-lookups/{id}")
        | ("DELETE", "/api/snmp-mibs/{id}") => {
            let id = if path.contains("mibs") {
                b.mib
            } else {
                b.lookup
            };
            let uri = path.replace("{id}", &id.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        ("PUT", "/api/snmp-lookups/{id}") => {
            let body =
                json!({"name": "Mine", "entries": [{"value": 1, "name": "OK", "state": "ok"}]});
            let uri = path.replace("{id}", &b.lookup.to_string());
            assert_eq!(
                ctx.status(method, &uri, Some(body.clone())).await,
                not_found
            );
            let mut moved = body;
            moved["customer_id"] = json!(b.customer);
            let uri = path.replace("{id}", &a.lookup.to_string());
            assert_eq!(
                ctx.status(method, &uri, Some(moved)).await,
                StatusCode::BAD_REQUEST
            );
        }
        ("POST", "/api/snmp-mibs") => {
            let body = json!({"customer_id": b.customer, "files": [{"name": "x.mib", "text": "X DEFINITIONS ::= BEGIN END"}]});
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
        }
        ("GET", "/api/snmp-objects") => {
            let body = ctx.call(method, &format!("{path}?q=obj"), None).await.1;
            assert!(body.to_string().contains(a.object), "{body}");
            assert!(!body.to_string().contains(b.object), "{body}");
            let uri = format!("{path}?oids={},{}", a.object_oid, b.object_oid);
            let body = ctx.call(method, &uri, None).await.1;
            assert!(body.to_string().contains(a.object), "{body}");
            assert!(!body.to_string().contains(b.object), "{body}");
            let uri = format!("{path}?q=obj&customer_id={}", b.customer);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        // Business services (ADR-0155): B's are not listed, and A cannot
        // make one of B's customer or with B's server.
        ("GET", "/api/business-services") => {
            let body = ctx.call(method, path, None).await.1;
            assert!(Ctx::mentions(&body, a.business_service), "{body}");
            assert!(!Ctx::mentions(&body, b.business_service), "{body}");
            let uri = format!("{path}?customer_id={}", b.customer);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        ("POST", "/api/business-services") => {
            let service = |customer: Uuid, server: Uuid| json!({"customer_id": customer, "name": "Web", "members": [{"server_id": server}]});
            let body = Some(service(b.customer, b.server));
            assert_eq!(ctx.status(method, path, body).await, not_found);
            let body = Some(service(a.customer, b.server));
            assert_eq!(
                ctx.status(method, path, body).await,
                StatusCode::BAD_REQUEST
            );
        }
        ("PUT", "/api/business-services/{id}") => {
            let body = json!({"name": "Web", "members": [{"server_id": a.server}]});
            let uri = path.replace("{id}", &b.business_service.to_string());
            assert_eq!(
                ctx.status(method, &uri, Some(body.clone())).await,
                not_found
            );
            // A's service cannot take B's server, nor move to B.
            let uri = path.replace("{id}", &a.business_service.to_string());
            let mut taking = body.clone();
            taking["members"] = json!([{"server_id": b.server}]);
            assert_eq!(
                ctx.status(method, &uri, Some(taking)).await,
                StatusCode::BAD_REQUEST
            );
            let mut moved = body;
            moved["customer_id"] = json!(b.customer);
            assert_eq!(ctx.status(method, &uri, Some(moved)).await, not_found);
        }
        // Availability (ADR-0155): B's servers and services never appear,
        // and B's report does not exist for A.
        ("GET", "/api/availability") => {
            let body = ctx.call(method, path, None).await.1;
            assert!(Ctx::mentions(&body, a.server), "{body}");
            assert!(!Ctx::mentions(&body, b.server), "{body}");
            assert!(!Ctx::mentions(&body, b.business_service), "{body}");
            for query in [
                format!("customer_id={}", b.customer),
                format!("tag_id={}", b.tag),
                format!("customer_id={}&tag_id={}", a.customer, b.tag),
            ] {
                let uri = format!("{path}?{query}");
                assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
            }
        }
        ("GET", "/api/availability/report") => {
            for query in [
                format!("customer_id={}", b.customer),
                format!("tag_id={}", b.tag),
            ] {
                let uri = format!("{path}?format=csv&{query}");
                assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
            }
        }
        ("GET", "/api/availability/uptime") => {
            let body = ctx.call(method, path, None).await.1;
            assert!(Ctx::mentions(&body, a.server), "{body}");
            assert!(!Ctx::mentions(&body, b.server), "{body}");
            assert!(!Ctx::mentions(&body, b.business_service), "{body}");
            for query in [
                format!("customer_id={}", b.customer),
                format!("tag_id={}", b.tag),
            ] {
                let uri = format!("{path}?{query}");
                assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
            }
        }
        // Report schedules (ADR-0155): B's are not listed and do not exist
        // for A, and A cannot send its report through B's channel nor make
        // one of B's customer.
        ("GET", "/api/report-schedules") => {
            let body = ctx.call(method, path, None).await.1;
            assert!(Ctx::mentions(&body, a.report_schedule), "{body}");
            assert!(!Ctx::mentions(&body, b.report_schedule), "{body}");
        }
        ("POST", "/api/report-schedules") => {
            let schedule = |customer: Uuid, channel: Uuid| json!({"customer_id": customer, "time_zone": "UTC", "channel_id": channel});
            let body = Some(schedule(b.customer, b.report_channel));
            assert_eq!(ctx.status(method, path, body).await, not_found);
            let body = Some(schedule(a.customer, b.report_channel));
            assert_eq!(
                ctx.status(method, path, body).await,
                StatusCode::BAD_REQUEST
            );
            // B's tag does not exist for A.
            let mut body = schedule(a.customer, a.report_channel);
            body["tag_id"] = json!(b.tag);
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
        }
        ("PUT", "/api/report-schedules/{id}") => {
            let body = json!({"customer_id": a.customer, "time_zone": "UTC",
                              "channel_id": a.report_channel});
            let uri = path.replace("{id}", &b.report_schedule.to_string());
            assert_eq!(
                ctx.status(method, &uri, Some(body.clone())).await,
                not_found
            );
            let uri = path.replace("{id}", &a.report_schedule.to_string());
            let mut moved = body;
            moved["customer_id"] = json!(b.customer);
            assert_eq!(ctx.status(method, &uri, Some(moved)).await, not_found);
        }
        ("DELETE", "/api/report-schedules/{id}") | ("POST", "/api/report-schedules/{id}/send") => {
            let uri = path.replace("{id}", &b.report_schedule.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        // Tags (ADR-0240): B's are not listed, seen, changed, removed or
        // put on A's servers, and A's rules never match B's servers.
        ("GET", "/api/tags") => {
            let body = ctx.call(method, path, None).await.1;
            assert!(Ctx::mentions(&body, a.tag), "{body}");
            assert!(!Ctx::mentions(&body, b.tag), "{body}");
            let uri = format!("{path}?customer_id={}", b.customer);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        ("POST", "/api/tags") => {
            let body = Some(json!({"customer_id": b.customer, "name": "db"}));
            assert_eq!(ctx.status(method, path, body).await, not_found);
            let body = Some(json!({"customer_id": a.customer, "name": "db",
                                   "rules": [{"site_id": b.site}]}));
            assert_eq!(
                ctx.status(method, path, body).await,
                StatusCode::BAD_REQUEST
            );
            let body = Some(json!({"name": "everywhere"}));
            assert_eq!(ctx.status(method, path, body).await, StatusCode::FORBIDDEN);
        }
        ("GET", "/api/tags/{id}") | ("DELETE", "/api/tags/{id}") => {
            let uri = path.replace("{id}", &b.tag.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        ("PUT", "/api/tags/{id}") => {
            let body = json!({"name": "web"});
            let uri = path.replace("{id}", &b.tag.to_string());
            assert_eq!(
                ctx.status(method, &uri, Some(body.clone())).await,
                not_found
            );
            let uri = path.replace("{id}", &a.tag.to_string());
            let mut moved = body.clone();
            moved["customer_id"] = json!(b.customer);
            assert_eq!(
                ctx.status(method, &uri, Some(moved)).await,
                StatusCode::BAD_REQUEST
            );
            let mut reaching = body;
            reaching["rules"] = json!([{"site_id": b.site}]);
            assert_eq!(
                ctx.status(method, &uri, Some(reaching)).await,
                StatusCode::BAD_REQUEST
            );
        }
        ("POST", "/api/tags/preview") => {
            let body = Some(json!({"customer_id": b.customer, "rules": [{"hostname": "*"}]}));
            assert_eq!(ctx.status(method, path, body).await, not_found);
            let body = Some(json!({"customer_id": a.customer, "rules": [{"hostname": "*"}]}));
            let (status, body) = ctx.call(method, path, body).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(Ctx::mentions(&body, a.server), "{body}");
            assert!(!Ctx::mentions(&body, b.server), "{body}");
        }
        ("GET", "/api/tags/{id}/sensor_configs")
        | ("GET", "/api/tags/{id}/thresholds")
        | ("GET", "/api/tags/{id}/sensors")
        | ("GET", "/api/tags/{id}/thresholds/effective")
        | ("POST", "/api/tags/{id}/sensor_configs")
        | ("POST", "/api/tags/{id}/thresholds") => {
            let body = match (method, path.ends_with("sensor_configs")) {
                ("GET", _) => None,
                (_, true) => Some(sensor_body()),
                (_, false) => Some(threshold_body()),
            };
            let uri = path.replace("{id}", &b.tag.to_string());
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
        }
        ("PUT", "/api/servers/{id}/tags") => {
            let uri = path.replace("{id}", &b.server.to_string());
            let body = json!({"tag_ids": [b.tag]});
            assert_eq!(
                ctx.status(method, &uri, Some(body.clone())).await,
                not_found
            );
            let uri = path.replace("{id}", &a.server.to_string());
            assert_eq!(
                ctx.status(method, &uri, Some(body)).await,
                StatusCode::BAD_REQUEST
            );
        }
        ("DELETE", "/api/business-services/{id}") => {
            let uri = path.replace("{id}", &b.business_service.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        ("GET", "/api/dependencies") => {
            let body = ctx.call(method, path, None).await.1;
            assert!(Ctx::mentions(&body, a.dependency), "{body}");
            assert!(!Ctx::mentions(&body, b.dependency), "{body}");
            assert!(!Ctx::mentions(&body, b.server), "{body}");
            for query in [
                format!("server_id={}", b.server),
                format!("relay_id={}", b.relay),
            ] {
                let uri = format!("{path}?{query}");
                assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
            }
        }
        ("POST", "/api/dependencies") => {
            // B's parent, or B's child, as if they did not exist.
            let body =
                json!({"parent": {"server_id": b.server}, "children": [{"server_id": a.server}]});
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
            let body =
                json!({"parent": {"relay_id": a.relay}, "children": [{"server_id": b.server}]});
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
            let body =
                json!({"parent": {"relay_id": b.relay}, "children": [{"server_id": a.server}]});
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
        }
        ("DELETE", "/api/dependencies/{id}") => {
            let uri = path.replace("{id}", &b.dependency.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
        }
        ("GET", "/api/servers/{id}/dependencies") => {
            let uri = path.replace("{id}", &b.server.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
            let uri = path.replace("{id}", &a.server.to_string());
            let body = ctx.call(method, &uri, None).await.1;
            assert!(Ctx::mentions(&body, a.dependency), "{body}");
            assert!(!Ctx::mentions(&body, b.server), "{body}");
        }
        ("GET", "/api/relays/{id}/dependencies") => {
            let uri = path.replace("{id}", &b.relay.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
            let uri = path.replace("{id}", &a.relay.to_string());
            let body = ctx.call(method, &uri, None).await.1;
            assert!(Ctx::mentions(&body, a.server), "{body}");
            assert!(!Ctx::mentions(&body, b.server), "{body}");
        }
        ("POST", "/api/silences/{id}/end") => {
            for id in [b.silence, b.customer_silence] {
                let uri = path.replace("{id}", &id.to_string());
                assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
            }
        }
        ("PUT", "/api/sites/{id}/agent-auto-update") => {
            let uri = path.replace("{id}", &b.site.to_string());
            let body = Some(json!({ "enabled": true }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
        }
        ("PUT", "/api/sites/{id}/check-interval") => {
            let uri = path.replace("{id}", &b.site.to_string());
            let body = Some(json!({ "interval_ms": 3_600_000 }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
        }
        ("PUT", "/api/sites/{id}/offline-alerts")
        | ("PUT", "/api/servers/{id}/offline-alerts")
        | ("PUT", "/api/relays/{id}/offline-alerts") => {
            let id = match path.split('/').nth(2) {
                Some("sites") => b.site,
                Some("servers") => b.server,
                _ => b.relay,
            };
            let uri = path.replace("{id}", &id.to_string());
            let body = Some(json!({ "enabled": false }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
        }
        // Devices and probes (ADR-0148): another customer's site and
        // servers are not found.
        ("GET", "/api/sites/{id}/probes") | ("GET", "/api/sites/{id}/networks") => {
            let uri = path.replace("{id}", &b.site.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
        }
        ("POST", "/api/devices") => {
            let body = json!({ "site_id": b.site, "name": "printer", "address": "192.0.2.9" });
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
        }
        // Templates are the same for everyone (ADR-0149).
        ("GET", "/api/devices/templates") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(!Ctx::mentions(&body, b.customer) && !Ctx::mentions(&body, b.site));
        }
        ("POST", "/api/devices/detect") => {
            let body = json!({ "site_id": b.site, "address": "192.0.2.9",
                               "snmp": { "version": "v2c", "community": "c" } });
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
        }
        ("GET", "/api/devices/{id}/snmp")
        | ("PUT", "/api/devices/{id}/snmp")
        | ("DELETE", "/api/devices/{id}/snmp") => {
            let uri = path.replace("{id}", &b.server.to_string());
            let body = Some(json!({ "version": "v2c", "community": "c" }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
        }
        // Traffic flows (ADR-0184): B's device does not exist for A.
        ("GET", "/api/devices/{id}/flow-exporter")
        | ("PUT", "/api/devices/{id}/flow-exporter")
        | ("DELETE", "/api/devices/{id}/flow-exporter")
        | ("GET", "/api/devices/{id}/flows") => {
            let uri = path.replace("{id}", &b.server.to_string());
            let body = Some(json!({}));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
        }
        // Custom SNMP checks (ADR-0157): B's device does not exist for A.
        ("GET", "/api/devices/{id}/snmp-checks")
        | ("POST", "/api/devices/{id}/snmp-checks")
        | ("PUT", "/api/devices/{id}/snmp-checks/{name}")
        | ("DELETE", "/api/devices/{id}/snmp-checks/{name}")
        | ("POST", "/api/devices/{id}/snmp/test")
        | ("POST", "/api/devices/{id}/snmp/read") => {
            let uri = path
                .replace("{id}", &b.server.to_string())
                .replace("{name}", "snmp_x");
            let check = json!({"name": "snmp_x", "channels": [{"oid": "1.3.6.1.2.1.1.3.0", "name": "Uptime"}]});
            let body = if path.ends_with("/read") {
                json!({"oids": ["1.3.6.1.2.1.1.3.0"]})
            } else {
                check
            };
            assert_eq!(
                ctx.status(method, &uri, Some(body)).await,
                not_found,
                "{uri}"
            );
        }
        // The inventory (ADR-0187): another customer's servers are not
        // searched, and their warranty cannot be set.
        ("GET", "/api/inventory") => {
            for server in [a.server, b.server] {
                sqlx::query(
                    "INSERT INTO server_inventory_items (server_id, kind, key, fields)
                     VALUES ($1, 'disk', 'sda', '{\"model\": \"TENANCY DISK\"}')
                     ON CONFLICT DO NOTHING",
                )
                .bind(server)
                .execute(&ctx.pool)
                .await
                .unwrap();
            }
            let (status, body) = ctx
                .call(method, &format!("{path}?kind=disk&q=tenancy"), None)
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(
                Ctx::mentions(&body, a.server) && !Ctx::mentions(&body, b.server),
                "{body}"
            );
            let uri = format!("{path}?kind=disk&server_id={}", b.server);
            let (status, body) = ctx.call(method, &uri, None).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["hits"], json!([]));
        }
        ("PUT", "/api/servers/{id}/warranty") => {
            let uri = path.replace("{id}", &b.server.to_string());
            let body = Some(json!({ "ends_on": "2030-01-01", "note": null }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
        }
        // Network scans (ADR-0154): another customer's scans are not
        // listed nor found, and none can be made in its site.
        ("GET", "/api/network-scans") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(!Ctx::mentions(&body, b.scan) && !Ctx::mentions(&body, b.site));
            assert!(Ctx::mentions(&body, a.scan));
            let uri = format!("{path}?site_id={}", b.site);
            let (status, body) = ctx.call(method, &uri, None).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["scans"], json!([]));
        }
        ("POST", "/api/network-scans") => {
            let body = json!({ "site_id": b.site, "name": "x", "targets": ["192.0.2.1"] });
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
        }
        ("POST", "/api/network-scans/preview") => {
            let body = json!({ "site_id": b.site, "targets": ["192.0.2.1"] });
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
        }
        ("GET", "/api/network-scans/{id}")
        | ("PUT", "/api/network-scans/{id}")
        | ("DELETE", "/api/network-scans/{id}")
        | ("POST", "/api/network-scans/{id}/run")
        | ("GET", "/api/network-scans/{id}/runs")
        | ("GET", "/api/network-scans/{id}/results")
        | ("POST", "/api/network-scans/{id}/add")
        | ("POST", "/api/network-scans/{id}/dismiss")
        | ("POST", "/api/network-scans/{id}/restore") => {
            let uri = path.replace("{id}", &b.scan.to_string());
            let body = match path.rsplit('/').next() {
                Some("add") => Some(json!({ "all": true })),
                Some("dismiss" | "restore") => Some(json!({ "address": "192.0.2.1" })),
                _ if method == "PUT" => Some(json!({ "name": "x", "targets": ["192.0.2.1"] })),
                _ => None,
            };
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
        }
        // VMware and Hyper-V (ADR-0156): another customer's device, server,
        // site and virtual machines are not found, and a virtual machine is
        // never tied to another customer's server.
        ("GET", "/api/devices/{id}/vmware")
        | ("PUT", "/api/devices/{id}/vmware")
        | ("DELETE", "/api/devices/{id}/vmware")
        | ("GET", "/api/servers/{id}/virtualization")
        | ("POST", "/api/servers/{id}/hyperv") => {
            let uri = path.replace("{id}", &b.server.to_string());
            let body = Some(json!({ "user": "u", "password": "p" }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
        }
        // Cloud accounts (ADR-0183): the same.
        ("GET", "/api/devices/{id}/cloud")
        | ("PUT", "/api/devices/{id}/cloud")
        | ("DELETE", "/api/devices/{id}/cloud") => {
            let uri = path.replace("{id}", &b.server.to_string());
            let body = Some(json!({ "regions": ["eu-west-3"] }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
        }
        ("POST", "/api/devices/cloud/test") => {
            let body = json!({ "site_id": b.site, "cloud": {} });
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
        }
        ("POST", "/api/devices/vmware/test") => {
            let body = json!({ "site_id": b.site, "address": "192.0.2.9", "vmware": {} });
            assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
        }
        ("PUT", "/api/virtual-objects/{id}/server")
        | ("POST", "/api/virtual-objects/{id}/install-agent") => {
            let theirs: uuid::Uuid = sqlx::query_scalar(
                "INSERT INTO virtual_objects (source_id, kind, instance) VALUES ($1, 'vm', 'theirs')
                 ON CONFLICT (source_id, kind, instance) DO UPDATE SET key = '' RETURNING id",
            )
            .bind(b.server)
            .fetch_one(&ctx.pool)
            .await
            .unwrap();
            let uri = path.replace("{id}", &theirs.to_string());
            assert_eq!(
                ctx.status(method, &uri, Some(json!({ "server_id": null })))
                    .await,
                not_found,
                "{uri}"
            );
            if method == "PUT" {
                let ours: uuid::Uuid = sqlx::query_scalar(
                    "INSERT INTO virtual_objects (source_id, kind, instance) VALUES ($1, 'vm', 'ours')
                     ON CONFLICT (source_id, kind, instance) DO UPDATE SET key = '' RETURNING id",
                )
                .bind(a.server)
                .fetch_one(&ctx.pool)
                .await
                .unwrap();
                let uri = path.replace("{id}", &ours.to_string());
                let body = Some(json!({ "server_id": b.server }));
                assert_eq!(
                    ctx.status(method, &uri, body).await,
                    StatusCode::BAD_REQUEST,
                    "{uri}"
                );
            }
        }
        ("PUT", "/api/devices/{id}") => {
            let uri = path.replace("{id}", &b.server.to_string());
            let body = Some(json!({ "address": "192.0.2.9" }));
            assert_eq!(ctx.status(method, &uri, body).await, not_found, "{uri}");
        }
        ("GET", "/api/sites/{id}/sensor_configs")
        | ("GET", "/api/sites/{id}/thresholds")
        | ("GET", "/api/sites/{id}/sensors")
        | ("GET", "/api/sites/{id}/thresholds/effective") => {
            let uri = path.replace("{id}", &b.site.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found, "{uri}");
        }
        ("POST", "/api/servers/{id}/jmx/test") => {
            let uri = path.replace("{id}", &b.server.to_string());
            let body = json!({ "probe": "central", "host": "192.0.2.9" });
            assert_eq!(ctx.status(method, &uri, Some(body)).await, not_found);
        }
        ("POST", "/api/servers/{id}/sensor_configs")
        | ("POST", "/api/sites/{id}/sensor_configs") => {
            for id in [b.server, b.site] {
                let uri = path.replace("{id}", &id.to_string());
                assert_eq!(
                    ctx.status(method, &uri, Some(sensor_body())).await,
                    not_found,
                    "{uri}"
                );
            }
        }
        // Previews (ADR-0153): B is 404 and never queried; A only with A's
        // matchers and filters.
        ("POST", "/api/servers/{id}/thresholds/preview")
        | ("POST", "/api/sites/{id}/thresholds/preview") => {
            let body = || Some(json!({ "rule": threshold_body(), "days": 1 }));
            let server = path.starts_with("/api/servers");
            let (theirs, ours) = if server {
                (b.server, a.server)
            } else {
                (b.site, a.site)
            };
            let before = ctx.vm.seen().len();
            let uri = path.replace("{id}", &theirs.to_string());
            assert_eq!(ctx.status(method, &uri, body()).await, not_found, "{uri}");
            assert_eq!(ctx.vm.seen().len(), before, "{uri} queried the store");
            let uri = path.replace("{id}", &ours.to_string());
            assert_eq!(
                ctx.status(method, &uri, body()).await,
                StatusCode::OK,
                "{uri}"
            );
            let last = ctx.vm_seen_last();
            assert!(
                !server
                    || (last.contains("site=\"site-a\"")
                        && last.contains("extra_label=site=site-a")),
                "{last}"
            );
        }
        ("POST", "/api/servers/{id}/thresholds") | ("POST", "/api/sites/{id}/thresholds") => {
            for id in [b.server, b.site] {
                let uri = path.replace("{id}", &id.to_string());
                assert_eq!(
                    ctx.status(method, &uri, Some(threshold_body())).await,
                    not_found,
                    "{uri}"
                );
            }
        }
        ("PUT", "/api/sensor_configs/{id}") | ("DELETE", "/api/sensor_configs/{id}") => {
            for id in [b.site_sensor, b.server_sensor, b.tag_sensor] {
                let uri = format!("/api/sensor_configs/{id}");
                assert_eq!(
                    ctx.status(method, &uri, Some(sensor_body())).await,
                    not_found,
                    "{uri}"
                );
            }
        }
        ("PUT", "/api/thresholds/{id}") | ("DELETE", "/api/thresholds/{id}") => {
            for id in [b.site_threshold, b.server_threshold, b.tag_threshold] {
                let uri = format!("/api/thresholds/{id}");
                assert_eq!(
                    ctx.status(method, &uri, Some(threshold_body())).await,
                    not_found,
                    "{uri}"
                );
            }
        }
        // Metric proxy: B is 404 and never queried; A is queried with A's
        // site only.
        ("GET", "/api/metrics/query") | ("GET", "/api/metrics/query_range") => {
            let uri = format!("{path}?server_id={}&{metric}", b.server);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
            let uri = format!("{path}?server_id={}&{metric}&agg=sum", a.server);
            assert_eq!(ctx.status(method, &uri, None).await, StatusCode::OK);
            let last = ctx.vm_seen_last();
            assert!(
                last.contains("site=\"site-a\"") && last.contains("extra_label=site=site-a"),
                "{last}"
            );
        }
        // Dashboards (ADR-0095): B's are invisible, cannot be written, and
        // panels naming B's servers, site or customer are refused on save
        // and show nothing on display.
        ("GET", "/api/dashboards") => {
            let (status, body) = ctx.call(method, path, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(
                Ctx::mentions(&body, a.site_dashboard)
                    && Ctx::mentions(&body, a.customer_dashboard)
                    && !Ctx::mentions(&body, b.site_dashboard)
                    && !Ctx::mentions(&body, b.customer_dashboard),
                "{body}"
            );
        }
        ("POST", "/api/dashboards") => {
            for sharing in [
                json!({ "kind": "site", "id": b.site }),
                json!({ "kind": "customer", "id": b.customer }),
            ] {
                let body = dashboard_body(sharing.clone(), json!({ "kind": "all" }));
                assert_eq!(
                    ctx.status(method, path, Some(body)).await,
                    not_found,
                    "{sharing}"
                );
            }
            for servers in [
                json!({ "kind": "list", "ids": [b.server] }),
                json!({ "kind": "list", "ids": [a.server, b.server] }),
                json!({ "kind": "site", "id": b.site }),
                json!({ "kind": "customer", "id": b.customer }),
                json!({ "kind": "tag", "id": b.tag }),
            ] {
                for sharing in [
                    json!({ "kind": "personal" }),
                    json!({ "kind": "customer", "id": a.customer }),
                ] {
                    let body = dashboard_body(sharing, servers.clone());
                    let (status, body) = ctx.call(method, path, Some(body)).await;
                    assert_eq!(status, StatusCode::BAD_REQUEST, "{servers}");
                    assert!(!Ctx::mentions(&body, b.server), "{body}");
                }
            }
        }
        ("GET", "/api/dashboards/{id}")
        | ("PUT", "/api/dashboards/{id}")
        | ("DELETE", "/api/dashboards/{id}") => {
            for id in [b.site_dashboard, b.customer_dashboard] {
                let uri = path.replace("{id}", &id.to_string());
                let mut body =
                    dashboard_body(json!({ "kind": "personal" }), json!({ "kind": "all" }));
                body["revision"] = json!(1);
                assert_eq!(
                    ctx.status(method, &uri, Some(body)).await,
                    not_found,
                    "{uri}"
                );
            }
            // A's own may not be moved to B or point at B.
            if method == "PUT" {
                let uri = path.replace("{id}", &a.customer_dashboard.to_string());
                let mut body = dashboard_body(
                    json!({ "kind": "site", "id": b.site }),
                    json!({ "kind": "all" }),
                );
                body["revision"] = json!(1);
                assert_eq!(ctx.status(method, &uri, Some(body)).await, not_found);
                let mut body = dashboard_body(
                    json!({ "kind": "customer", "id": a.customer }),
                    json!({ "kind": "list", "ids": [b.server] }),
                );
                body["revision"] = json!(1);
                assert_eq!(
                    ctx.status(method, &uri, Some(body)).await,
                    StatusCode::BAD_REQUEST
                );
            }
        }
        ("POST", "/api/dashboard-data") => {
            let panels = |servers: Value| {
                json!([
                    { "id": "c", "title": "CPU", "kind": "chart", "metric": "monitorflow_cpu_usage_ratio",
                      "combine": "each", "servers": servers },
                    { "id": "f", "title": "CPU", "kind": "figure", "metric": "monitorflow_cpu_usage_ratio",
                      "combine": "max", "servers": servers },
                    { "id": "t", "title": "Disks", "kind": "top", "metric": "monitorflow_disk_used_ratio",
                      "order": "highest", "count": 5, "servers": servers },
                    { "id": "a", "title": "Alerts", "kind": "alerts", "count": 5, "servers": servers }
                ])
            };
            let request = |within: Value, servers: Value| json!({ "range": "6h", "within": within, "panels": panels(servers) });
            // A hand-edited dashboard naming B shows nothing of B, however
            // it is shared.
            for (within, servers) in [
                (
                    json!({ "kind": "all" }),
                    json!({ "kind": "list", "ids": [b.server] }),
                ),
                (
                    json!({ "kind": "all" }),
                    json!({ "kind": "site", "id": b.site }),
                ),
                (
                    json!({ "kind": "all" }),
                    json!({ "kind": "customer", "id": b.customer }),
                ),
                (
                    json!({ "kind": "all" }),
                    json!({ "kind": "tag", "id": b.tag }),
                ),
                (
                    json!({ "kind": "customer", "id": b.customer }),
                    json!({ "kind": "all" }),
                ),
                (
                    json!({ "kind": "site", "id": b.site }),
                    json!({ "kind": "all" }),
                ),
            ] {
                let (status, body) = ctx
                    .call(method, path, Some(request(within, servers.clone())))
                    .await;
                assert_eq!(status, StatusCode::OK, "{body}");
                for panel in body["panels"].as_array().unwrap() {
                    assert_eq!(panel["servers"], 0, "{servers}: {panel}");
                }
                assert!(
                    !Ctx::mentions(&body, b.server) && !Ctx::mentions(&body, b.incident),
                    "{body}"
                );
            }
            // A's own servers are queried with A's site only.
            let (status, body) = ctx
                .call(
                    method,
                    path,
                    Some(request(json!({ "kind": "all" }), json!({ "kind": "all" }))),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(
                body["panels"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|p| p["servers"] == 1),
                "{body}"
            );
            assert!(Ctx::mentions(&body, a.incident), "{body}");
            let last = ctx.vm_seen_last();
            assert!(
                last.contains("site=~\"site-a\"")
                    && last.contains("extra_filters[]={site=~\"site-a\"}"),
                "{last}"
            );
        }
        // Display links (ADR-0099): B's dashboards cannot be linked or
        // their links listed or turned off, and a link of A's naming B's
        // dashboard by hand shows nothing.
        ("GET", "/api/dashboards/{id}/display-links") => {
            for id in [b.site_dashboard, b.customer_dashboard] {
                let uri = path.replace("{id}", &id.to_string());
                assert_eq!(ctx.status(method, &uri, None).await, not_found);
            }
        }
        ("POST", "/api/display-links") => {
            for ids in [
                json!([b.customer_dashboard]),
                json!([a.customer_dashboard, b.site_dashboard]),
            ] {
                let body = json!({ "name": "TV", "dashboard_ids": ids,
                                   "seconds_per_page": 30, "expires": "1y" });
                assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
            }
        }
        ("DELETE", "/api/display-links/{id}") => {
            let link: Uuid = sqlx::query_scalar(
                "WITH u AS (INSERT INTO users (username) VALUES ('maker-b') RETURNING id),
                      l AS (INSERT INTO display_links (token_hash, name, created_by, seconds_per_page)
                            SELECT sha256('b'), 'B', id, 30 FROM u RETURNING id)
                 INSERT INTO display_link_dashboards (link_id, position, dashboard_id)
                 SELECT id, 0, $1 FROM l RETURNING link_id",
            )
            .bind(b.customer_dashboard)
            .fetch_one(&ctx.pool)
            .await
            .unwrap();
            let uri = path.replace("{id}", &link.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
            sqlx::query("DELETE FROM display_links WHERE id = $1")
                .bind(link)
                .execute(&ctx.pool)
                .await
                .unwrap();
        }
        // Network maps (ADR-0185): B's are neither listed, read, drawn,
        // changed nor asked for neighbours, and none is made for B.
        ("GET", "/api/maps") => {
            let body = ctx.call(method, path, None).await.1;
            assert!(Ctx::mentions(&body, a.map), "{body}");
            assert!(!Ctx::mentions(&body, b.map), "{body}");
            for query in [
                format!("site_id={}", b.site),
                format!("customer_id={}", b.customer),
            ] {
                let (status, body) = ctx.call(method, &format!("{path}?{query}"), None).await;
                assert!(
                    status == not_found || !Ctx::mentions(&body, b.map),
                    "{query}: {body}"
                );
            }
        }
        ("POST", "/api/maps") => {
            for place in [
                json!({"kind": "site", "id": b.site}),
                json!({"kind": "customer", "id": b.customer}),
            ] {
                let body = json!({"name": "Theirs", "place": place});
                assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
            }
            // B's server as the interface of a link on A's map.
            let body = json!({"name": "Mine", "place": {"kind": "site", "id": a.site},
                "document": {"version": 1, "links": [{"id": "l", "from": format!("server:{}", a.server),
                    "to": format!("server:{}", b.server),
                    "interface": {"server_id": b.server, "instance": "eth0"}}]}});
            assert_eq!(
                ctx.status(method, path, Some(body)).await,
                StatusCode::BAD_REQUEST
            );
        }
        ("GET", "/api/maps/{id}")
        | ("PUT", "/api/maps/{id}")
        | ("DELETE", "/api/maps/{id}")
        | ("GET", "/api/maps/{id}/background")
        | ("PUT", "/api/maps/{id}/background")
        | ("DELETE", "/api/maps/{id}/background")
        | ("POST", "/api/maps/{id}/neighbors") => {
            let uri = path.replace("{id}", &b.map.to_string());
            let body = json!({"name": "Mine now", "place": {"kind": "site", "id": a.site},
                              "revision": 1});
            let body = match (method, path.ends_with("background")) {
                ("PUT", true) => json!({"image": "iVBORw0KGgo="}),
                ("PUT", false) => body,
                _ => Value::Null,
            };
            let body = (!body.is_null()).then_some(body);
            assert_eq!(
                ctx.status(method, &uri, body).await,
                not_found,
                "{method} {uri}"
            );
        }
        ("GET", "/api/maps/{id}/live") => {
            let uri = path.replace("{id}", &b.map.to_string());
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
            let uri = path.replace("{id}", &a.map.to_string());
            let (status, body) = ctx.call(method, &uri, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(Ctx::mentions(&body, a.server), "{body}");
            assert!(
                !Ctx::mentions(&body, b.server) && !Ctx::mentions(&body, b.relay),
                "{body}"
            );
        }
        ("POST", "/api/display/map-background") => {
            // A user's session is not a screen's.
            let body = json!({ "dashboard_id": b.site_dashboard, "map_id": b.map });
            assert_eq!(
                ctx.status(method, path, Some(body)).await,
                StatusCode::UNAUTHORIZED
            );
        }
        ("POST", "/api/display/start")
        | ("GET", "/api/display")
        | ("POST", "/api/display/data") => {
            let token = "cd".repeat(32);
            sqlx::query(
                "WITH l AS (INSERT INTO display_links (token_hash, name, created_by, seconds_per_page)
                            SELECT sha256(convert_to($1, 'UTF8')), 'A', id, 30
                            FROM users WHERE username = 'admin-a'
                            ON CONFLICT DO NOTHING RETURNING id)
                 INSERT INTO display_link_dashboards (link_id, position, dashboard_id)
                 SELECT id, 0, $2 FROM l",
            )
            .bind(&token)
            .bind(b.customer_dashboard)
            .execute(&ctx.pool)
            .await
            .unwrap();
            let start = json!({ "token": token });
            let (status, body) = ctx
                .send("POST", "/api/display/start", None, Some(start))
                .await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert!(!Ctx::mentions(&body, b.customer_dashboard), "{body}");
            // A user's session is not a screen's.
            let data = json!({ "dashboard_id": b.customer_dashboard });
            assert_eq!(
                ctx.status("POST", "/api/display/data", Some(data)).await,
                StatusCode::UNAUTHORIZED
            );
            assert_eq!(
                ctx.status("GET", "/api/display", None).await,
                StatusCode::UNAUTHORIZED
            );
        }
        // API keys (ADR-0101): B's keys are neither listed nor turned
        // off, and none is made for B's customer or site.
        ("GET", "/api/api-keys") | ("DELETE", "/api/api-keys/{id}") => {
            let key: Uuid = sqlx::query_scalar(
                "INSERT INTO api_keys (token_hash, prefix, name, role, customer_id, created_by)
                 SELECT sha256(convert_to($1, 'UTF8')), 'abcdefgh', 'B', 'viewer', $2, id
                 FROM users WHERE username = 'admin-a' RETURNING id",
            )
            .bind(format!("{method}{path}"))
            .bind(b.customer)
            .fetch_one(&ctx.pool)
            .await
            .unwrap();
            if method == "GET" {
                let (status, body) = ctx.call(method, path, None).await;
                assert_eq!(status, StatusCode::OK);
                assert!(
                    !Ctx::mentions(&body, key) && !Ctx::mentions(&body, b.customer),
                    "{body}"
                );
            } else {
                let uri = path.replace("{id}", &key.to_string());
                assert_eq!(ctx.status(method, &uri, None).await, not_found);
            }
            sqlx::query("DELETE FROM api_keys WHERE id = $1")
                .bind(key)
                .execute(&ctx.pool)
                .await
                .unwrap();
        }
        ("POST", "/api/api-keys") => {
            for reach in [
                json!({ "customer_id": b.customer }),
                json!({ "site_id": b.site }),
            ] {
                let mut body = json!({ "name": "K" });
                body.as_object_mut()
                    .unwrap()
                    .extend(reach.as_object().unwrap().clone());
                assert_eq!(ctx.status(method, path, Some(body)).await, not_found);
            }
        }
        // What tickets the PSA connection opens: global administrators.
        ("GET", "/api/psa/ticket-types")
        | ("GET", "/api/psa/categories")
        | ("GET", "/api/psa/statuses")
        | ("PUT", "/api/psa/ticket-settings") => {
            let body = method
                .eq("PUT")
                .then(|| json!({ "min_severity": "warning" }));
            assert_eq!(ctx.status(method, path, body).await, StatusCode::FORBIDDEN);
        }
        // Customers, the default client and assets of the PSA connection:
        // global administrators only, even for their own customer's
        // (ADR-0191).
        ("GET", "/api/psa/priorities")
        | ("GET", "/api/psa/customer-links")
        | ("GET", "/api/psa/customer-links/suggestions")
        | ("PUT", "/api/psa/customer-links/{customer_id}")
        | ("DELETE", "/api/psa/customer-links/{customer_id}")
        | ("PUT", "/api/psa/default-client")
        | ("GET", "/api/psa/asset-types")
        | ("GET", "/api/psa/asset-types/{id}/fields")
        | ("GET", "/api/psa/asset-settings")
        | ("PUT", "/api/psa/asset-settings")
        | ("GET", "/api/psa/asset-links")
        | ("POST", "/api/psa/asset-links/sync")
        | ("PUT", "/api/psa/asset-links/{server_id}")
        | ("DELETE", "/api/psa/asset-links/{server_id}") => {
            for (customer, server) in [(a.customer, a.server), (b.customer, b.server)] {
                let uri = path
                    .replace("{id}", "3")
                    .replace("{customer_id}", &customer.to_string())
                    .replace("{server_id}", &server.to_string());
                let body = match path {
                    "/api/psa/asset-settings" => Some(json!({ "asset_sync": false })),
                    "/api/psa/asset-links/{server_id}" => Some(json!({ "asset_id": null })),
                    _ => method.eq("PUT").then(|| json!({ "client_id": 10 })),
                };
                assert_eq!(ctx.status(method, &uri, body).await, StatusCode::FORBIDDEN);
            }
        }
        ("GET", "/api/dashboard-metrics") => {
            let uri = format!("{path}?site_id={}", b.site);
            assert_eq!(ctx.status(method, &uri, None).await, not_found);
            let uri = format!("{path}?customer_id={}&{metric}", b.customer);
            let (status, body) = ctx.call(method, &uri, None).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body, json!({ "metrics": [], "instances": [] }));
            let uri = format!("{path}?{metric}");
            assert_eq!(ctx.status(method, &uri, None).await, StatusCode::OK);
            assert!(ctx.vm_seen_last().contains("site=~\"site-a\""));
        }
        _ => panic!(
            "no tenancy case for {method} {path}; add one to check() in tests/api_tenancy.rs"
        ),
    }
}

/// Logs `username` in; returns the login body and the session cookie.
async fn login(app: &Router, username: &str) -> (Value, String) {
    let body = json!({ "username": username, "password": PASSWORD }).to_string();
    let request = Request::post("/api/auth/login")
        .header("content-type", "application/json")
        .header(CSRF_HEADER, "1")
        .body(Body::from(body))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (serde_json::from_slice(&bytes).unwrap(), cookie)
}

#[test]
fn route_source_parsing_finds_methods() {
    let routes = source_routes();
    for expected in [
        ("GET", "/api/servers"),
        ("PUT", "/api/sensor_configs/{id}"),
        ("DELETE", "/api/thresholds/{id}"),
        ("POST", "/api/customers"),
    ] {
        assert!(
            routes.contains(&(expected.0.into(), expected.1.into())),
            "{expected:?}"
        );
    }
}

db_tests! {
    #[sqlx::test]
    async fn every_route_keeps_customers_apart(pool: PgPool) {
        keeps_customers_apart(pool, false).await;
    }

    /// The same cases through `/api/v1` with a key that A's administrator
    /// made for everything they may do (ADR-0101).
    #[sqlx::test]
    async fn every_public_route_keeps_customers_apart(pool: PgPool) {
        keeps_customers_apart(pool, true).await;
    }
}

async fn keeps_customers_apart(pool: PgPool, with_key: bool) {
    let vm = FakeVm::default();
    let vm_url = vm.start().await;
    let a = tenant(&pool, "a").await;
    let b = tenant(&pool, "b").await;
    users::create_user_with(
        &pool,
        "admin-a",
        &Secret::new(PASSWORD),
        Role::Administrator,
        GrantScope::Customer(a.customer),
        "test",
    )
    .await
    .unwrap();
    let mirror = sqlx::query_scalar(
            "INSERT INTO mirrors (name, family, upstream_url, distribution, components)
             VALUES ('debian', 'apt', 'https://deb.debian.org/debian', 'bookworm', '{main}') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut ctx = Ctx {
        pool: pool.clone(),
        vm: vm.clone(),
        vm_url,
        cookie: String::new(),
        a,
        b,
        mirror,
        key: None,
        plugins: [Uuid::nil(); 3],
    };
    ctx.cookie = login(&ctx.app(), "admin-a").await.1;
    ctx.plugins = [
        ctx.plugin(json!({ "site_id": b.site })).await,
        ctx.plugin(json!({ "customer_id": b.customer })).await,
        ctx.plugin(json!({ "site_id": a.site })).await,
    ];
    let routes = source_routes();
    if with_key {
        let body =
            json!({ "name": "All of A", "customer_id": a.customer, "role": "administrator" });
        let (status, created) = ctx.call("POST", "/api/api-keys", Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{}", created["error"]);
        ctx.key = Some(created["secret"].as_str().unwrap().to_owned());
    }

    // The parsed list is the router's: listed methods are routed, the
    // others on the same paths are 405.
    let paths: BTreeSet<&String> = routes.iter().map(|(_, p)| p).collect();
    for path in paths {
        for method in METHODS.map(str::to_uppercase) {
            let status = ctx.send(&method, &concrete(path), None, None).await.0;
            let listed = routes.contains(&(method.clone(), path.clone()));
            assert_eq!(
                status == StatusCode::METHOD_NOT_ALLOWED,
                !listed,
                "{method} {path}: {status}"
            );
        }
    }

    let before = |table: &'static str| {
        let pool = pool.clone();
        async move {
            // SQL-safe: `table` is a literal name from this test. A case
            // sets a server's version and puts it back, which moves
            // `facts_changed_at`; it only tells the rules of tags to look
            // at the server again (ADR-0240).
            sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(format!(
                "SELECT string_agg((to_jsonb(t) - 'facts_changed_at')::text, ',' ORDER BY id)
                 FROM {table} t"
            )))
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let rows = (
        before("sensor_configs").await,
        before("thresholds").await,
        before("sites").await,
        before("enrollment_tokens").await,
        before("relays").await,
        before("servers").await,
    );

    for (method, path) in &routes {
        // Routes v1 leaves out answer 404 to a key.
        if with_key && v1::left_out(method, path) {
            let status = ctx.status(method, &concrete(path), Some(json!({}))).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
            continue;
        }
        check(&ctx, method, path).await;
    }

    let untouched: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM pending_hosts),
                    (SELECT count(*) FROM install_keys WHERE revoked_at IS NULL)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        untouched,
        (2, 2),
        "an administrator of A decided on B's hosts or keys"
    );
    let dashboards: String = sqlx::query_scalar(
            "SELECT string_agg(id::text || name || revision || spec::text, ',' ORDER BY id) FROM dashboards",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    let expected = [
        a.site_dashboard,
        a.customer_dashboard,
        b.site_dashboard,
        b.customer_dashboard,
    ];
    assert!(
        expected
            .iter()
            .all(|id| dashboards.contains(&id.to_string())),
        "{dashboards}"
    );
    assert!(
        dashboards.matches("\"version\"").count() == 4,
        "a dashboard was added: {dashboards}"
    );
    let runs: i64 = sqlx::query_scalar("SELECT count(*) FROM mirror_runs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(runs, 0, "a customer administrator started a mirror job");
    // Writes against B changed nothing (A's rows were not touched either).
    assert_eq!(
        rows,
        (
            before("sensor_configs").await,
            before("thresholds").await,
            before("sites").await,
            before("enrollment_tokens").await,
            before("relays").await,
            before("servers").await
        )
    );
    // Nothing about B ever reached VictoriaMetrics, while A's queries did.
    let seen = vm.seen();
    assert!(!seen.is_empty());
    for query in seen {
        assert!(
            !query.contains("site-b") && !query.contains("agent-b"),
            "{query}"
        );
    }
}
