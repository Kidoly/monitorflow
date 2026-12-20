//! The threshold engine against PostgreSQL (ADR-0017): incidents opening,
//! escalating and resolving, restart reload, removed thresholds.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use monitorflow_common::proto::v1::{Sample, SampleBatch};
use monitorflow_common::time::Timestamp;
use monitorflow_server::alerting::store::resolve_by_hand;
use monitorflow_server::alerting::{
    AlertStore, Alerts, EngineSettings, Notification, Notifier, Severity, Transition,
};
use monitorflow_server::ingest::{check_batch, Identity};
use sqlx::PgPool;

#[macro_use]
mod alert_common;

use alert_common::{base, event, events, incidents, server, site, threshold, S};

/// Remembers transitions.
#[derive(Default)]
struct Recorder(Mutex<Vec<(String, Transition)>>);

impl Notifier for Recorder {
    fn notify(&self, n: &Notification<'_>) {
        self.0
            .lock()
            .unwrap()
            .push((n.key.instance.clone(), n.transition));
    }
}

fn settings() -> EngineSettings {
    EngineSettings {
        poll_interval: Duration::from_millis(50),
        ..EngineSettings::default()
    }
}

async fn engine(pool: &PgPool) -> (Alerts, Arc<Recorder>) {
    let recorder = Arc::new(Recorder::default());
    let alerts = Alerts::start(AlertStore::new(pool.clone()), settings(), recorder.clone())
        .await
        .unwrap();
    (alerts, recorder)
}

/// Submits `(instance, seconds after t0, value)` disk samples of `peer`.
async fn feed(alerts: &Alerts, peer: &str, t0: i64, samples: &[(&str, i64, f64)]) {
    let identity = Identity {
        peer: peer.into(),
        site: "paris".into(),
    };
    for &(instance, t, value) in samples {
        let batch = SampleBatch {
            samples: vec![Sample {
                sensor: "disk_used_ratio".into(),
                instance: instance.into(),
                timestamp_unix_ms: t0 + t * S,
                value,
                labels: Default::default(),
            }],
        };
        let checked = check_batch(&identity, batch, Timestamp::now().as_millisecond());
        assert_eq!(checked.invalid, 0);
        assert!(alerts.submit(&checked.series));
    }
    alerts.flush().await;
}

async fn alert_states(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM alert_states")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Submits one disk sample of `peer` without waiting for the engine;
/// `false` when the engine's queue was full and dropped it.
fn submit_one(alerts: &Alerts, peer: &str, at: i64) -> bool {
    let identity = Identity {
        peer: peer.into(),
        site: "paris".into(),
    };
    let batch = SampleBatch {
        samples: vec![Sample {
            sensor: "disk_used_ratio".into(),
            instance: "/".into(),
            timestamp_unix_ms: at,
            value: 0.1,
            labels: Default::default(),
        }],
    };
    let checked = check_batch(&identity, batch, Timestamp::now().as_millisecond());
    alerts.submit(&checked.series)
}

db_tests! {
    #[sqlx::test]
    async fn reloading_many_servers_does_not_hold_batches_back(pool: PgPool) {
        // A check added to each of 8,000 servers moved every revision at
        // once; on a 2-CPU machine the engine reloaded them all in one
        // poll and dropped batches meanwhile (docs/load-test.md).
        const SERVERS: i64 = 1_500;
        let paris = site(&pool, "paris").await;
        sqlx::query(
            "INSERT INTO servers (peer_id, site_id, hostname, os_family)
             SELECT 'agent-' || n, $1, 'agent-' || n, 'debian' FROM generate_series(1, $2) AS n",
        )
        .bind(paris)
        .bind(SERVERS)
        .execute(&pool)
        .await
        .unwrap();
        threshold(&pool, (Some(paris), None), None, Some(0.8), 0, true).await;
        let settings = EngineSettings {
            queue_capacity: 40,
            ..settings()
        };
        let alerts = Alerts::start(AlertStore::new(pool.clone()), settings, Arc::new(Recorder::default()))
            .await
            .unwrap();
        let t0 = base();
        // Every server's thresholds cached, one batch each.
        for n in 1..=SERVERS {
            while !submit_one(&alerts, &format!("agent-{n}"), t0) {
                alerts.flush().await;
            }
        }
        alerts.flush().await;
        let before = alerts.stats().dropped;

        // Every revision moves at once, as a check added to each server.
        sqlx::query("UPDATE servers SET threshold_revision = threshold_revision + 1")
            .execute(&pool)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        // Batches keep coming while the engine reloads.
        let mut refused = 0;
        for n in 0..400 {
            if !submit_one(&alerts, &format!("agent-{}", n % SERVERS + 1), t0 + (n + 1) * S) {
                refused += 1;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        alerts.flush().await;
        assert_eq!(refused, 0, "batches dropped while reloading");
        assert_eq!(alerts.stats().dropped, before);
    }

    #[sqlx::test]
    async fn incidents_open_escalate_and_resolve(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        server(&pool, "web-01", paris).await;
        let (alerts, recorder) = engine(&pool).await;
        let t0 = base();
        feed(&alerts, "web-01", t0, &[("/", 0, 0.9), ("/var", 0, 0.5), ("/", 200, 0.9)]).await;
        assert!(incidents(&pool).await.is_empty());
        assert_eq!(alert_states(&pool).await, 1, "the pending timer of /");
        feed(&alerts, "web-01", t0, &[("/", 300, 0.9), ("/", 400, 0.97), ("/", 700, 0.98), ("/", 760, 0.9), ("/", 820, 0.5)]).await;
        let all = incidents(&pool).await;
        assert_eq!(all.len(), 1);
        let incident = &all[0];
        assert_eq!((incident.instance.as_str(), incident.state.as_str(), incident.severity.as_str()), ("/", "resolved", "warning"));
        assert_eq!((incident.last_value, incident.peak_value), (0.5, 0.98));
        assert_eq!(
            events(&pool, incident.id).await,
            [
                event("opened", Some("warning")),
                event("escalated", Some("critical")),
                event("deescalated", Some("warning")),
                event("resolved", None),
            ]
        );
        assert_eq!(alert_states(&pool).await, 0);
        assert_eq!(recorder.0.lock().unwrap().len(), 4);
        // Unknown peers and metrics without thresholds are ignored.
        feed(&alerts, "relay-1", t0, &[("/", 900, 0.99)]).await;
        let stats = alerts.stats();
        assert_eq!((stats.transitions, stats.db_errors, stats.dropped), (4, 0, 0));
        // An old sample is counted, not evaluated.
        feed(&alerts, "web-01", t0, &[("/", 10, 0.99)]).await;
        assert_eq!(alerts.stats().out_of_order, 1);
    }

    #[sqlx::test]
    async fn an_incident_resolved_by_hand_opens_again_after_the_duration(pool: PgPool) {
        // ADR-0225: the engine notices at the next sample and judges the
        // series again from OK; the resolved incident is never touched.
        let paris = site(&pool, "paris").await;
        server(&pool, "web-01", paris).await;
        let (alerts, recorder) = engine(&pool).await;
        let t0 = base();
        feed(&alerts, "web-01", t0, &[("/", 0, 0.9), ("/", 300, 0.9)]).await;
        let first = incidents(&pool).await[0].id;
        let by_hand = |id| {
            let pool = pool.clone();
            async move {
                let mut tx = pool.begin().await.unwrap();
                let resolved = resolve_by_hand(&mut tx, id, "alice", Timestamp::now()).await.unwrap();
                tx.commit().await.unwrap();
                resolved
            }
        };
        assert!(by_hand(first).await);
        assert!(!by_hand(first).await, "only once");
        assert_eq!(alert_states(&pool).await, 0);
        // Still past the limit: a new incident once it held for 5 minutes
        // again, counted from the first sample after.
        feed(&alerts, "web-01", t0, &[("/", 360, 0.97), ("/", 600, 0.9)]).await;
        assert_eq!(incidents(&pool).await.len(), 1);
        assert_eq!(alert_states(&pool).await, 1, "pending since 360 s");
        feed(&alerts, "web-01", t0, &[("/", 660, 0.9)]).await;
        let all = incidents(&pool).await;
        assert_eq!(all.len(), 2);
        assert_eq!(events(&pool, first).await, [event("opened", Some("warning")), event("resolved", None)]);
        assert_eq!((all[1].state.as_str(), all[1].severity.as_str()), ("open", "warning"));
        assert_eq!(events(&pool, all[1].id).await, [event("opened", Some("warning"))]);
        // Resolved by hand, then the value recovers: one resolution only.
        assert!(by_hand(all[1].id).await);
        feed(&alerts, "web-01", t0, &[("/", 720, 0.5), ("/", 780, 0.5)]).await;
        assert_eq!(events(&pool, all[1].id).await, [event("opened", Some("warning")), event("resolved", None)]);
        assert_eq!((incidents(&pool).await.len(), alert_states(&pool).await), (2, 0));
        let opened = recorder.0.lock().unwrap().iter().filter(|(_, t)| matches!(t, Transition::Opened(_))).count();
        assert_eq!(opened, 2);
        assert_eq!(alerts.stats().db_errors, 0);
    }

    #[sqlx::test]
    async fn a_restart_resumes_incidents_and_timers_without_duplicates(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        server(&pool, "web-01", paris).await;
        let t0 = base();
        let (alerts, _) = engine(&pool).await;
        // / fires; /var is pending since 0.
        feed(&alerts, "web-01", t0, &[("/", 0, 0.9), ("/", 300, 0.9), ("/var", 0, 0.9), ("/data", 0, 0.9)]).await;
        drop(alerts);

        let (alerts, recorder) = engine(&pool).await;
        // The old sample of / is still known to be old after the restart.
        feed(&alerts, "web-01", t0, &[("/", 300, 0.1)]).await;
        assert_eq!(alerts.stats().out_of_order, 1);
        // /var's timer resumes: 300 s after its start, it fires. /data comes
        // back after more than max_gap, so its timer restarts.
        feed(&alerts, "web-01", t0, &[("/var", 300, 0.9), ("/data", 1000, 0.9)]).await;
        let open: Vec<_> = incidents(&pool).await.into_iter().filter(|i| i.state == "open").collect();
        assert_eq!(open.iter().map(|i| i.instance.as_str()).collect::<Vec<_>>(), ["/", "/var"]);
        // / resolves on the incident opened before the restart.
        feed(&alerts, "web-01", t0, &[("/", 360, 0.1)]).await;
        let all = incidents(&pool).await;
        assert_eq!(all.len(), 2, "no duplicate incident");
        assert_eq!(all[0].state, "resolved");
        assert_eq!(events(&pool, all[0].id).await, [event("opened", Some("warning")), event("resolved", None)]);
        assert_eq!(
            *recorder.0.lock().unwrap(),
            [("/var".to_string(), Transition::Opened(Severity::Warning)), ("/".to_string(), Transition::Resolved { from: Severity::Warning })]
        );
    }

    #[sqlx::test]
    async fn hourly_checks_still_open_incidents(pool: PgPool) {
        // The built-in disk threshold: over 85 % for 5 minutes (ADR-0097).
        let paris = site(&pool, "paris").await;
        let lyon = site(&pool, "lyon").await;
        server(&pool, "web-01", paris).await;
        server(&pool, "app-01", lyon).await;
        sqlx::query("UPDATE sites SET check_interval_ms = 3600000 WHERE id = $1").bind(paris).execute(&pool).await.unwrap();
        let (alerts, recorder) = engine(&pool).await;
        let hour = 3_600;
        let t0 = Timestamp::now().as_millisecond() - 5 * hour * S;
        let hourly = [("/", 0, 0.9), ("/", hour, 0.9)];
        feed(&alerts, "web-01", t0, &hourly).await;
        feed(&alerts, "app-01", t0, &hourly).await;
        // Paris checks hourly: the second bad sample opens it. Lyon checks
        // every minute, so an hour without samples restarts its timer.
        let open: Vec<_> = recorder.0.lock().unwrap().clone();
        assert_eq!(open, [("/".to_string(), Transition::Opened(Severity::Warning))]);
        assert_eq!(incidents(&pool).await.len(), 1);

        // Lyon moves to hourly checks: the engine reloads on the sensor
        // revision, not only on the thresholds'.
        sqlx::query("UPDATE sites SET check_interval_ms = 3600000 WHERE id = $1").bind(lyon).execute(&pool).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        feed(&alerts, "app-01", t0, &[("/", 3 * hour, 0.9), ("/", 4 * hour, 0.9)]).await;
        assert_eq!(incidents(&pool).await.len(), 2);
    }

    #[sqlx::test]
    async fn removing_a_threshold_resolves_its_incidents(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let web = server(&pool, "web-01", paris).await;
        let row = threshold(&pool, (None, Some(web)), Some("/tmp"), Some(0.5), 0, true).await;
        let (alerts, _) = engine(&pool).await;
        feed(&alerts, "web-01", base(), &[("/tmp", 0, 0.6), ("/", 0, 0.9)]).await;
        assert_eq!(incidents(&pool).await.len(), 1);
        // Muting /tmp brings it back to the instance-wide default, which
        // 0.6 does not cross.
        sqlx::query("UPDATE thresholds SET enabled = false WHERE id = $1").bind(row).execute(&pool).await.unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while incidents(&pool).await[0].state == "open" {
            assert!(tokio::time::Instant::now() < deadline, "never resolved");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let id = incidents(&pool).await[0].id;
        let reason: serde_json::Value = sqlx::query_scalar(
            "SELECT details FROM incident_events WHERE incident_id = $1 AND kind = 'resolved'",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(reason["reason"], "threshold_removed");
        // The pending timer of / is untouched: its threshold is still there.
        assert_eq!(alert_states(&pool).await, 1);
    }
}
