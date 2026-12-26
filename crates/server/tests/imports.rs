//! Imports from another monitoring tool (ADR-0146) against PostgreSQL:
//! a planned preview, its confirmation through the API, a second import
//! of the same configuration, the undo, and who may do what. Ignored
//! without `DATABASE_URL`.

use std::collections::HashSet;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use jiff::{civil, SignedDuration};
use monitorflow_common::redact::Secret;
use monitorflow_common::time::Timestamp;
use monitorflow_import::model::{
    Alert, Channel, Check, Direction, Every, Fidelity, Host, Inventory, Measure, Origin, Os,
    Repeat, Rule, Scan, ScanSnmp, Severity, Silence, SilenceScope, Smtp, Target, Threshold, Watch,
    Website, Window, EVERY_MONTH,
};
use monitorflow_server::api::auth::CSRF_HEADER;
use monitorflow_server::api::users::{self, GrantScope};
use monitorflow_server::api::{self, ApiSettings, ApiState, Role};
use monitorflow_server::grpc::Registry;
use monitorflow_server::import::{self, store};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const PASSWORD: &str = "correct horse battery";

macro_rules! db_tests {
    ($($item:item)*) => {
        $(
            #[cfg_attr(
                not(db_tests),
                ignore = "DATABASE_URL is not set; run `docker compose -f deploy/docker-compose.dev.yml up -d postgres` and export DATABASE_URL from .env.example"
            )]
            $item
        )*
    };
}

async fn call(
    pool: &PgPool,
    method: &str,
    uri: &str,
    cookie: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let state = ApiState::new(pool.clone(), Registry::default(), ApiSettings::default());
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(CSRF_HEADER, "1")
        .header("content-type", "application/json")
        .header("cookie", cookie)
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    let response = api::router(state).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 16 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn login(pool: &PgPool, name: &str, role: Role, scope: GrantScope) -> (String, Uuid) {
    let id = users::create_user_with(pool, name, &Secret::new(PASSWORD), role, scope, "test")
        .await
        .unwrap();
    let state = ApiState::new(pool.clone(), Registry::default(), ApiSettings::default());
    let request = Request::builder()
        .method("POST")
        .uri("/api/auth/login")
        .header(CSRF_HEADER, "1")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"username": name, "password": PASSWORD}).to_string(),
        ))
        .unwrap();
    let response = api::router(state).oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    (cookie, id)
}

async fn site(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO sites (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

fn origin(kind: &str, name: &str) -> Origin {
    Origin::new(kind, name)
}

/// Two hosts with a service check and its alert, a CPU threshold, a
/// maintenance and two channels.
fn inventory() -> Inventory {
    let host = |key: &str, name: &str| Host {
        key: key.into(),
        name: name.into(),
        visible_name: None,
        addresses: vec![],
        os: Os::Debian,
        groups: vec![],
        tags: vec![],
        origin: origin("host", name),
        agentless: false,
    };
    // One time for every call, so two imports read the same windows.
    static NOW: std::sync::OnceLock<Timestamp> = std::sync::OnceLock::new();
    let now = *NOW.get_or_init(Timestamp::now);
    Inventory {
        hosts: vec![host("1", "web-01"), host("2", "db-01")],
        checks: vec![
            Check {
                host: "1".into(),
                watch: Watch::Service {
                    name: "nginx".into(),
                },
                interval_s: Some(30),
                alert: Some(Alert {
                    severity: Severity::Critical,
                    for_s: 60,
                    no_data: false,
                }),
                origin: origin("item", "nginx running"),
                fidelity: Fidelity::Exact,
            },
            Check {
                host: "2".into(),
                watch: Watch::Port {
                    address: None,
                    port: 5432,
                },
                interval_s: None,
                alert: Some(Alert {
                    severity: Severity::Critical,
                    for_s: 0,
                    no_data: false,
                }),
                origin: origin("item", "PostgreSQL port"),
                fidelity: Fidelity::Exact,
            },
        ],
        thresholds: vec![Threshold {
            judged: Default::default(),
            conditions: Vec::new(),
            hosts: vec!["1".into(), "2".into()],
            measure: Measure::CpuUsage,
            direction: Direction::Above,
            warning: Some(0.8),
            critical: Some(0.95),
            for_s: 300,
            recovery: None,
            origin: origin("trigger", "High CPU"),
            fidelity: Fidelity::Exact,
        }],
        silences: vec![Silence {
            scope: SilenceScope::Hosts(vec!["2".into()]),
            checks: vec![],
            starts_at: now + SignedDuration::from_hours(1),
            ends_at: now + SignedDuration::from_hours(3),
            reason: "Database upgrade".into(),
            origin: origin("maintenance", "Database upgrade"),
            fidelity: Fidelity::Exact,
        }],
        channels: vec![
            Channel {
                name: "Ops".into(),
                target: Target::Email {
                    to: vec!["ops@example.com".into()],
                    smtp: Some(Smtp {
                        host: "smtp.example.com".into(),
                        port: 587,
                        username: "alerts@example.com".into(),
                        from: String::new(),
                        password: Some(Secret::new("mail-password")),
                    }),
                },
                origin: origin("media_type", "Email"),
                fidelity: Fidelity::Exact,
            },
            Channel {
                name: "Hook".into(),
                target: Target::Webhook {
                    url: Secret::new("https://hooks.example.com/t/s3cret"),
                },
                origin: origin("media_type", "Webhook"),
                fidelity: Fidelity::Exact,
            },
        ],
        windows: vec![],
        scans: vec![],
        services: vec![],
        dependencies: vec![],
        unmovable: vec![],
    }
}

/// Plans `inventory` into `site` as a global administrator would, and
/// stores the preview.
async fn preview(pool: &PgPool, site: Uuid, user: Uuid, inventory: &Inventory) -> Uuid {
    let existing = store::existing(pool, inventory, site, |_| true, |_| true)
        .await
        .unwrap();
    let planned = import::plan(inventory, site, true, &existing, Timestamp::now());
    store::create(
        pool,
        "test",
        site,
        "export.yaml",
        &planned.items,
        &planned.secrets,
        user,
    )
    .await
    .unwrap()
}

/// A preview of `items` as they are stored.
async fn stored(pool: &PgPool, site: Uuid, user: Uuid, items: Value) -> Uuid {
    let items: Vec<import::Item> = serde_json::from_value(items).unwrap();
    let none = std::collections::BTreeMap::new();
    store::create(pool, "test", site, "export.yaml", &items, &none, user)
        .await
        .unwrap()
}

async fn count(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

db_tests! {
    #[sqlx::test]
    async fn a_preview_creates_nothing_until_confirmed(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let (cookie, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let id = preview(&pool, paris, admin, &inventory()).await;
        assert_eq!(count(&pool, "SELECT count(*) FROM servers").await, 0);
        let sealed: String = sqlx::query_scalar("SELECT secrets FROM import_runs").fetch_one(&pool).await.unwrap();
        assert!(sealed.starts_with("mfs1:") && !sealed.contains("s3cret"));

        let (status, run) = call(&pool, "GET", &format!("/api/imports/{id}"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["state"], "preview");
        assert_eq!(run["site_name"], "paris");
        assert!(run["expires_at"].is_string());
        assert!(!run.to_string().contains("s3cret") && !run.to_string().contains("mail-password"));
        let ids: Vec<&str> = run["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap()).collect();
        assert!(ids.contains(&"server:web-01") && ids.contains(&"check:web-01:service_nginx"), "{ids:?}");

        // Leave db-01 out: its check, threshold and silence go with it.
        let (status, run) = call(
            &pool, "POST", &format!("/api/imports/{id}/confirm"), &cookie,
            Some(json!({"skip": ["server:db-01"]})),
        ).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["state"], "confirmed");
        assert_eq!(
            run["result"]["created"],
            json!({"server": 1, "check": 1, "threshold": 2, "channel": 2}),
            "{run}"
        );
        assert_eq!(run["result"]["failed"], json!([]));
        let (peer, awaiting, family): (String, bool, String) =
            sqlx::query_as("SELECT peer_id, awaiting_agent, os_family FROM servers")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!((peer.as_str(), awaiting, family.as_str()), ("web-01", true, "debian"));
        let (kind, interval, params): (String, i64, Value) =
            sqlx::query_as("SELECT kind, interval_ms, params FROM sensor_configs")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!((kind.as_str(), interval, params), ("systemd", 30_000, json!({"units": "nginx"})));
        let thresholds: Vec<(String, Option<f64>, Option<f64>)> =
            sqlx::query_as("SELECT metric, warning, critical FROM thresholds ORDER BY metric")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            thresholds,
            vec![
                ("monitorflow_cpu_usage_ratio".into(), Some(0.8), Some(0.95)),
                ("monitorflow_service_nginx_active".into(), None, Some(1.0)),
            ]
        );
        assert_eq!(count(&pool, "SELECT count(*) FROM silences").await, 0);
        let channels: Vec<(String, bool, Option<Uuid>)> = sqlx::query_as(
            "SELECT kind, secret IS NOT NULL, site_id FROM notification_channels ORDER BY kind",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(channels, vec![("email".into(), true, None), ("webhook".into(), false, None)]);
        let url: String = sqlx::query_scalar("SELECT settings->>'url' FROM notification_channels WHERE kind = 'webhook'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(url, "https://hooks.example.com/t/s3cret");
        assert_eq!(count(&pool, "SELECT count(*) FROM import_runs WHERE secrets IS NULL").await, 1);
        assert_eq!(count(&pool, "SELECT count(*) FROM import_created").await, 6);
        let audited: Vec<String> = sqlx::query_scalar("SELECT action FROM audit_log WHERE action LIKE 'import.%'")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(audited, vec!["import.confirm"]);

        // The fleet shows it waiting for its agent; no offline alert.
        let (_, servers) = call(&pool, "GET", "/api/servers", &cookie, None).await;
        assert_eq!(servers["servers"][0]["state"], "waiting", "{servers}");
        assert_eq!(servers["servers"][0]["awaiting_agent"], true);
        let (_, summary) = call(&pool, "GET", "/api/servers/summary", &cookie, None).await;
        assert_eq!((summary["waiting"].as_u64(), summary["offline"].as_u64()), (Some(1), Some(0)));
        let watched = monitorflow_server::alerting::offline::load(&pool).await.unwrap();
        assert!(watched.is_empty());

        // Twice is refused.
        let (status, body) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &cookie, None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
    }

    /// The list counts the items without reading them (they can be tens of
    /// thousands), and a confirmation may leave nearly all of them out.
    #[sqlx::test]
    async fn a_large_import_is_listed_with_its_counts_and_leaves_many_items_out(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let (cookie, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let mut items: Vec<Value> = (0..4000)
            .map(|i| json!({
                "id": format!("server:web-{i}"), "kind": "server", "list": "exact",
                "origin": {"kind": "device", "name": "web"}, "hosts": [], "present": false, "needs": [],
                "create": {"object": "server", "peer_id": format!("web-{i}"), "hostname": format!("web-{i}"),
                           "os_family": "linux", "addresses": []},
            }))
            .collect();
        items[1]["present"] = json!(true);
        items[2]["list"] = json!("approximated");
        items.push(json!({"id": "other", "kind": "other", "list": "not_movable",
                          "origin": {"kind": "sensor", "name": "x"}}));
        let id = stored(&pool, paris, admin, json!(items)).await;

        let expected = json!({"exact": 3999, "approximated": 1, "not_movable": 1, "present": 1, "to_create": 3999});
        let (_, list) = call(&pool, "GET", "/api/imports", &cookie, None).await;
        assert_eq!(list["imports"][0]["counts"], expected);
        assert!(list["imports"][0].get("items").is_none());
        let (_, run) = call(&pool, "GET", &format!("/api/imports/{id}"), &cookie, None).await;
        assert_eq!(run["counts"], expected);
        assert_eq!(run["items"].as_array().unwrap().len(), 4001);

        let skip: Vec<String> = (3..4000).map(|i| format!("server:web-{i}")).collect();
        let body = json!({"skip": skip});
        assert!(body.to_string().len() > 64 * 1024);
        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &cookie, Some(body)).await;
        assert_eq!(status, StatusCode::OK, "{}", run["error"]);
        assert_eq!(run["result"]["created"], json!({"server": 2}));
        assert_eq!(run["result"]["skipped"], 3997);
    }

    /// Each dependency and window is compared with those the same
    /// confirmation made before it.
    #[sqlx::test]
    async fn an_import_is_compared_with_what_it_just_created(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let (cookie, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let item = |id: &str, create: Value| json!({
            "id": id, "kind": create["object"], "list": "exact",
            "origin": {"kind": "device", "name": id}, "create": create,
        });
        let server = |name: &str| item(name, json!({
            "object": "server", "peer_id": name, "hostname": name, "os_family": "linux", "addresses": [],
        }));
        let behind = |id: &str, child: &str, parent: &str| item(id, json!({
            "object": "dependency", "server": child, "parent": parent,
        }));
        let window = |id: &str| item(id, json!({
            "object": "window", "servers": ["a"], "checks": [], "repeat": "daily", "every": 1,
            "weekdays": [], "month_day": null, "month_week": null, "months": [],
            "start_time": "03:00", "duration_minutes": 60, "time_zone": "UTC",
            "starts_on": null, "ends_on": null, "reason": "Nightly",
        }));
        let items = json!([
            server("a"), server("b"), server("c"), window("w1"), window("w2"),
            behind("a-b", "a", "b"), behind("b-c", "b", "c"), behind("c-a", "c", "a"),
        ]);
        let id = stored(&pool, paris, admin, items).await;
        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["result"]["created"], json!({"server": 3, "window": 1, "dependency": 2}), "{run}");
        assert_eq!(run["result"]["present"], 1);
        assert_eq!(
            run["result"]["failed"],
            json!([{"item": "c-a", "error": "it would put something behind itself"}])
        );
    }

    /// A check or threshold bumps the revision of what it is on, and of
    /// nothing else.
    #[sqlx::test]
    async fn a_row_bumps_the_revision_of_its_own_server_site_or_tag(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let mut ids = Vec::new();
        for name in ["a", "b"] {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO servers (peer_id, site_id, hostname, os_family)
                 VALUES ($1, $2, $1, 'linux') RETURNING id",
            )
            .bind(name)
            .bind(paris)
            .fetch_one(&pool)
            .await
            .unwrap();
            ids.push(id);
        }
        let tag: Uuid = sqlx::query_scalar("INSERT INTO tags (name) VALUES ('web') RETURNING id")
            .fetch_one(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO server_tags (server_id, tag_id, by_hand) VALUES ($1, $2, true)")
            .bind(ids[1])
            .bind(tag)
            .execute(&pool)
            .await
            .unwrap();
        // (site, a, b) for checks then thresholds.
        let revisions = || async {
            sqlx::query_as::<_, (i64, i64, i64, i64, i64, i64)>(
                "SELECT si.sensor_revision, a.sensor_revision, b.sensor_revision,
                        si.threshold_revision, a.threshold_revision, b.threshold_revision
                 FROM sites si, servers a, servers b
                 WHERE si.id = a.site_id AND a.peer_id = 'a' AND b.peer_id = 'b'",
            )
            .fetch_one(&pool)
            .await
            .unwrap()
        };
        let start = revisions().await;
        for (owner, id, moved) in [
            ("server_id", ids[0], [0, 1, 0]),
            ("site_id", paris, [1, 1, 0]),
            ("tag_id", tag, [1, 1, 1]),
        ] {
            // SQL-safe: the column is one of the constants above.
            for sql in [
                format!("INSERT INTO sensor_configs ({owner}, kind, name, interval_ms) VALUES ($1, 'cpu', 'cpu', 60000)"),
                format!("INSERT INTO thresholds ({owner}, metric, comparison, critical) VALUES ($1, 'monitorflow_cpu_usage_ratio', '>', 1)"),
            ] {
                sqlx::query(sqlx::AssertSqlSafe(sql)).bind(id).execute(&pool).await.unwrap();
            }
            let now = revisions().await;
            assert_eq!([now.0 - start.0, now.1 - start.1, now.2 - start.2], moved, "checks, {owner}");
            assert_eq!([now.3 - start.3, now.4 - start.4, now.5 - start.5], moved, "thresholds, {owner}");
        }
        for sql in ["DELETE FROM sensor_configs", "DELETE FROM thresholds"] {
            sqlx::query(sql).execute(&pool).await.unwrap();
        }
        let now = revisions().await;
        assert_eq!([now.0 - start.0, now.1 - start.1, now.2 - start.2], [2, 2, 2]);
        assert_eq!([now.3 - start.3, now.4 - start.4, now.5 - start.5], [2, 2, 2]);
    }

    #[sqlx::test]
    async fn importing_twice_creates_nothing_twice(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let (cookie, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let first = preview(&pool, paris, admin, &inventory()).await;
        let (status, _) = call(&pool, "POST", &format!("/api/imports/{first}/confirm"), &cookie, Some(json!({}))).await;
        assert_eq!(status, StatusCode::OK);
        let tables = "SELECT (SELECT count(*) FROM servers) + (SELECT count(*) FROM sensor_configs)
                           + (SELECT count(*) FROM thresholds) + (SELECT count(*) FROM silences)
                           + (SELECT count(*) FROM notification_channels)";
        let before = count(&pool, tables).await;
        assert_eq!(before, 2 + 2 + 4 + 1 + 2);

        let second = preview(&pool, paris, admin, &inventory()).await;
        let (_, run) = call(&pool, "GET", &format!("/api/imports/{second}"), &cookie, None).await;
        let creates: Vec<&Value> = run["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["create"].is_object() && i["present"] == false)
            .collect();
        assert!(creates.is_empty(), "{creates:#?}");
        assert_eq!(run["counts"]["to_create"], 0);
        let (_, run) = call(&pool, "POST", &format!("/api/imports/{second}/confirm"), &cookie, None).await;
        assert_eq!(run["result"]["created"], json!({}), "{run}");
        assert_eq!(count(&pool, tables).await, before);
    }

    /// A check run from a probe is stored with the probe as its instance:
    /// a second import still finds it (seen in the real Zabbix test).
    #[sqlx::test]
    async fn probe_checks_are_found_by_a_second_import(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let (cookie, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let mut with_udp = inventory();
        with_udp.checks.push(Check {
            host: "2".into(),
            watch: Watch::UdpPort {
                address: None,
                port: 123,
                query: Some("ntp".into()),
            },
            interval_s: Some(300),
            alert: None,
            origin: origin("item", "NTP answers"),
            fidelity: Fidelity::Exact,
        });
        let first = preview(&pool, paris, admin, &with_udp).await;
        let (status, _) = call(&pool, "POST", &format!("/api/imports/{first}/confirm"), &cookie, Some(json!({}))).await;
        assert_eq!(status, StatusCode::OK);
        let probe: Option<String> = sqlx::query_scalar("SELECT probe FROM sensor_configs WHERE name = 'udp_123'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(probe.is_some(), "the UDP check runs from a probe");
        let second = preview(&pool, paris, admin, &with_udp).await;
        let (_, run) = call(&pool, "GET", &format!("/api/imports/{second}"), &cookie, None).await;
        assert_eq!(run["counts"]["to_create"], 0, "{:#}", run["items"]);
    }

    /// A host without an agent becomes a device with its probe checks,
    /// and the undo removes it (ADR-0148).
    #[sqlx::test]
    async fn devices_are_imported_and_undone(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let relay: Uuid = sqlx::query_scalar("INSERT INTO relays (peer_id, site_id, name) VALUES ('relay-paris', $1, 'relay-paris') RETURNING id")
            .bind(paris)
            .fetch_one(&pool)
            .await
            .unwrap();
        let (cookie, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let switch = Host {
            key: "sw".into(),
            name: "core-switch".into(),
            visible_name: None,
            addresses: vec!["192.0.2.2".into()],
            os: Os::Unknown,
            groups: vec![],
            tags: vec![],
            origin: origin("host", "core-switch"),
            agentless: true,
        };
        let probe = |watch: Watch, name: &str| Check {
            host: "sw".into(),
            watch,
            interval_s: Some(60),
            alert: Some(Alert { severity: Severity::Critical, for_s: 60, no_data: false }),
            origin: origin("item", name),
            fidelity: Fidelity::Exact,
        };
        let inventory = Inventory {
            hosts: vec![switch],
            checks: vec![
                probe(Watch::Ping { address: None }, "ICMP ping"),
                probe(Watch::Snmp { group: "interfaces".into() }, "Interfaces"),
            ],
            ..Inventory::default()
        };
        let id = preview(&pool, paris, admin, &inventory).await;
        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["result"]["failed"], json!([]), "{run}");
        let device: (String, Option<String>, bool) =
            sqlx::query_as("SELECT kind, address, awaiting_agent FROM servers WHERE peer_id = 'core-switch'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(device, ("device".into(), Some("192.0.2.2".into()), false));
        let checks: Vec<(String, String, Option<String>, Option<Uuid>)> = sqlx::query_as(
            "SELECT name, instance, probe, probe_relay_id FROM sensor_configs ORDER BY name",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            checks,
            [
                ("ping".into(), "relay-paris".into(), Some("relay".into()), Some(relay)),
                ("snmp_if".into(), "relay-paris".into(), Some("relay".into()), Some(relay)),
            ]
        );
        assert_eq!(count(&pool, "SELECT count(*) FROM thresholds WHERE metric = 'monitorflow_ping_up'").await, 1);
        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/undo"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["result"]["kept_servers"], json!([]));
        assert_eq!(count(&pool, "SELECT count(*) FROM servers").await, 0);
    }

    #[sqlx::test]
    async fn zabbix_trigger_dependencies_are_imported_and_undone(pool: PgPool) {
        use monitorflow_import::source::File;
        use monitorflow_import::zabbix::Zabbix;
        use monitorflow_import::{Context, Input, Source};

        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let (cookie, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let export = File {
            name: "dependencies.yaml".into(),
            content: include_bytes!("../../import/tests/fixtures/zabbix/7.0/dependencies.yaml").to_vec(),
        };
        let inventory = Zabbix
            .read(Input::Files(vec![export]), &Context::new(Timestamp::now()))
            .await
            .unwrap();
        let id = preview(&pool, paris, admin, &inventory).await;
        let (_, run) = call(&pool, "GET", &format!("/api/imports/{id}"), &cookie, None).await;
        let kinds: Vec<(&str, &str)> = run["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["kind"] == "dependency")
            .map(|i| (i["id"].as_str().unwrap(), i["list"].as_str().unwrap()))
            .collect();
        assert_eq!(
            kinds,
            [("dependency:app-01:sw-core", "exact"), ("dependency:app-01/port_443:sw-core", "approximated")],
            "{run}"
        );
        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["result"]["failed"], json!([]), "{run}");
        assert_eq!(run["result"]["created"]["dependency"], 2, "{run}");
        let rows: Vec<(String, Option<String>, String, Option<String>)> = sqlx::query_as(
            "SELECT c.hostname, d.check_name, p.hostname, d.parent_check_name
             FROM dependencies d JOIN servers c ON c.id = d.server_id
             JOIN servers p ON p.id = d.parent_server_id ORDER BY d.check_name NULLS FIRST",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            rows,
            [
                ("app-01".into(), None, "sw-core".into(), None),
                ("app-01".into(), Some("port_443".into()), "sw-core".into(), None),
            ]
        );
        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/undo"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(count(&pool, "SELECT count(*) FROM dependencies").await, 0);
    }

    #[sqlx::test]
    async fn undo_removes_what_it_made_but_servers_an_agent_took_over(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let (cookie, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        // A channel that was there before stays.
        sqlx::query("INSERT INTO notification_channels (kind, settings) VALUES ('webhook', '{\"url\": \"https://other.example.com/\"}')")
            .execute(&pool)
            .await
            .unwrap();
        let id = preview(&pool, paris, admin, &inventory()).await;
        call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &cookie, None).await;
        // web-01's agent arrived.
        sqlx::query("UPDATE servers SET awaiting_agent = false, last_seen_at = now() WHERE peer_id = 'web-01'")
            .execute(&pool)
            .await
            .unwrap();
        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/undo"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["state"], "undone");
        assert_eq!(run["result"]["kept_servers"], json!(["web-01"]));
        assert_eq!(run["result"]["removed"]["server"], 1);
        assert_eq!(run["result"]["removed"]["channel"], 2);
        let servers: Vec<String> = sqlx::query_scalar("SELECT peer_id FROM servers").fetch_all(&pool).await.unwrap();
        assert_eq!(servers, vec!["web-01"]);
        // web-01 keeps its check and both thresholds; db-01's went with it.
        assert_eq!(count(&pool, "SELECT count(*) FROM sensor_configs").await, 1);
        assert_eq!(count(&pool, "SELECT count(*) FROM thresholds").await, 2);
        assert_eq!(count(&pool, "SELECT count(*) FROM silences").await, 0);
        assert_eq!(count(&pool, "SELECT count(*) FROM notification_channels").await, 1);
        let (status, _) = call(&pool, "POST", &format!("/api/imports/{id}/undo"), &cookie, None).await;
        assert_eq!(status, StatusCode::CONFLICT);
        let audited: i64 = count(&pool, "SELECT count(*) FROM audit_log WHERE action = 'import.undo'").await;
        assert_eq!(audited, 1);
    }

    #[sqlx::test]
    async fn only_administrators_of_the_site_see_and_confirm(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let lyon = site(&pool, "lyon").await;
        let (_, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let (lyon_admin, _) = login(&pool, "bob", Role::Administrator, GrantScope::Site(lyon)).await;
        let (operator, _) = login(&pool, "carol", Role::Operator, GrantScope::Site(paris)).await;
        let id = preview(&pool, paris, admin, &inventory()).await;
        for cookie in [&lyon_admin, &operator] {
            let (status, _) = call(&pool, "GET", &format!("/api/imports/{id}"), cookie, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            let (status, _) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), cookie, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
        }
        let (status, list) = call(&pool, "GET", "/api/imports", &lyon_admin, None).await;
        assert_eq!((status, list["imports"].as_array().map(Vec::len)), (StatusCode::OK, Some(0)));
        let (status, _) = call(&pool, "GET", "/api/imports", &operator, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // Reading into a site one does not administer.
        let request = json!({"source": "test", "site_id": paris, "files": [{"name": "a.yaml", "content": "x"}]});
        let (status, _) = call(&pool, "POST", "/api/imports", &lyon_admin, Some(request)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = call(&pool, "POST", "/api/imports", &operator, Some(json!({"source": "x", "site_id": paris}))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // Unknown source, and neither files nor a connection.
        let (status, body) = call(&pool, "POST", "/api/imports", &lyon_admin, Some(json!({"source": "nothing"}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (status, sources) = call(&pool, "GET", "/api/imports/sources", &lyon_admin, None).await;
        assert_eq!(status, StatusCode::OK);
        assert!(sources["sources"].is_array());
    }

    #[sqlx::test]
    async fn an_old_preview_cannot_be_confirmed(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let (cookie, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let id = preview(&pool, paris, admin, &inventory()).await;
        sqlx::query("UPDATE import_runs SET created_at = now() - interval '25 hours'")
            .execute(&pool)
            .await
            .unwrap();
        let (status, body) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &cookie, None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(count(&pool, "SELECT count(*) FROM servers").await, 0);
        let skip: HashSet<String> = HashSet::new();
        assert!(store::confirm(&pool, id, &skip, admin, false, true, Timestamp::now(), |_| true, |_| true).await.is_err());
    }

    #[sqlx::test]
    async fn a_web_check_becomes_a_website_check_without_its_password(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let (cookie, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let mut shop = Website::new("https://shop.example.com/");
        shop.status = Some("200,301".into());
        shop.contains = Some("Welcome".into());
        shop.username = Some("monitor".into());
        shop.credentials = true;
        shop.timeout_s = Some(10);
        let inventory = Inventory {
            hosts: vec![Host {
                key: "1".into(),
                name: "web-01".into(),
                visible_name: None,
                addresses: vec![],
                os: Os::Debian,
                groups: vec![],
                tags: vec![],
                origin: origin("host", "web-01"),
                agentless: false,
            }],
            checks: vec![Check {
                host: "1".into(),
                watch: Watch::web(shop),
                interval_s: Some(60),
                alert: None,
                origin: origin("web_scenario", "Shop"),
                fidelity: Fidelity::Exact,
            }],
            thresholds: vec![Threshold {
                judged: Default::default(),
                conditions: Vec::new(),
                hosts: vec!["1".into()],
                measure: Measure::WebResponseTime { url: "https://shop.example.com/".into() },
                direction: Direction::Above,
                warning: Some(2.0),
                critical: None,
                for_s: 60,
                recovery: None,
                origin: origin("trigger", "Shop is slow"),
                fidelity: Fidelity::Exact,
            }],
            ..Inventory::default()
        };
        let id = preview(&pool, paris, admin, &inventory).await;
        let (status, run) = call(&pool, "GET", &format!("/api/imports/{id}"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        let check = run["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == "check:web-01:http_shop_example_com")
            .unwrap_or_else(|| panic!("{run}"));
        assert_eq!(check["list"], "approximated");
        assert_eq!(check["note"]["code"], "web_password");

        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["result"]["failed"], json!([]), "{run}");
        // The check, its alert, and the alerts the web interface adds,
        // the response time one from the source.
        assert_eq!(
            run["result"]["created"],
            json!({"server": 1, "check": 1, "threshold": 4}),
            "{run}"
        );
        let (kind, name, interval, timeout, params, sealed): (String, String, i64, Option<i64>, Value, bool) =
            sqlx::query_as(
                "SELECT kind, name, interval_ms, timeout_ms, params, secret IS NOT NULL FROM sensor_configs",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            (kind.as_str(), name.as_str(), interval, timeout, sealed),
            ("http", "http_shop_example_com", 60_000, Some(10_000), false)
        );
        assert_eq!(
            params,
            json!({"url": "https://shop.example.com/", "status": "200,301", "contains": "Welcome"})
        );
        type Row = (String, String, Option<f64>, Option<f64>, i32);
        let thresholds: Vec<Row> = sqlx::query_as(
            "SELECT metric, comparison, warning, critical, duration_s FROM thresholds ORDER BY metric",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            thresholds,
            vec![
                ("monitorflow_http_shop_example_com_cert_days_left".into(), "<".into(), Some(14.0), Some(7.0), 0),
                ("monitorflow_http_shop_example_com_cert_ok".into(), "<".into(), None, Some(1.0), 300),
                ("monitorflow_http_shop_example_com_response_seconds".into(), ">".into(), Some(2.0), None, 60),
                ("monitorflow_http_shop_example_com_up".into(), "<".into(), None, Some(1.0), 120),
            ]
        );

        // Importing it again creates nothing.
        let again = preview(&pool, paris, admin, &inventory).await;
        let (_, run) = call(&pool, "GET", &format!("/api/imports/{again}"), &cookie, None).await;
        let fresh: Vec<&Value> = run["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["present"] == false)
            .collect();
        assert!(fresh.is_empty(), "{fresh:#?}");
    }

    #[sqlx::test]
    async fn windows_and_check_silences_import_once_and_undo(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let (cookie, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let mut inventory = inventory();
        let now = Timestamp::now();
        inventory.silences.push(Silence {
            scope: SilenceScope::Hosts(vec!["2".into()]),
            checks: vec![Watch::Port { address: None, port: 5432 }],
            starts_at: now + SignedDuration::from_hours(1),
            ends_at: now + SignedDuration::from_hours(2),
            reason: "Database port work".into(),
            origin: origin("silence", "port work"),
            fidelity: Fidelity::Exact,
        });
        inventory.windows.push(Window {
            scope: SilenceScope::Hosts(vec!["1".into(), "2".into()]),
            checks: vec![Watch::Service { name: "nginx".into() }],
            rule: Rule {
                repeat: Repeat::Daily,
                every: 1,
                weekdays: 0,
                month_day: None,
                month_week: None,
                months: EVERY_MONTH,
                start_time: civil::time(3, 0, 0, 0),
                duration_minutes: 60,
                time_zone: Some("Europe/Paris".into()),
                starts_on: None,
                ends_on: None,
            },
            reason: "Nightly restart".into(),
            origin: origin("maintenance", "Nightly restart"),
            fidelity: Fidelity::Exact,
        });
        let id = preview(&pool, paris, admin, &inventory).await;
        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["result"]["created"]["window"], 1, "{run}");
        assert_eq!(run["result"]["failed"], json!([]));
        let (repeat, zone, checks, servers): (String, String, Value, i64) = sqlx::query_as(
            "SELECT repeat, time_zone, checks,
                    (SELECT count(*) FROM maintenance_window_servers ws WHERE ws.window_id = w.id)
             FROM maintenance_windows w",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((repeat.as_str(), zone.as_str(), servers), ("daily", "Europe/Paris", 2));
        assert_eq!(checks, json!([{"name": "service_nginx", "instance": ""}]));
        // Its occurrences are written at once, one per server.
        assert!(count(&pool, "SELECT count(*) FROM silences WHERE window_id IS NOT NULL").await >= 2);
        let port: Value = sqlx::query_scalar("SELECT checks FROM silences WHERE reason = 'Database port work'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(port, json!([{"name": "port_5432", "instance": ""}]));

        // A second import finds both there.
        let second = preview(&pool, paris, admin, &inventory).await;
        let (_, run) = call(&pool, "GET", &format!("/api/imports/{second}"), &cookie, None).await;
        assert_eq!(run["counts"]["to_create"], 0, "{run}");

        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/undo"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["result"]["removed"]["window"], 1);
        assert_eq!(count(&pool, "SELECT count(*) FROM maintenance_windows").await, 0);
        assert_eq!(count(&pool, "SELECT count(*) FROM silences").await, 0);
    }

    #[sqlx::test]
    async fn network_scans_import_once_with_their_credentials_and_undo(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let (cookie, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let inventory = Inventory {
            scans: vec![Scan {
                name: "Office network".into(),
                targets: vec!["192.0.2.1-254".into()],
                ports: Some(vec![22, 443]),
                every: Some(Every::Day),
                snmp: Some(ScanSnmp {
                    version: "v2c".into(),
                    port: 161,
                    community: Some(Secret::new("recorded-community")),
                    ..ScanSnmp::default()
                }),
                group: None,
                origin: origin("discovery_rule", "Office network"),
                fidelity: Fidelity::Exact,
            }],
            ..Inventory::default()
        };
        let id = preview(&pool, paris, admin, &inventory).await;
        let (status, run) = call(&pool, "GET", &format!("/api/imports/{id}"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        let item = &run["items"][0];
        assert_eq!(item["id"], "network_scan:Office network", "{run}");
        assert_eq!(item["create"]["addresses"], 254);
        assert_eq!(item["create"]["probe"], "central");
        assert!(!run.to_string().contains("recorded-community"));

        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["result"]["failed"], json!([]), "{run}");
        assert_eq!(run["result"]["created"], json!({"network_scan": 1}), "{run}");
        type Row = (Uuid, Vec<String>, Vec<i32>, String, Option<String>, bool, Option<String>, Option<Uuid>);
        let (scan, targets, ports, probe, every, notify, sealed, by): Row = sqlx::query_as(
            "SELECT id, targets, ports, probe, every, notify, snmp_secret, created_by FROM network_scans
             WHERE site_id = $1",
        )
        .bind(paris)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            (targets, ports, probe.as_str(), every.as_deref(), notify, by),
            (vec!["192.0.2.1-254".to_owned()], vec![22, 443], "central", Some("day"), false, Some(admin))
        );
        let credentials = monitorflow_server::netscan::open(&sealed.unwrap()).unwrap();
        assert_eq!(credentials.secrets.community.as_deref(), Some("recorded-community"));
        // The confirmation is audited, the scan among what it created.
        let details: Value = sqlx::query_scalar(
            "SELECT details FROM audit_log WHERE action = 'import.confirm'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(details["created"]["network_scan"], 1);
        // Its scans run on the schedule, none now.
        assert_eq!(count(&pool, "SELECT count(*) FROM network_scan_runs").await, 0);

        // A second import finds it there.
        let second = preview(&pool, paris, admin, &inventory).await;
        let (_, run) = call(&pool, "GET", &format!("/api/imports/{second}"), &cookie, None).await;
        assert_eq!(run["counts"]["to_create"], 0, "{run}");

        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/undo"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["result"]["removed"]["network_scan"], 1, "{run}");
        let left: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM network_scans WHERE id = $1)")
            .bind(scan)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(!left);
    }

    #[sqlx::test]
    async fn business_services_import_once_and_undo(pool: PgPool) {
        use monitorflow_import::model::{Member, Service};
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let (cookie, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let mut inventory = inventory();
        inventory.services.push(Service {
            name: "Shop".into(),
            members: vec![
                Member { host: "1".into(), check: None },
                Member {
                    host: "2".into(),
                    check: Some(Watch::Port { address: None, port: 5432 }),
                },
            ],
            at_least: None,
            target: Some(99.95),
            origin: origin("service", "Shop"),
            fidelity: Fidelity::Exact,
        });
        let id = preview(&pool, paris, admin, &inventory).await;
        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["result"]["created"]["service"], 1, "{run}");
        let (rule, target, members): (String, Option<f64>, Value) = sqlx::query_as(
            "SELECT b.rule, b.target,
                    (SELECT jsonb_agg(jsonb_build_array(s.hostname, m.check_name) ORDER BY m.position)
                     FROM business_service_members m JOIN servers s ON s.id = m.server_id
                     WHERE m.service_id = b.id)
             FROM business_services b JOIN sites si ON si.customer_id = b.customer_id
             WHERE si.id = $1",
        )
        .bind(paris)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((rule.as_str(), target), ("all", Some(99.95)));
        assert_eq!(members, json!([["web-01", null], ["db-01", "port_5432"]]));

        // A second import finds it there.
        let second = preview(&pool, paris, admin, &inventory).await;
        let (_, run) = call(&pool, "GET", &format!("/api/imports/{second}"), &cookie, None).await;
        assert_eq!(run["counts"]["to_create"], 0, "{run}");

        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/undo"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["result"]["removed"]["service"], 1);
        assert_eq!(count(&pool, "SELECT count(*) FROM business_services").await, 0);
    }

    /// PRTG custom SNMP sensors with their lookup files (ADR-0157): custom
    /// checks of devices, the lookups they name, and their channels' rules.
    #[sqlx::test]
    async fn custom_snmp_sensors_of_prtg_are_imported(pool: PgPool) {
        use monitorflow_import::source::{Context, File, Input, Source};
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let (cookie, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let file = |name: &str, text: &str| File { name: name.into(), content: text.as_bytes().to_vec() };
        let input = Input::Files(vec![
            file("PRTG Configuration.dat", include_str!("../../import/tests/fixtures/prtg/configuration-snmp.dat")),
            file("raid.ovl", include_str!("../../import/tests/fixtures/prtg/raid.ovl")),
            file("ha.ovl", include_str!("../../import/tests/fixtures/prtg/ha.ovl")),
        ]);
        let inventory = monitorflow_import::prtg::Prtg.read(input, &Context::new(Timestamp::now())).await.unwrap();
        let id = preview(&pool, paris, admin, &inventory).await;
        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["result"]["failed"], json!([]), "{run}");
        let checks: Vec<(String, String, Value)> = sqlx::query_as(
            "SELECT s.peer_id, c.name, c.params FROM sensor_configs c JOIN servers s ON s.id = c.server_id
             WHERE c.kind = 'snmp_custom' ORDER BY s.peer_id, c.name",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let names: Vec<(&str, &str)> = checks.iter().map(|(p, n, _)| (p.as_str(), n.as_str())).collect();
        assert_eq!(names, [
            ("fw-edge", "snmp_firewall_health"), ("fw-edge", "snmp_firmware"), ("fw-edge", "snmp_sessions"),
            ("nas-files", "snmp_power_source"), ("nas-files", "snmp_raid_volumes"), ("nas-files", "snmp_temperature"),
        ]);
        let lookups: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, name FROM snmp_lookups ORDER BY name").fetch_all(&pool).await.unwrap();
        assert_eq!(lookups.iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), ["oid.test.hastate", "oid.test.raidstatus"]);
        let raid = &checks[4].2;
        assert_eq!(raid["table"], json!("1.3.6.1.4.1.6574.3.1.1"));
        assert_eq!(raid["lookup1"], json!(lookups[1].0.to_string()));
        assert_eq!(checks[0].2["lookup3"], json!(lookups[0].0.to_string()));
        assert_eq!(checks[5].2["divide1"], json!("10"));
        let rules: Vec<(String, String, Option<f64>, Option<f64>)> = sqlx::query_as(
            "SELECT metric, comparison, warning, critical FROM thresholds WHERE metric LIKE 'monitorflow_snmp_%' ORDER BY metric",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let metric = |m: &str| rules.iter().find(|r| r.0 == m).unwrap_or_else(|| panic!("no {m} in {rules:?}")).clone();
        assert_eq!(metric("monitorflow_snmp_sessions_sessions"), ("monitorflow_snmp_sessions_sessions".into(), ">".into(), Some(5000.0), Some(8000.0)));
        assert_eq!(metric("monitorflow_snmp_firewall_health_cpu").2, Some(80.0));
        assert_eq!(metric("monitorflow_snmp_firewall_health_ha_state").3, Some(2.0));
        assert_eq!(metric("monitorflow_snmp_raid_volumes_status_state").1, ">=");
        assert_eq!(metric("monitorflow_snmp_firmware_firmware_state").3, Some(2.0));
        // The checks run as the probe reads them, once the device has credentials.
        let nas: Uuid = sqlx::query_scalar("SELECT id FROM servers WHERE peer_id = 'nas-files'").fetch_one(&pool).await.unwrap();
        let (status, _) = call(&pool, "PUT", &format!("/api/devices/{nas}/snmp"), &cookie, Some(json!({"version": "v2c", "community": "nas"}))).await;
        assert_eq!(status, StatusCode::OK);
        let sets = monitorflow_server::probes::ProbeStore::new(pool.clone()).load().await.unwrap();
        let sent: Vec<_> = sets.values().flat_map(|s| &s.checks).filter(|c| c.kind == "snmp_custom").collect();
        assert_eq!(sent.len(), 3, "the NAS's checks; the firewall has no credentials yet");
        for c in sent {
            monitorflow_snmp::custom::build(&c.config.params).unwrap();
        }
        // Undo removes the checks and rules; lookups stay for other checks.
        let (status, _) = call(&pool, "POST", &format!("/api/imports/{id}/undo"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(count(&pool, "SELECT count(*) FROM sensor_configs WHERE kind = 'snmp_custom'").await, 0);
        assert_eq!(count(&pool, "SELECT count(*) FROM snmp_lookups").await, 2);
    }

    /// PRTG's configuration of a large installation, compressed as the web
    /// interface sends it, past what a request could first hold.
    #[sqlx::test]
    async fn a_large_prtg_configuration_is_read(pool: PgPool) {
        use base64::Engine as _;
        use std::io::Write as _;
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let (alice, _) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gzip.write_all(br#"<prtg><probenode id="1"><data><name>Local</name></data><nodes><device id="2"><data><name>web-01</name><host>192.0.2.10</host></data><nodes><sensor id="3"><data><name>Ping</name><sensortype>ping</sensortype>"#).unwrap();
        let filler = "<unused>0</unused>\n".repeat(1 << 16);
        for _ in 0..60 {
            gzip.write_all(filler.as_bytes()).unwrap();
        }
        gzip.write_all(b"</data></sensor></nodes></device></nodes></probenode></prtg>").unwrap();
        let content = base64::engine::general_purpose::STANDARD.encode(gzip.finish().unwrap());
        let request = json!({"source": "prtg", "site_id": paris, "files": [
            {"name": "PRTG Configuration.dat", "content": content, "base64": true, "gzip": true},
        ]});
        let (status, body) = call(&pool, "POST", "/api/imports", &alice, Some(request)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert!(body["counts"]["to_create"].as_u64().unwrap() >= 2, "{body}");
    }

    /// A connection reaches private addresses only for a global
    /// administrator (ADR-0163): an administrator of one site cannot make
    /// the central server probe its own side of the network.
    #[sqlx::test]
    async fn only_a_global_administrator_connects_to_private_addresses(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let (global, _) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let (local, _) = login(&pool, "bob", Role::Administrator, GrantScope::Site(paris)).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        for url in [format!("http://127.0.0.1:{port}"), format!("http://localhost:{port}")] {
            let request = json!({"source": "prometheus", "site_id": paris, "connection": {"url": url}});
            let (status, body) = call(&pool, "POST", "/api/imports", &local, Some(request)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert!(body.to_string().contains("private address"), "{body}");
        }
        let reached = tokio::time::timeout(std::time::Duration::from_millis(200), listener.accept()).await;
        assert!(reached.is_err(), "the connection reached a private address");
        // The same address for a global administrator: the server connects.
        let accept = tokio::spawn(async move { listener.accept().await.is_ok() });
        let request = json!({"source": "prometheus", "site_id": paris, "connection": {"url": format!("http://127.0.0.1:{port}")}});
        let (status, _) = call(&pool, "POST", "/api/imports", &global, Some(request)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(accept.await.unwrap());
        assert_eq!(count(&pool, "SELECT count(*) FROM import_runs").await, 0);
    }

    /// An administrator of one customer's site imports a file naming a
    /// server of another customer, with a channel to the same address as
    /// one of that customer's: nothing of theirs is touched, told or
    /// taken for this site's.
    #[sqlx::test]
    async fn an_import_stays_within_the_sites_one_administers(pool: PgPool) {
        use monitorflow_import::model::{Dependency, DependencyEnd, Member, Service};

        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        // Of the customer as a whole: a business service is the customer's.
        let own: Uuid = sqlx::query_scalar("SELECT customer_id FROM sites WHERE id = $1")
            .bind(paris).fetch_one(&pool).await.unwrap();
        let (cookie, user) = login(&pool, "bob", Role::Administrator, GrantScope::Customer(own)).await;
        let other: Uuid = sqlx::query_scalar("INSERT INTO customers (name) VALUES ('other') RETURNING id")
            .fetch_one(&pool).await.unwrap();
        let lyon: Uuid = sqlx::query_scalar("INSERT INTO sites (name, customer_id) VALUES ('lyon', $1) RETURNING id")
            .bind(other).fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO servers (peer_id, site_id, hostname, os_family) VALUES ('victim', $1, 'victim', 'debian')")
            .bind(lyon).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO notification_channels (kind, settings, customer_id) VALUES ('webhook', $1, $2)")
            .bind(json!({"url": "https://hooks.example.com/t/s3cret"}))
            .bind(other).execute(&pool).await.unwrap();

        let mut inventory = inventory();
        inventory.hosts[1].name = "victim".into();
        inventory.thresholds.clear();
        inventory.silences.clear();
        inventory.checks.truncate(1);
        inventory.channels.retain(|c| matches!(c.target, Target::Webhook { .. }));
        inventory.dependencies = vec![Dependency {
            child: DependencyEnd::host("2"),
            parent: DependencyEnd::host("1"),
            origin: origin("trigger", "behind web-01"),
            fidelity: Fidelity::Exact,
        }];
        inventory.services = vec![Service {
            name: "Shop".into(),
            members: vec![
                Member { host: "1".into(), check: None },
                Member { host: "2".into(), check: None },
            ],
            at_least: None,
            target: None,
            origin: origin("service", "Shop"),
            fidelity: Fidelity::Exact,
        }];
        let existing = store::existing(&pool, &inventory, paris, |s| s == paris, |_| true).await.unwrap();
        let planned = import::plan(&inventory, paris, false, &existing, Timestamp::now());
        let channel = planned.items.iter().find(|i| i.kind == "channel").unwrap();
        assert!(!channel.present, "another customer's channel is not this site's");
        let id = store::create(&pool, "test", paris, "export.yaml", &planned.items, &planned.secrets, user)
            .await
            .unwrap();
        let (status, body) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(count(&pool, "SELECT count(*) FROM dependencies").await, 0);
        let members: Vec<String> = sqlx::query_scalar(
            "SELECT s.peer_id FROM business_service_members m JOIN servers s ON s.id = m.server_id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(members, ["web-01"]);
        let channels: Vec<(Option<Uuid>, Option<Uuid>)> =
            sqlx::query_as("SELECT customer_id, site_id FROM notification_channels ORDER BY created_at")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(channels, [(Some(other), None), (None, Some(paris))]);
    }

    /// A business service belongs to the whole customer: an administrator
    /// of one site neither makes one through a preview a global
    /// administrator planned, nor removes one by undoing an import.
    #[sqlx::test]
    async fn a_site_administrator_does_not_make_or_remove_business_services(pool: PgPool) {
        use monitorflow_import::model::{Member, Service};
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let (_, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let (global, _) = login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        let (bob, _) = login(&pool, "bob", Role::Administrator, GrantScope::Site(paris)).await;
        let mut inventory = inventory();
        inventory.services.push(Service {
            name: "Shop".into(),
            members: vec![Member { host: "1".into(), check: None }],
            at_least: None,
            target: None,
            origin: origin("service", "Shop"),
            fidelity: Fidelity::Exact,
        });
        // A site administrator's preview does not plan it.
        let existing = store::existing(&pool, &inventory, paris, |s| s == paris, |_| false).await.unwrap();
        let planned = import::plan(&inventory, paris, false, &existing, Timestamp::now());
        let shop = planned.items.iter().find(|i| i.origin.name == "Shop").unwrap();
        assert!(shop.create.is_none(), "{shop:?}");

        // Nor does their confirmation make one a global administrator planned.
        let id = preview(&pool, paris, admin, &inventory).await;
        let (status, body) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &bob, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let failed = body["result"]["failed"].to_string();
        assert!(failed.contains("whole customer"), "{body}");
        assert_eq!(count(&pool, "SELECT count(*) FROM business_services").await, 0);

        // Nor does their undo remove one.
        let id = preview(&pool, paris, admin, &inventory).await;
        let (status, body) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &global, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(count(&pool, "SELECT count(*) FROM business_services").await, 1);
        let (status, body) = call(&pool, "POST", &format!("/api/imports/{id}/undo"), &bob, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["result"]["removed"]["service"], 0, "{body}");
        assert_eq!(count(&pool, "SELECT count(*) FROM business_services").await, 1);
    }

    /// A preview a global administrator made, confirmed by an
    /// administrator of its site only: what it plans on a server of
    /// another site fails instead of being made in their name.
    #[sqlx::test]
    async fn a_confirmation_uses_only_servers_the_confirming_person_administers(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let lyon = site(&pool, "lyon").await;
        let (_, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let (cookie, _) = login(&pool, "bob", Role::Administrator, GrantScope::Site(paris)).await;
        sqlx::query("INSERT INTO servers (peer_id, site_id, hostname, os_family) VALUES ('db-01', $1, 'db-01', 'debian')")
            .bind(lyon).execute(&pool).await.unwrap();
        let id = preview(&pool, paris, admin, &inventory()).await;
        let (status, body) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let failed = body["result"]["failed"].as_array().unwrap();
        assert!(
            failed.iter().any(|f| f["error"].as_str().unwrap_or_default().contains("site you do not administer")),
            "{body}"
        );
        let on_lyon: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM sensor_configs c JOIN servers s ON s.id = c.server_id WHERE s.site_id = $1)
                  + (SELECT count(*) FROM thresholds t JOIN servers s ON s.id = t.server_id WHERE s.site_id = $1)
                  + (SELECT count(*) FROM silences t JOIN servers s ON s.id = t.server_id WHERE s.site_id = $1)",
        )
        .bind(lyon)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(on_lyon, 0);
        // web-01 is made in paris with its check.
        assert_eq!(count(&pool, "SELECT count(*) FROM servers WHERE peer_id = 'web-01'").await, 1);
        // The preview's channels of everything are the site's when someone
        // else confirms it.
        let channels: Vec<(Option<Uuid>, Option<Uuid>)> =
            sqlx::query_as("SELECT customer_id, site_id FROM notification_channels")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(channels, [(None, Some(paris)), (None, Some(paris))]);
    }

    /// An import a global administrator confirmed, undone by an
    /// administrator of its site: what it added to a server of another
    /// site, and its channels of everything, stay.
    #[sqlx::test]
    async fn an_undo_removes_only_what_is_in_the_sites_one_administers(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let lyon = site(&pool, "lyon").await;
        let (alice, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let (bob, _) = login(&pool, "bob", Role::Administrator, GrantScope::Site(paris)).await;
        sqlx::query("INSERT INTO servers (peer_id, site_id, hostname, os_family) VALUES ('db-01', $1, 'db-01', 'debian')")
            .bind(lyon).execute(&pool).await.unwrap();
        let id = preview(&pool, paris, admin, &inventory()).await;
        let (status, body) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &alice, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let on_lyon = || async {
            sqlx::query_scalar::<_, i64>(
                "SELECT (SELECT count(*) FROM sensor_configs c JOIN servers s ON s.id = c.server_id WHERE s.site_id = $1)
                      + (SELECT count(*) FROM thresholds t JOIN servers s ON s.id = t.server_id WHERE s.site_id = $1)
                      + (SELECT count(*) FROM silences t JOIN servers s ON s.id = t.server_id WHERE s.site_id = $1)",
            )
            .bind(lyon)
            .fetch_one(&pool)
            .await
            .unwrap()
        };
        let made_on_lyon = on_lyon().await;
        assert!(made_on_lyon > 0);
        assert_eq!(count(&pool, "SELECT count(*) FROM notification_channels WHERE site_id IS NULL").await, 2);

        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/undo"), &bob, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["result"]["removed"]["server"], 1);
        assert_eq!(run["result"]["removed"]["channel"], 0);
        assert_eq!(on_lyon().await, made_on_lyon);
        assert_eq!(count(&pool, "SELECT count(*) FROM notification_channels").await, 2);
        assert_eq!(count(&pool, "SELECT count(*) FROM servers WHERE peer_id = 'web-01'").await, 0);
    }

    /// Tags of the source (ADR-0240): a global tag of that name is taken,
    /// another is made for the site's customer, each goes on its servers by
    /// hand; a second import finds them there, and the undo takes off what
    /// it put, keeps what a rule puts, and removes the tag it made.
    #[sqlx::test]
    async fn tags_import_once_and_undo(pool: PgPool) {
        use monitorflow_import::model::HostTag;
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let (cookie, admin) = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let linux: Uuid = sqlx::query_scalar("INSERT INTO tags (customer_id, name) VALUES (NULL, 'Linux') RETURNING id")
            .fetch_one(&pool).await.unwrap();
        let app: Uuid = sqlx::query_scalar(
            "INSERT INTO servers (peer_id, site_id, hostname, os_family) VALUES ('app-01', $1, 'app-01', 'debian') RETURNING id",
        )
        .bind(paris).fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO server_tags (server_id, tag_id, by_rule) VALUES ($1, $2, true)")
            .bind(app).bind(linux).execute(&pool).await.unwrap();
        let host = |key: &str, name: &str, tags: &[&str]| Host {
            key: key.into(),
            name: name.into(),
            visible_name: None,
            addresses: vec![],
            os: Os::Debian,
            groups: vec![],
            tags: tags.iter().map(|t| HostTag::new(t, origin("group", t))).collect(),
            origin: origin("host", name),
            agentless: false,
        };
        let inventory = Inventory {
            hosts: vec![
                host("1", "web-01", &["Web", "linux"]),
                host("2", "db-01", &["linux"]),
                host("3", "app-01", &["linux", "web"]),
            ],
            ..Inventory::default()
        };
        let preview = |pool: PgPool, inventory: Inventory| async move {
            let mut existing = store::existing(&pool, &inventory, paris, |_| true, |_| true).await.unwrap();
            existing.make_tags = true;
            let planned = import::plan(&inventory, paris, true, &existing, Timestamp::now());
            store::create(&pool, "test", paris, "export.yaml", &planned.items, &planned.secrets, admin)
                .await
                .unwrap()
        };
        let id = preview(pool.clone(), inventory.clone()).await;
        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/confirm"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["result"]["failed"], json!([]), "{run}");
        assert_eq!(run["result"]["created"]["tag"], 1, "{run}");
        assert_eq!(run["result"]["created"]["tagged"], 5, "{run}");
        let mine: bool = sqlx::query_scalar(
            "SELECT t.customer_id = s.customer_id FROM tags t, sites s WHERE t.name = 'Web' AND s.id = $1",
        )
        .bind(paris).fetch_one(&pool).await.unwrap();
        assert!(mine);
        let placed = || async {
            let rows: Vec<(String, String, bool, bool)> = sqlx::query_as(
                "SELECT s.hostname, t.name, st.by_hand, st.by_rule FROM server_tags st
                 JOIN servers s ON s.id = st.server_id JOIN tags t ON t.id = st.tag_id
                 ORDER BY 1, 2",
            )
            .fetch_all(&pool).await.unwrap();
            rows
        };
        let row = |s: &str, t: &str, hand: bool, rule: bool| (s.to_owned(), t.to_owned(), hand, rule);
        assert_eq!(placed().await, [
            row("app-01", "Linux", true, true), row("app-01", "Web", true, false),
            row("db-01", "Linux", true, false),
            row("web-01", "Linux", true, false), row("web-01", "Web", true, false),
        ]);

        // A second import finds them there.
        let second = preview(pool.clone(), inventory.clone()).await;
        let (_, run) = call(&pool, "GET", &format!("/api/imports/{second}"), &cookie, None).await;
        assert_eq!(run["counts"]["to_create"], 0, "{run}");

        let (status, run) = call(&pool, "POST", &format!("/api/imports/{id}/undo"), &cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["result"]["removed"]["tagged"], 5, "{run}");
        assert_eq!(run["result"]["removed"]["tag"], 1, "{run}");
        assert_eq!(placed().await, [row("app-01", "Linux", false, true)]);
        let names: Vec<String> = sqlx::query_scalar("SELECT name FROM tags").fetch_all(&pool).await.unwrap();
        assert_eq!(names, ["Linux"]);

        // Who does not manage the customer's tags cannot make one, even
        // from a preview made by someone who does.
        let id = preview(pool.clone(), inventory).await;
        let (_, outcome) = store::confirm(&pool, id, &HashSet::new(), admin, false, false, Timestamp::now(), |_| true, |_| true)
            .await
            .unwrap();
        let failed: Vec<&str> = outcome.failed.iter().map(|f| f.item.as_str()).collect();
        assert_eq!(failed, ["tag:web"], "{outcome:?}");
        assert_eq!(outcome.created.get("tagged"), Some(&3), "{outcome:?}");
    }
}
