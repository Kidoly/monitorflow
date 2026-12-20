//! Thresholds, incidents and alert states in PostgreSQL (ADR-0017):
//! precedence of threshold rows, one open incident under concurrency and
//! the state reloaded at start.

use monitorflow_server::alerting::store::{Applied, IncidentStep, Step};
use monitorflow_server::alerting::{AlertStore, SeriesKey, SeriesState, Severity, Transition};
use sqlx::PgPool;

#[macro_use]
mod alert_common;

use alert_common::{base, event, events, incidents, server, site, threshold, DISK, S};

db_tests! {
    #[sqlx::test]
    async fn server_rows_override_site_rows_which_override_defaults(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let web = server(&pool, "web-01", paris).await;
        server(&pool, "db-01", paris).await;
        let store = AlertStore::new(pool.clone());
        assert!(store.load_rules("nobody").await.unwrap().is_none());

        let defaults = store.load_rules("web-01").await.unwrap().unwrap();
        assert_eq!((defaults.server_id, defaults.revision), (web, 0));
        assert_eq!(defaults.rules.lookup(DISK, "/").unwrap().warning, Some(0.85));

        threshold(&pool, (Some(paris), None), None, Some(0.7), 60, true).await;
        threshold(&pool, (Some(paris), None), Some("/boot"), None, 0, false).await;
        threshold(&pool, (None, Some(web)), None, Some(0.6), 30, true).await;
        let web_rules = store.load_rules("web-01").await.unwrap().unwrap();
        let db_rules = store.load_rules("db-01").await.unwrap().unwrap();
        let rule = web_rules.rules.lookup(DISK, "/").unwrap();
        assert_eq!((rule.warning, rule.duration_s), (Some(0.6), 30));
        assert_eq!(db_rules.rules.lookup(DISK, "/").unwrap().warning, Some(0.7));
        // The site mutes /boot for every server, whatever the instance-wide row.
        assert!(web_rules.rules.lookup(DISK, "/boot").is_none());
        assert!(db_rules.rules.lookup(DISK, "/boot").is_none());
        assert!(web_rules.revision > defaults.revision);
        let revisions = store.revisions(&[web]).await.unwrap();
        assert_eq!(revisions, [(web, web_rules.revision)]);
    }

    #[sqlx::test]
    async fn concurrent_opens_share_one_incident(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let web = server(&pool, "web-01", paris).await;
        let store = AlertStore::new(pool.clone());
        let rule = store.load_rules("web-01").await.unwrap().unwrap().rules.lookup(DISK, "/").unwrap().clone();
        let key = SeriesKey::value(web, DISK, "/");
        let state = SeriesState { firing: Some(Severity::Warning), warning_since: Some(0), critical_since: None, last_at: Some(base()) };
        let opens = (0..8).map(|i| {
            let (store, key, rule, state) = (store.clone(), key.clone(), rule.clone(), state.clone());
            tokio::spawn(async move {
                let step = Step {
                    key: &key,
                    at: base() + i,
                    value: Some(0.9 + i as f64 / 100.0),
                    incident: IncidentStep::Open { severity: Severity::Warning, rule: &rule },
                    transition: Some(Transition::Opened(Severity::Warning)),
                    reason: None,
                    state: Some(&state),
                };
                store.apply(&step).await.unwrap().opened().unwrap()
            })
        });
        let mut ids = Vec::new();
        for open in opens.collect::<Vec<_>>() {
            ids.push(open.await.unwrap().0);
        }
        ids.dedup();
        assert_eq!(ids.len(), 1, "{ids:?}");
        let all = incidents(&pool).await;
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].peak_value, 0.97);
        // Only the writer that inserted the row recorded its opening.
        assert_eq!(events(&pool, ids[0]).await, [event("opened", Some("warning"))]);
    }

    #[sqlx::test]
    async fn stored_states_and_open_incidents_reload(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let web = server(&pool, "web-01", paris).await;
        let store = AlertStore::new(pool.clone());
        let rule = store.load_rules("web-01").await.unwrap().unwrap().rules.lookup(DISK, "/").unwrap().clone();
        let t0 = base();
        let key = |instance: &str| SeriesKey::value(web, DISK, instance);
        let (root, var) = (key("/"), key("/var"));
        // / fires warning with a pending critical timer; /var is pending.
        let firing = SeriesState { firing: Some(Severity::Warning), warning_since: Some(t0), critical_since: Some(t0 + 60 * S), last_at: Some(t0 + 300 * S) };
        let step = Step {
            key: &root,
            at: t0 + 300 * S,
            value: Some(0.96),
            incident: IncidentStep::Open { severity: Severity::Warning, rule: &rule },
            transition: Some(Transition::Opened(Severity::Warning)),
            reason: None,
            state: Some(&firing),
        };
        let (id, peak) = store.apply(&step).await.unwrap().opened().unwrap();
        assert_eq!(peak, 0.96);
        let update = Step { at: t0 + 360 * S, value: Some(0.94), incident: IncidentStep::Update { id, severity: Severity::Warning, peak }, transition: None, state: None, ..step };
        assert_eq!(store.apply(&update).await.unwrap(), Applied::Written(None));
        let pending = SeriesState { warning_since: Some(t0), last_at: Some(t0), ..SeriesState::default() };
        store.apply(&Step { key: &var, at: t0, value: Some(0.9), incident: IncidentStep::None, transition: None, reason: None, state: Some(&pending) }).await.unwrap();

        let mut stored = store.load_states().await.unwrap();
        stored.sort_by(|a, b| a.key.cmp(&b.key));
        assert_eq!(stored.len(), 2);
        assert_eq!((&stored[0].key, stored[0].incident), (&root, Some((id, 0.96))));
        // The last sample time is the incident's last value, newer than the row.
        assert_eq!(stored[0].state, SeriesState { last_at: Some(t0 + 360 * S), ..firing });
        assert_eq!((&stored[1].key, &stored[1].state, stored[1].incident), (&var, &pending, None));

        // Resolving without a sample keeps the last value; an OK state
        // deletes the row.
        let ok = SeriesState::default();
        let resolve = Step { key: &root, at: t0, value: None, incident: IncidentStep::Resolve { id }, transition: Some(Transition::Resolved { from: Severity::Warning }), reason: Some("threshold_removed"), state: Some(&ok) };
        store.apply(&resolve).await.unwrap();
        let all = incidents(&pool).await;
        assert_eq!((all[0].state.as_str(), all[0].last_value), ("resolved", 0.94));
        assert_eq!(events(&pool, id).await, [event("opened", Some("warning")), event("resolved", None)]);
        let stored = store.load_states().await.unwrap();
        assert_eq!(stored.iter().map(|s| &s.key).collect::<Vec<_>>(), [&var]);
    }
}
