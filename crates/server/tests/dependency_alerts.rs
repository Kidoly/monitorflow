//! Dependencies in alerting (ADR-0152), against PostgreSQL and a chat
//! receiver on loopback: a parent going down is one incident and one
//! message, what is behind it opens nothing until after the parent is
//! back, and a child that failed a moment before its parent is never told.
//! Ignored without `DATABASE_URL`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::http::StatusCode;
use jiff::SignedDuration;
use monitorflow_common::proto::v1::{Sample, SampleBatch};
use monitorflow_common::redact::Secret;
use monitorflow_common::time::Timestamp;
use monitorflow_common::tls::PeerRole;
use monitorflow_server::alerting::offline;
use monitorflow_server::alerting::{AlertStore, Alerts, EngineSettings, LogNotifier};
use monitorflow_server::ingest::{check_batch, Identity};
use monitorflow_server::notify::{self, Chat, Coverage, Destination, Dispatcher};
use serde_json::Value;
use sqlx::PgPool;
use tokio::net::TcpListener;
use uuid::Uuid;

#[macro_use]
mod alert_common;

use alert_common::device;

async fn site(pool: &PgPool) -> Uuid {
    let customer: Uuid =
        sqlx::query_scalar("INSERT INTO customers (name) VALUES ('acme') RETURNING id")
            .fetch_one(pool)
            .await
            .unwrap();
    sqlx::query_scalar("INSERT INTO sites (name, customer_id) VALUES ('paris', $1) RETURNING id")
        .bind(customer)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn agent(pool: &PgPool, site: Uuid, name: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO servers (peer_id, site_id, hostname, os_family, last_seen_at)
         VALUES ($1, $2, $1, 'debian', now() - interval '10 minutes') RETURNING id",
    )
    .bind(name)
    .bind(site)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn depend(pool: &PgPool, child: Uuid, parent: Uuid) {
    sqlx::query("INSERT INTO dependencies (server_id, parent_server_id) VALUES ($1, $2)")
        .bind(child)
        .bind(parent)
        .execute(pool)
        .await
        .unwrap();
}

/// A critical ping incident of `device`, with its opening event, as the
/// engine writes them.
async fn ping_down(pool: &PgPool, device: Uuid) -> Uuid {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO incidents (server_id, metric, instance, severity, opened_at, last_value,
                                last_value_at, peak_value, threshold)
         VALUES ($1, 'monitorflow_ping_up', '', 'critical', now() - interval '10 minutes', 0,
                 now(), 0, '{}')
         RETURNING id",
    )
    .bind(device)
    .fetch_one(pool)
    .await
    .unwrap();
    event(pool, id, "opened", Some("critical")).await;
    id
}

async fn event(pool: &PgPool, incident: Uuid, kind: &str, severity: Option<&str>) {
    sqlx::query(
        "INSERT INTO incident_events (incident_id, occurred_at, kind, severity)
         VALUES ($1, now(), $2, $3)",
    )
    .bind(incident)
    .bind(kind)
    .bind(severity)
    .execute(pool)
    .await
    .unwrap();
}

/// A Slack channel for everything, recording each message's title.
async fn slack(pool: &PgPool) -> Arc<Mutex<Vec<Value>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let store = seen.clone();
    let app = axum::Router::new().fallback(move |body: Bytes| {
        let store = store.clone();
        async move {
            store
                .lock()
                .unwrap()
                .push(serde_json::from_slice(&body).unwrap_or(Value::Null));
            StatusCode::OK
        }
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let named = Chat {
        name: "#ops".into(),
        host: "hooks.slack.com".into(),
    };
    let url = format!("http://{address}/services/T0/B0/TOKEN");
    notify::insert(
        pool,
        &Destination::Slack(named),
        Some(&Secret::new(url)),
        Coverage::Everything,
        false,
    )
    .await
    .unwrap();
    seen
}

fn titles(seen: &Mutex<Vec<Value>>) -> Vec<String> {
    std::mem::take(&mut *seen.lock().unwrap())
        .iter()
        .map(|body| {
            body["blocks"][0]["text"]["text"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

fn dispatcher(pool: &PgPool) -> Dispatcher {
    Dispatcher::new(pool.clone(), "https://mf.example")
        .with_retries(Vec::new())
        .without_pace()
        .without_waits()
}

async fn open_offline(pool: &PgPool) -> Vec<Uuid> {
    sqlx::query_scalar(
        "SELECT server_id FROM incidents WHERE metric = 'offline' AND state = 'open'
         ORDER BY server_id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// `check` of `server` behind its check `parent`, as MonitorFlow links them.
async fn link(pool: &PgPool, server: Uuid, check: &str, parent: &str) {
    sqlx::query(
        "INSERT INTO dependencies (server_id, check_name, parent_server_id, parent_check_name,
                                   reason, created_at)
         VALUES ($1, $2, $1, $3, 'same_service', now() - interval '1 day')",
    )
    .bind(server)
    .bind(check)
    .bind(parent)
    .execute(pool)
    .await
    .unwrap();
}

/// A critical incident of `metric` opened `seconds` ago, with its event.
async fn failing(pool: &PgPool, server: Uuid, metric: &str, seconds: f64) -> Uuid {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO incidents (server_id, metric, instance, severity, opened_at, last_value,
                                last_value_at, peak_value, threshold)
         VALUES ($1, $2, '', 'critical', now() - make_interval(secs => $3), 0, now(), 0, '{}')
         RETURNING id",
    )
    .bind(server)
    .bind(metric)
    .bind(seconds)
    .fetch_one(pool)
    .await
    .unwrap();
    state(pool, server, metric, seconds, Some("critical")).await;
    event(pool, id, "opened", Some("critical")).await;
    id
}

/// What the engine keeps of a series that has been critical for `seconds`.
async fn state(pool: &PgPool, server: Uuid, metric: &str, seconds: f64, severity: Option<&str>) {
    sqlx::query(
        "INSERT INTO alert_states (server_id, metric, instance, severity, critical_since,
                                   last_sample_at)
         VALUES ($1, $2, '', $4, now() - make_interval(secs => $3),
                 now() - make_interval(secs => $3))",
    )
    .bind(server)
    .bind(metric)
    .bind(seconds)
    .bind(severity)
    .execute(pool)
    .await
    .unwrap();
}

async fn hidden_by(pool: &PgPool, incident: Uuid) -> Option<Uuid> {
    sqlx::query_scalar("SELECT hidden_by FROM incidents WHERE id = $1")
        .bind(incident)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn resolve(pool: &PgPool, incident: Uuid, ago: &str) {
    sqlx::query(
        "UPDATE incidents SET state = 'resolved', resolved_at = now() - $2::text::interval,
                              opened_at = opened_at - $2::text::interval
         WHERE id = $1",
    )
    .bind(incident)
    .bind(ago)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "DELETE FROM alert_states a USING incidents i
         WHERE i.id = $1 AND a.server_id = i.server_id AND a.metric = i.metric",
    )
    .bind(incident)
    .execute(pool)
    .await
    .unwrap();
    event(pool, incident, "resolved", None).await;
}

/// web-1 with nginx, its port and its site, linked.
async fn linked_web(pool: &PgPool) -> (Uuid, Arc<Mutex<Vec<Value>>>) {
    monitorflow_server::secrets::install_for_tests();
    let paris = site(pool).await;
    let chat = slack(pool).await;
    let web = agent(pool, paris, "web-1").await;
    link(pool, web, "port_80", "service_nginx").await;
    link(pool, web, "web_80", "port_80").await;
    (web, chat)
}

const ACTIVE: &str = "monitorflow_service_nginx_active";
const PORT: &str = "monitorflow_port_80_up";
const WEB: &str = "monitorflow_web_80_up";

db_tests! {
    #[sqlx::test]
    async fn a_stopped_service_is_one_message_whatever_fails_first(pool: PgPool) {
        let (web, chat) = linked_web(&pool).await;
        // The port opens first, while the service is seen stopped but has
        // not been for its minute: the port waits.
        state(&pool, web, ACTIVE, 40.0, None).await;
        let port = failing(&pool, web, PORT, 5.0).await;
        dispatcher(&pool).pass().await.unwrap();
        assert!(titles(&chat).is_empty());
        // The service opens, then the site.
        sqlx::query("DELETE FROM alert_states WHERE metric = $1").bind(ACTIVE).execute(&pool).await.unwrap();
        let service = failing(&pool, web, ACTIVE, 0.0).await;
        let site = failing(&pool, web, WEB, 0.0).await;
        dispatcher(&pool).pass().await.unwrap();
        assert_eq!(
            titles(&chat),
            ["Critical: Service nginx on web-1 (acme / paris); Port 80 and web_80 fail with it"]
        );
        assert_eq!(hidden_by(&pool, port).await, Some(service));
        assert_eq!(hidden_by(&pool, site).await, Some(service));
        // The port is back before the service: nothing to say of it.
        resolve(&pool, port, "0 seconds").await;
        dispatcher(&pool).pass().await.unwrap();
        assert!(titles(&chat).is_empty());
        // The service is back and the site still fails: a failure of its own.
        resolve(&pool, service, "3 minutes").await;
        dispatcher(&pool).pass().await.unwrap();
        dispatcher(&pool).pass().await.unwrap();
        let mut told = titles(&chat);
        told.sort();
        assert_eq!(told, [
            "Critical: web_80_up is 0 on web-1 (acme / paris)",
            "Resolved: service_nginx_active on web-1 (acme / paris)",
        ]);
        assert_eq!(hidden_by(&pool, site).await, None);
    }

    #[sqlx::test]
    async fn a_link_never_hides_a_failure_its_parent_does_not_explain(pool: PgPool) {
        let (web, chat) = linked_web(&pool).await;
        // Too many restarts: nginx runs, so the closed port is news.
        failing(&pool, web, "monitorflow_service_nginx_restarts_per_hour", 60.0).await;
        dispatcher(&pool).pass().await.unwrap();
        titles(&chat);
        let port = failing(&pool, web, PORT, 0.0).await;
        dispatcher(&pool).pass().await.unwrap();
        assert_eq!(titles(&chat), ["Critical: port_80_up on web-1 (acme / paris)"]);
        assert_eq!(hidden_by(&pool, port).await, None);
        resolve(&pool, port, "20 minutes").await;
        dispatcher(&pool).pass().await.unwrap();
        titles(&chat);
        // A service that stays about to be stopped does not hold for ever.
        state(&pool, web, ACTIVE, 420.0, None).await;
        failing(&pool, web, PORT, 0.0).await;
        dispatcher(&pool).pass().await.unwrap();
        assert_eq!(titles(&chat), ["Critical: port_80_up on web-1 (acme / paris)"]);
    }

    #[sqlx::test]
    async fn a_port_that_outlived_its_service_is_told(pool: PgPool) {
        let (web, chat) = linked_web(&pool).await;
        failing(&pool, web, ACTIVE, 600.0).await;
        dispatcher(&pool).pass().await.unwrap();
        assert_eq!(titles(&chat), ["Critical: service_nginx_active on web-1 (acme / paris)"]);
        // The engine opened it ten minutes later: something else kept it.
        let port = failing(&pool, web, PORT, 0.0).await;
        dispatcher(&pool).pass().await.unwrap();
        assert_eq!(titles(&chat), ["Critical: port_80_up on web-1 (acme / paris)"]);
        assert_eq!(hidden_by(&pool, port).await, None);
    }

    #[sqlx::test]
    async fn a_service_silenced_before_it_stopped_hides_nothing(pool: PgPool) {
        let (web, chat) = linked_web(&pool).await;
        let mute = |from: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query(
                    "INSERT INTO silences (server_id, checks, reason, starts_at, ends_at)
                     VALUES ($1, '[{\"name\": \"service_nginx\", \"instance\": \"\"}]', 'noisy',
                             now() + $2::text::interval, now() + interval '1 hour')",
                )
                .bind(web)
                .bind(from)
                .execute(&pool)
                .await
                .unwrap();
            }
        };
        mute("-1 hour").await;
        failing(&pool, web, ACTIVE, 5.0).await;
        let port = failing(&pool, web, PORT, 0.0).await;
        dispatcher(&pool).pass().await.unwrap();
        assert_eq!(titles(&chat), ["Critical: port_80_up on web-1 (acme / paris)"]);
        assert_eq!(hidden_by(&pool, port).await, None);
        // Silenced once it was told, it still speaks for the port.
        sqlx::query("DELETE FROM silences").execute(&pool).await.unwrap();
        resolve(&pool, port, "0 seconds").await;
        dispatcher(&pool).pass().await.unwrap();
        titles(&chat);
        mute("-1 second").await;
        let port = failing(&pool, web, PORT, 0.0).await;
        dispatcher(&pool).pass().await.unwrap();
        assert!(titles(&chat).is_empty());
        assert!(hidden_by(&pool, port).await.is_some());
    }

    #[sqlx::test]
    async fn the_engine_tells_a_linked_check_that_worked_without_its_parent(pool: PgPool) {
        let (web, _chat) = linked_web(&pool).await;
        sqlx::query(
            "INSERT INTO thresholds (server_id, metric, comparison, critical, duration_s)
             VALUES ($1, $2, '<', 1, 0), ($1, $3, '<', 1, 0), ($1, $4, '<', 1, 0)",
        )
        .bind(web)
        .bind(ACTIVE)
        .bind(PORT)
        .bind(WEB)
        .execute(&pool)
        .await
        .unwrap();
        failing(&pool, web, ACTIVE, 300.0).await;
        let settings = EngineSettings {
            poll_interval: Duration::from_millis(50),
            holds_interval: Duration::from_millis(50),
            ..EngineSettings::default()
        };
        let alerts = Alerts::start(AlertStore::new(pool.clone()), settings, Arc::new(LogNotifier))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let now = Timestamp::now().as_millisecond();
        let feed = |sensor: &str, ago: i64, value: f64| {
            let identity = Identity { peer: "web-1".into(), site: "paris".into() };
            let batch = SampleBatch {
                samples: vec![Sample {
                    sensor: sensor.into(),
                    instance: String::new(),
                    timestamp_unix_ms: now - ago * 1000,
                    value,
                    labels: Default::default(),
                }],
            };
            check_batch(&identity, batch, now).series
        };
        // The port worked before the service stopped only, the site after.
        for (sensor, ago, value) in [
            ("port_80_up", 330, 1.0),
            ("web_80_up", 330, 1.0),
            ("web_80_up", 200, 1.0),
            ("port_80_up", 100, 0.0),
            ("web_80_up", 100, 0.0),
        ] {
            assert!(alerts.submit(&feed(sensor, ago, value)));
            alerts.flush().await;
        }
        let open: Vec<String> = sqlx::query_scalar(
            "SELECT metric FROM incidents WHERE server_id = $1 AND metric <> $2",
        )
        .bind(web)
        .bind(ACTIVE)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(open, [WEB]);
    }

    #[sqlx::test]
    async fn a_host_going_down_is_one_incident_and_one_message(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool).await;
        let chat = slack(&pool).await;
        let host = agent(&pool, paris, "gw-host").await;
        let mut behind = Vec::new();
        for n in 0..5 {
            let web = agent(&pool, paris, &format!("web-{n}")).await;
            depend(&pool, web, host).await;
            behind.push(web);
        }
        // Everyone silent for ten minutes: only the host opens.
        let long_ago = Timestamp::now() - SignedDuration::from_hours(24);
        let none = Default::default();
        let changes = offline::check(&pool, &none, long_ago, &Default::default()).await.unwrap();
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(open_offline(&pool).await, [host]);
        dispatcher(&pool).pass().await.unwrap();
        assert_eq!(
            titles(&chat),
            ["Critical: gw-host (acme / paris) is offline; 5 behind it are unreachable"]
        );
        // Later checks still open nothing for them.
        offline::check(&pool, &none, long_ago, &Default::default()).await.unwrap();
        assert_eq!(open_offline(&pool).await, [host]);

        // The host is back: its servers get five minutes to reconnect.
        let online = [((PeerRole::Agent, "gw-host".to_owned()), Timestamp::now())].into();
        let changes = offline::check(&pool, &online, long_ago, &Default::default()).await.unwrap();
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert!(open_offline(&pool).await.is_empty());
        dispatcher(&pool).pass().await.unwrap();
        assert_eq!(titles(&chat), ["Resolved: gw-host (acme / paris) is back online"]);
        // Six minutes later, those still silent open their own.
        sqlx::query("UPDATE incidents SET resolved_at = now() - interval '6 minutes', opened_at = now() - interval '20 minutes'")
            .execute(&pool)
            .await
            .unwrap();
        let mut online = online;
        online.insert((PeerRole::Agent, "web-0".to_owned()), Timestamp::now());
        offline::check(&pool, &online, long_ago, &Default::default()).await.unwrap();
        let mut still = behind[1..].to_vec();
        still.sort();
        assert_eq!(open_offline(&pool).await, still);
    }

    #[sqlx::test]
    async fn a_child_that_fails_a_moment_before_is_never_told(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool).await;
        let chat = slack(&pool).await;
        let switch = device(&pool, paris, "sw-core").await;
        let printer = device(&pool, paris, "printer").await;
        depend(&pool, printer, switch).await;
        // The printer's ping fails first, the switch's a moment later.
        let child = ping_down(&pool, printer).await;
        let parent = ping_down(&pool, switch).await;
        dispatcher(&pool).pass().await.unwrap();
        assert_eq!(
            titles(&chat),
            ["Critical: Ping from the central server on sw-core (acme / paris); 1 behind it is unreachable"]
        );
        let hidden: Option<Uuid> = sqlx::query_scalar("SELECT hidden_by FROM incidents WHERE id = $1")
            .bind(child)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(hidden, Some(parent));
        // While the switch is down, or for two minutes after, nothing more.
        dispatcher(&pool).pass().await.unwrap();
        assert!(titles(&chat).is_empty());
        sqlx::query("UPDATE incidents SET state = 'resolved', resolved_at = now() - interval '1 minute' WHERE id = $1")
            .bind(parent)
            .execute(&pool)
            .await
            .unwrap();
        dispatcher(&pool).pass().await.unwrap();
        assert!(titles(&chat).is_empty());
        // Three minutes after, the printer still fails: told now.
        sqlx::query("UPDATE incidents SET resolved_at = now() - interval '3 minutes' WHERE id = $1")
            .bind(parent)
            .execute(&pool)
            .await
            .unwrap();
        dispatcher(&pool).pass().await.unwrap();
        dispatcher(&pool).pass().await.unwrap();
        assert_eq!(titles(&chat), ["Critical: Ping from the central server does not answer on printer (acme / paris)"]);
        let hidden: Option<Uuid> = sqlx::query_scalar("SELECT hidden_by FROM incidents WHERE id = $1")
            .bind(child)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(hidden, None);
        sqlx::query("UPDATE incidents SET state = 'resolved', resolved_at = now() WHERE id = $1")
            .bind(child)
            .execute(&pool)
            .await
            .unwrap();
        event(&pool, child, "resolved", None).await;
        dispatcher(&pool).pass().await.unwrap();
        assert_eq!(titles(&chat), ["Resolved: Ping from the central server on printer (acme / paris)"]);
        // A child hidden that recovers before is never told at all.
        let again = ping_down(&pool, switch).await;
        let child = ping_down(&pool, printer).await;
        dispatcher(&pool).pass().await.unwrap();
        assert_eq!(titles(&chat).len(), 1);
        let hidden: Option<Uuid> = sqlx::query_scalar("SELECT hidden_by FROM incidents WHERE id = $1")
            .bind(child)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(hidden, Some(again));
        sqlx::query("UPDATE incidents SET state = 'resolved', resolved_at = now() WHERE id = $1")
            .bind(child)
            .execute(&pool)
            .await
            .unwrap();
        event(&pool, child, "resolved", None).await;
        dispatcher(&pool).pass().await.unwrap();
        assert!(titles(&chat).is_empty());
        // A child whose opening was told before keeps being told.
        let told = ping_down(&pool, printer).await;
        sqlx::query("DELETE FROM dependencies").execute(&pool).await.unwrap();
        dispatcher(&pool).pass().await.unwrap();
        assert_eq!(titles(&chat).len(), 1);
        depend(&pool, printer, switch).await;
        sqlx::query("UPDATE incidents SET state = 'resolved', resolved_at = now() WHERE id = $1")
            .bind(told)
            .execute(&pool)
            .await
            .unwrap();
        event(&pool, told, "resolved", None).await;
        dispatcher(&pool).pass().await.unwrap();
        assert_eq!(titles(&chat), ["Resolved: Ping from the central server on printer (acme / paris)"]);
    }

    #[sqlx::test]
    async fn a_child_behind_a_parent_in_doubt_waits_for_it(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool).await;
        let chat = slack(&pool).await;
        // The host's agent has had no stream for ten minutes.
        let host = agent(&pool, paris, "gw-host").await;
        let printer = device(&pool, paris, "printer").await;
        depend(&pool, printer, host).await;
        let child = ping_down(&pool, printer).await;
        dispatcher(&pool).pass().await.unwrap();
        assert!(titles(&chat).is_empty());
        // The host was only restarting: the printer's incident is told.
        sqlx::query("UPDATE servers SET last_seen_at = now() WHERE id = $1")
            .bind(host)
            .execute(&pool)
            .await
            .unwrap();
        dispatcher(&pool).pass().await.unwrap();
        assert_eq!(titles(&chat), ["Critical: Ping from the central server on printer (acme / paris)"]);
        let hidden: Option<Uuid> = sqlx::query_scalar("SELECT hidden_by FROM incidents WHERE id = $1")
            .bind(child)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(hidden, None);
    }

    #[sqlx::test]
    async fn the_engine_opens_nothing_behind_a_parent_down_and_judges_it_after(pool: PgPool) {
        let paris = site(&pool).await;
        let host = agent(&pool, paris, "gw-host").await;
        let web = agent(&pool, paris, "web-1").await;
        depend(&pool, web, host).await;
        sqlx::query(
            "INSERT INTO thresholds (server_id, metric, comparison, critical, duration_s)
             VALUES ($1, 'monitorflow_disk_used_ratio', '>', 0.9, 0)",
        )
        .bind(web)
        .execute(&pool)
        .await
        .unwrap();
        let down: Uuid = sqlx::query_scalar(
            "INSERT INTO incidents (server_id, metric, instance, severity, opened_at, last_value,
                                    last_value_at, peak_value, threshold)
             VALUES ($1, 'offline', '', 'critical', now() - interval '10 minutes', 0, now(), 0, '{}')
             RETURNING id",
        )
        .bind(host)
        .fetch_one(&pool)
        .await
        .unwrap();
        let settings = EngineSettings {
            poll_interval: Duration::from_millis(50),
            holds_interval: Duration::from_millis(50),
            ..EngineSettings::default()
        };
        let alerts = Alerts::start(AlertStore::new(pool.clone()), settings, Arc::new(LogNotifier))
            .await
            .unwrap();
        let t0 = Timestamp::now().as_millisecond() - 600_000;
        let feed = |at: i64, value: f64| {
            let identity = Identity { peer: "web-1".into(), site: "paris".into() };
            let batch = SampleBatch {
                samples: vec![Sample {
                    sensor: "disk_used_ratio".into(),
                    instance: String::new(),
                    timestamp_unix_ms: t0 + at * 1000,
                    value,
                    labels: Default::default(),
                }],
            };
            check_batch(&identity, batch, Timestamp::now().as_millisecond()).series
        };
        let incidents = || async {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM incidents WHERE server_id = $1")
                .bind(web)
                .fetch_one(&pool)
                .await
                .unwrap()
        };
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(alerts.submit(&feed(0, 0.99)));
        alerts.flush().await;
        assert!(alerts.submit(&feed(10, 0.99)));
        alerts.flush().await;
        assert_eq!(incidents().await, 0);
        // Back one minute ago: still settling.
        sqlx::query("UPDATE incidents SET state = 'resolved', resolved_at = now() - interval '1 minute' WHERE id = $1")
            .bind(down)
            .execute(&pool)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(alerts.submit(&feed(20, 0.99)));
        alerts.flush().await;
        assert_eq!(incidents().await, 0);
        // Back three minutes ago: the next sample that still fails opens it.
        sqlx::query("UPDATE incidents SET resolved_at = now() - interval '3 minutes' WHERE id = $1")
            .bind(down)
            .execute(&pool)
            .await
            .unwrap();
        // The host's agent is back too, so it is not in doubt.
        sqlx::query("UPDATE servers SET last_seen_at = now() WHERE id = $1")
            .bind(host)
            .execute(&pool)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(alerts.submit(&feed(30, 0.99)));
        alerts.flush().await;
        assert_eq!(incidents().await, 1);
        let opened: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM incident_events e JOIN incidents i ON i.id = e.incident_id
             WHERE i.server_id = $1 AND e.kind = 'opened'",
        )
        .bind(web)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(opened, 1);
    }
}
