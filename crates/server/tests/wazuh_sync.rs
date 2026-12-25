//! Reading Wazuh into servers, incidents and notifications (ADR-0247),
//! against a stand-in. Ignored without `DATABASE_URL`.

mod fake_wazuh;
#[macro_use]
mod alert_common;

use std::sync::Arc;
use std::time::Duration;

use alert_common::{call, incidents, login, server, site};
use fake_wazuh::{agent, FakeWazuh, PASSWORD, USER};
use monitorflow_common::time::Timestamp;
use monitorflow_common::tls::PeerRole;
use monitorflow_server::alerting::{AlertStore, Alerts, EngineSettings, LogNotifier};
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::Role;
use monitorflow_server::grpc::{PeerInfo, Registry};
use monitorflow_server::ingest::Ingest;
use monitorflow_server::secrets;
use monitorflow_server::wazuh::sync::Syncer;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// A connection to a stand-in, saved through the API.
async fn connect(pool: &PgPool, agents: Vec<Value>) -> (FakeWazuh, String) {
    secrets::install_for_tests();
    let wazuh = FakeWazuh::start("4.14.12", agents).await;
    let cookie = login(pool, "root", Role::Administrator, GrantScope::Global).await;
    save(pool, &cookie, &wazuh, true).await;
    (wazuh, cookie)
}

async fn save(pool: &PgPool, cookie: &str, wazuh: &FakeWazuh, enabled: bool) {
    let service = json!({
        "url": wazuh.url, "user": USER, "password": PASSWORD, "fingerprint": wazuh.fingerprint,
    });
    let body = json!({ "api": service, "indexer": service, "enabled": enabled });
    let uri = "/api/wazuh/connection";
    let (status, body, _) = call(pool, "PUT", uri, Some(cookie), Some(body)).await;
    assert_eq!(status, 200, "{body}");
}

fn online(names: &[&str]) -> Registry {
    let registry = Registry::default();
    let now = Timestamp::now();
    registry.set_remote(
        names
            .iter()
            .map(|name| PeerInfo {
                id: (*name).into(),
                role: PeerRole::Agent,
                via_relay: None,
                relay_path: Vec::new(),
                connection: 0,
                cert_serial: None,
                agent_version: String::new(),
                hostname: String::new(),
                connected_at: now,
                last_seen: now,
                last_sequence: 0,
                counters: Default::default(),
                sensor_revision_sent: None,
                sensor_revision_applied: None,
            })
            .collect(),
    );
    registry
}

async fn syncer(pool: &PgPool, names: &[&str]) -> Syncer {
    let settings = EngineSettings {
        poll_interval: Duration::from_millis(50),
        ..EngineSettings::default()
    };
    let store = AlertStore::new(pool.clone());
    let alerts = Alerts::start(store, settings, Arc::new(LogNotifier))
        .await
        .unwrap();
    Syncer::new(pool.clone(), online(names), Ingest::default(), Some(alerts))
}

/// `hostname:state:agent` of every link.
async fn links(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT s.hostname || ':' || l.state || ':' || coalesce(l.agent_id, '-')
         FROM wazuh_links l JOIN servers s ON s.id = l.server_id ORDER BY s.hostname",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// `problem` of every queued notice about Wazuh.
async fn notices(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT details #>> '{wazuh,problem}' FROM notification_outbox
         WHERE event = 'wazuh.failing' ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Waits until the incidents read `expected`, as `instance:severity:state`.
async fn settle(pool: &PgPool, expected: &[&str]) {
    let mut last = Vec::new();
    for _ in 0..100 {
        last = incidents(pool)
            .await
            .iter()
            .map(|i| format!("{}:{}:{}", i.instance, i.severity, i.state))
            .collect();
        last.sort();
        if last == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{last:?} instead of {expected:?}");
}

async fn passes(syncer: &mut Syncer, count: usize) {
    for _ in 0..count {
        syncer.pass().await.unwrap();
    }
}

db_tests! {
    #[sqlx::test]
    async fn serious_alerts_open_one_incident_per_severity_and_end(pool: PgPool) {
        let (wazuh, cookie) = connect(&pool, vec![
            agent("000", "wazuh.manager", "127.0.0.1", "active"),
            agent("001", "WEB-01", "192.0.2.4", "active"),
        ]).await;
        let paris = site(&pool, "paris").await;
        server(&pool, "web-01", paris).await;
        server(&pool, "db-01", paris).await;
        wazuh.set(|w| {
            w.alerts = vec![("001".into(), 400, 2)];
            w.vulnerabilities = vec![("001".into(), "Critical".into(), 7)];
        });
        let mut syncer = syncer(&pool, &["web-01", "db-01"]).await;
        passes(&mut syncer, 2).await;
        assert_eq!(links(&pool).await, ["web-01:auto:001"]);
        settle(&pool, &["critical:critical:open", "high:warning:open"]).await;
        let critical: i64 = sqlx::query_scalar(
            "SELECT vulnerabilities_critical FROM wazuh_agents WHERE agent_id = '001'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(critical, 7);

        // An hour without any resolves them; so does turning Wazuh off.
        wazuh.set(|w| w.alerts = vec![("001".into(), 1, 0)]);
        tokio::time::sleep(Duration::from_millis(20)).await;
        passes(&mut syncer, 1).await;
        settle(&pool, &["critical:critical:resolved", "high:warning:open"]).await;
        save(&pool, &cookie, &wazuh, false).await;
        settle(&pool, &["critical:critical:resolved", "high:warning:resolved"]).await;
        let reason: String = sqlx::query_scalar(
            "SELECT details->>'reason' FROM incident_events WHERE kind = 'resolved'
             ORDER BY id DESC LIMIT 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(reason, "no_longer_watched");
        // Off: nothing is asked.
        wazuh.set(|w| w.seen.clear());
        passes(&mut syncer, 1).await;
        wazuh.set(|w| assert!(w.seen.is_empty()));
    }

    #[sqlx::test]
    async fn an_agent_never_seen_connected_opens_nothing(pool: PgPool) {
        let (wazuh, _) = connect(&pool, vec![
            agent("001", "web-01", "192.0.2.4", "disconnected"),
            agent("002", "db-01", "192.0.2.5", "active"),
        ]).await;
        let paris = site(&pool, "paris").await;
        for name in ["web-01", "db-01"] {
            server(&pool, name, paris).await;
        }
        sqlx::query(
            "INSERT INTO thresholds (site_id, metric, instance, comparison, warning, duration_s)
             VALUES ($1, 'monitorflow_wazuh_agent_connected', NULL, '<', 1, 0)",
        )
        .bind(paris)
        .execute(&pool)
        .await
        .unwrap();
        let mut syncer = syncer(&pool, &["web-01", "db-01"]).await;
        passes(&mut syncer, 1).await;
        wazuh.set(|w| w.agents[1]["status"] = json!("disconnected"));
        passes(&mut syncer, 1).await;
        // Only the one that was connected.
        settle(&pool, &[":warning:open"]).await;
        let of: String = sqlx::query_scalar(
            "SELECT s.hostname FROM incidents i JOIN servers s ON s.id = i.server_id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(of, "db-01");
        // The agent is removed from Wazuh: nothing watches it any more.
        wazuh.set(|w| { w.agents.pop(); });
        passes(&mut syncer, 1).await;
        settle(&pool, &[":warning:resolved"]).await;
    }

    #[sqlx::test]
    async fn a_failing_wazuh_is_told_once_and_changes_nothing(pool: PgPool) {
        let (wazuh, _) = connect(&pool, vec![agent("001", "web-01", "192.0.2.4", "active")]).await;
        let paris = site(&pool, "paris").await;
        server(&pool, "web-01", paris).await;
        wazuh.set(|w| w.alerts = vec![("001".into(), 0, 1)]);
        let mut syncer = syncer(&pool, &["web-01"]).await;
        passes(&mut syncer, 1).await;
        settle(&pool, &["critical:critical:open"]).await;

        wazuh.set(|w| w.instead = Some((500, b"{}".to_vec())));
        passes(&mut syncer, 2).await;
        assert!(notices(&pool).await.is_empty(), "too soon");
        sqlx::query("UPDATE wazuh_connections SET api_failing_since = now() - interval '16 minutes'")
            .execute(&pool)
            .await
            .unwrap();
        passes(&mut syncer, 3).await;
        assert_eq!(notices(&pool).await, ["unreachable"]);
        assert_eq!(links(&pool).await, ["web-01:auto:001"]);
        settle(&pool, &["critical:critical:open"]).await;

        // Only the indexer fails: the agents are still read.
        wazuh.set(|w| {
            w.instead = None;
            w.indexer_status = Some(403);
        });
        passes(&mut syncer, 1).await;
        let (api, indexer): (Option<String>, Option<String>) =
            sqlx::query_as("SELECT api_error_reason, indexer_error_reason FROM wazuh_connections")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!((api, indexer.as_deref()), (None, Some("permission")));
        settle(&pool, &["critical:critical:open"]).await;
    }

    #[sqlx::test]
    async fn most_agents_lost_at_once_is_one_notice(pool: PgPool) {
        let names: Vec<String> = (1..=8).map(|n| format!("web-{n}")).collect();
        let agents = names
            .iter()
            .enumerate()
            .map(|(n, name)| agent(&format!("{n:03}"), name, "192.0.2.4", "active"))
            .collect();
        let (wazuh, _) = connect(&pool, agents).await;
        let online: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut syncer = syncer(&pool, &online).await;
        passes(&mut syncer, 1).await;
        let status = |count: usize, status: &str| {
            wazuh.set(|w| {
                for agent in w.agents.iter_mut().take(count) {
                    agent["status"] = json!(status);
                }
            });
        };
        status(6, "disconnected");
        passes(&mut syncer, 2).await;
        assert_eq!(notices(&pool).await, ["agents_lost"]);
        let since = || sqlx::query_scalar::<_, Option<Timestamp>>("SELECT outage_since FROM wazuh_connections");
        assert!(since().fetch_one(&pool).await.unwrap().is_some());
        status(4, "active");
        passes(&mut syncer, 1).await;
        assert!(since().fetch_one(&pool).await.unwrap().is_none());
        assert_eq!(notices(&pool).await.len(), 1);
    }

    #[sqlx::test]
    async fn with_several_customers_a_name_alone_waits_for_a_person(pool: PgPool) {
        let (_wazuh, _) = connect(&pool, vec![
            agent("001", "web-01", "192.0.2.4", "active"),
            agent("002", "db-01", "192.0.2.5", "active"),
        ]).await;
        for (customer, name, address) in [
            ("acme", "web-01", "192.0.2.4/24, 10.0.0.1/8"),
            ("globex", "db-01", "198.51.100.5/24"),
        ] {
            let site: Uuid = sqlx::query_scalar(
                "WITH c AS (INSERT INTO customers (name) VALUES ($1) RETURNING id)
                 INSERT INTO sites (name, customer_id) SELECT $1, id FROM c RETURNING id",
            )
            .bind(customer)
            .fetch_one(&pool)
            .await
            .unwrap();
            let server = server(&pool, name, site).await;
            sqlx::query("INSERT INTO server_inventory_items VALUES ($1, 'nic', 'eth0', $2)")
                .bind(server)
                .bind(json!({ "addresses": address }))
                .execute(&pool)
                .await
                .unwrap();
        }
        let mut syncer = syncer(&pool, &[]).await;
        passes(&mut syncer, 2).await;
        assert_eq!(links(&pool).await, ["db-01:proposed:002", "web-01:auto:001"]);
    }
}
