//! Incident and site endpoints against a real PostgreSQL: site scoping,
//! filters, keyset pagination and event timelines. Incidents are written
//! through the engine's store, as in production. Ignored without
//! `DATABASE_URL`.

use monitorflow_common::time::Timestamp;

use axum::http::StatusCode;
use monitorflow_server::alerting::store::{IncidentStep, Step};
use monitorflow_server::alerting::{builtin_defaults, AlertStore, SeriesKey, Severity, Transition};
use monitorflow_server::api::Role;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

const DISK: &str = "monitorflow_disk_used_ratio";
const S: i64 = 1000;
#[macro_use]
mod alert_common;

use alert_common::{call_as as call, fleet, session};

/// A fixed time in the past, so expected timestamps are easy to write.
const T0: i64 = 1_790_000_000_000;

fn rfc3339(ms: i64) -> String {
    Timestamp::from_millisecond(ms).unwrap().rfc3339_seconds()
}

/// Writes incidents the way the engine does.
struct Engine {
    store: AlertStore,
}

impl Engine {
    fn key(server: Uuid, instance: &str) -> SeriesKey {
        SeriesKey::value(server, DISK, instance)
    }

    async fn apply(
        &self,
        key: &SeriesKey,
        at: i64,
        value: f64,
        incident: IncidentStep<'_>,
        transition: Transition,
    ) {
        let step = Step {
            key,
            at,
            value: Some(value),
            incident,
            transition: Some(transition),
            reason: None,
            state: None,
        };
        self.store.apply(&step).await.unwrap();
    }

    async fn open(&self, server: Uuid, instance: &str, at: i64, severity: Severity) -> Uuid {
        let rule = builtin_defaults()
            .into_iter()
            .find(|r| r.metric == DISK)
            .unwrap();
        let key = Self::key(server, instance);
        let step = Step {
            key: &key,
            at,
            value: Some(0.9),
            incident: IncidentStep::Open {
                severity,
                rule: &rule,
            },
            transition: Some(Transition::Opened(severity)),
            reason: None,
            state: None,
        };
        self.store.apply(&step).await.unwrap().opened().unwrap().0
    }

    async fn resolve(&self, server: Uuid, instance: &str, id: Uuid, at: i64, from: Severity) {
        let key = Self::key(server, instance);
        self.apply(
            &key,
            at,
            0.5,
            IncidentStep::Resolve { id },
            Transition::Resolved { from },
        )
        .await;
    }
}

fn ids(body: &Value) -> Vec<Value> {
    body["incidents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].clone())
        .collect()
}

db_tests! {
    #[sqlx::test]
    async fn operators_resolve_an_incident_by_hand(pool: PgPool) {
        let f = fleet(&pool).await;
        let engine = Engine { store: AlertStore::new(pool.clone()) };
        let paris = engine.open(f.paris_server, "/", T0, Severity::Warning).await;
        let lyon = engine.open(f.lyon_server, "/", T0, Severity::Warning).await;
        // The engine's state of the series, firing.
        sqlx::query("INSERT INTO alert_states (server_id, metric, instance, severity, warning_since, last_sample_at) VALUES ($1, $2, '/', 'warning', now(), now())")
            .bind(f.paris_server)
            .bind(DISK)
            .execute(&pool)
            .await
            .unwrap();
        let viewer = session(&pool, "paris-viewer", Role::Viewer, Some(f.paris)).await;
        let operator = session(&pool, "alice", Role::Operator, Some(f.paris)).await;
        let resolve = |id: Uuid| format!("/api/incidents/{id}/resolve");
        // As for acknowledging: read-only 403, another site's or unknown 404.
        let (status, body) = call(&pool, &viewer, "POST", &resolve(paris), Some(json!({}))).await;
        assert_eq!((status, &body["code"]), (StatusCode::FORBIDDEN, &json!("forbidden")));
        for id in [lyon, Uuid::new_v4()] {
            let (status, _) = call(&pool, &operator, "POST", &resolve(id), Some(json!({}))).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
        }
        let (status, body) = call(&pool, &operator, "POST", &resolve(paris), Some(json!({ "note": "x" }))).await;
        assert_eq!((status, &body["code"]), (StatusCode::BAD_REQUEST, &json!("invalid")));

        let (status, body) = call(&pool, &operator, "POST", &resolve(paris), Some(json!({}))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (_, detail) = call(&pool, &operator, "GET", &format!("/api/incidents/{paris}"), None).await;
        assert_eq!(body, detail, "the answer is the incident as GET returns it");
        assert_eq!((&body["state"], body["resolved_at"].is_string()), (&json!("resolved"), true));
        assert_eq!(body["can_acknowledge"], false);
        let last = body["events"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(
            (&last["kind"], &last["severity"], &last["value"], &last["details"]),
            (&json!("resolved"), &Value::Null, &Value::Null, &json!({ "reason": "manual", "by": "alice" }))
        );
        // The engine judges the series again from OK.
        let states: i64 = sqlx::query_scalar("SELECT count(*) FROM alert_states").fetch_one(&pool).await.unwrap();
        assert_eq!(states, 0);
        // Told like a resolution by the engine, with why.
        let told: Vec<(String, Option<String>)> = sqlx::query_as(
            "SELECT event, details -> 'incident' ->> 'reason' FROM notification_outbox
             WHERE details -> 'incident' ->> 'id' = $1::text ORDER BY id",
        )
        .bind(paris)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(told.last().unwrap(), &("incident.resolved".to_owned(), Some("manual".to_owned())));
        let audited: Vec<(String, String)> = sqlx::query_as(
            "SELECT a.target_id, u.username FROM audit_log a JOIN users u ON u.id::text = a.actor_id
             WHERE a.action = 'incident.resolve'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(audited, [(paris.to_string(), "alice".to_owned())]);

        let (status, body) = call(&pool, &operator, "POST", &resolve(paris), Some(json!({}))).await;
        assert_eq!(
            (status, body),
            (StatusCode::CONFLICT, json!({ "error": "This incident is already resolved.", "code": "already_resolved" }))
        );
    }

    #[sqlx::test]
    async fn viewers_see_their_sites_only(pool: PgPool) {
        let f = fleet(&pool).await;
        let engine = Engine { store: AlertStore::new(pool.clone()) };
        let paris = engine.open(f.paris_server, "/", T0, Severity::Warning).await;
        let lyon = engine.open(f.lyon_server, "/", T0, Severity::Critical).await;
        // A second Paris server with no incident.
        sqlx::query("INSERT INTO servers (peer_id, site_id, hostname, os_family) VALUES ('agent-paris-2', $1, 'web-2', 'debian')")
            .bind(f.paris)
            .execute(&pool)
            .await
            .unwrap();
        let viewer = session(&pool, "paris-viewer", Role::Viewer, Some(f.paris)).await;

        let (status, body) = call(&pool, &viewer, "GET", "/api/incidents", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(ids(&body), [json!(paris)]);
        assert_eq!(body["next_cursor"], Value::Null);
        let incident = &body["incidents"][0];
        assert_eq!(incident["site_name"], "paris");
        assert_eq!(incident["hostname"], "agent-paris");
        assert_eq!(incident["threshold"]["critical"], 0.95);
        assert_eq!(incident["reason"], "90% used is above the warning limit of 85%");
        for uri in [
            format!("/api/incidents?site_id={}", f.lyon),
            format!("/api/incidents?server_id={}", f.lyon_server),
        ] {
            let (status, body) = call(&pool, &viewer, "GET", &uri, None).await;
            assert_eq!((status, ids(&body).len()), (StatusCode::OK, 0), "{uri}");
        }
        for uri in [format!("/api/incidents/{lyon}"), format!("/api/incidents/{}", Uuid::new_v4()), "/api/incidents/x".into()] {
            let (status, body) = call(&pool, &viewer, "GET", &uri, None).await;
            assert_eq!((status, body), (StatusCode::NOT_FOUND, json!({ "error": "not found", "code": "not_found" })), "{uri}");
        }
        let (status, _) = call(&pool, &viewer, "GET", &format!("/api/incidents/{paris}"), None).await;
        assert_eq!(status, StatusCode::OK);

        let (status, body) = call(&pool, &viewer, "GET", "/api/sites", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, json!({ "sites": [{ "id": f.paris, "name": "paris", "server_count": 2, "online_count": 0, "relay_count": 0,
            "customer_id": "00000000-0000-0000-0000-000000000001", "customer_name": "default", "agent_auto_update": null, "agent_auto_update_effective": true, "offline_alerts": true }] }));
        let admin = session(&pool, "admin", Role::Administrator, None).await;
        let (_, body) = call(&pool, &admin, "GET", "/api/sites", None).await;
        let names: Vec<_> = body["sites"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["lyon", "paris"]);
        let (_, body) = call(&pool, &admin, "GET", "/api/incidents", None).await;
        assert_eq!(ids(&body).len(), 2);

        // The fleet overview counts open incidents per server.
        let (_, body) = call(&pool, &viewer, "GET", "/api/servers", None).await;
        let counts: Vec<_> = body["servers"].as_array().unwrap().iter()
            .map(|s| (s["hostname"].as_str().unwrap(), s["open_incidents"].as_i64().unwrap()))
            .collect();
        assert_eq!(counts, [("agent-paris", 1), ("web-2", 0)]);
        engine.resolve(f.paris_server, "/", paris, T0 + 60 * S, Severity::Warning).await;
        let (_, body) = call(&pool, &viewer, "GET", "/api/servers", None).await;
        assert_eq!(body["servers"][0]["open_incidents"], 0);
    }

    #[sqlx::test]
    async fn an_incident_says_which_check_it_is_about(pool: PgPool) {
        let f = fleet(&pool).await;
        // The server's own check wins over its site's of the same name, and
        // a longer name over a shorter one.
        for (site, server, name, params) in [
            (Some(f.paris), None, "http", json!({ "url": "https://site.example.com" })),
            (None, Some(f.paris_server), "http",
             json!({ "url": "https://alice:pw@my-shop.example.com/health?key=x", "password": "pw" })),
            (None, Some(f.paris_server), "http_api", json!({ "url": "https://api.example.com" })),
            (None, Some(f.lyon_server), "http_api", json!({ "url": "https://lyon.example.com" })),
        ] {
            sqlx::query(
                "INSERT INTO sensor_configs (site_id, server_id, kind, name, instance, interval_ms, params)
                 VALUES ($1, $2, 'http', $3, '', 60000, $4)",
            )
            .bind(site).bind(server).bind(name).bind(params)
            .execute(&pool).await.unwrap();
        }
        let mut opened = Vec::new();
        for metric in ["monitorflow_http_up", "monitorflow_http_api_up", "monitorflow_port_80_up"] {
            opened.push(sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO incidents (server_id, metric, instance, severity, opened_at, last_value,
                                        last_value_at, peak_value, threshold)
                 VALUES ($1, $2, '', 'critical', now(), 0, now(), 0, '{}') RETURNING id",
            )
            .bind(f.paris_server).bind(metric).fetch_one(&pool).await.unwrap());
        }
        let viewer = session(&pool, "viewer", Role::Viewer, Some(f.paris)).await;
        let mut checks = Vec::new();
        for id in opened {
            let (status, body) = call(&pool, &viewer, "GET", &format!("/api/incidents/{id}"), None).await;
            assert_eq!(status, StatusCode::OK);
            checks.push(body["check"].clone());
        }
        // Without the credentials of the URL, nor any other setting.
        assert_eq!(checks[0], json!({ "kind": "http", "name": "http", "probe": null,
            "params": { "url": "https://my-shop.example.com/health" } }));
        assert_eq!(checks[1]["params"]["url"], "https://api.example.com");
        assert_eq!(checks[2], Value::Null);
        let (_, body) = call(&pool, &viewer, "GET", "/api/incidents", None).await;
        assert_eq!(body["incidents"].as_array().unwrap().iter().filter(|i| i["check"].is_object()).count(), 2);
    }

    #[sqlx::test]
    async fn filters_and_pages_put_open_incidents_first(pool: PgPool) {
        let f = fleet(&pool).await;
        let engine = Engine { store: AlertStore::new(pool.clone()) };
        let server = f.paris_server;
        // Opened at T0 + i minutes; even ones resolved 30 s later.
        let mut all = Vec::new();
        for i in 0..6 {
            let instance = format!("/m{i}");
            let severity = if i % 3 == 0 { Severity::Critical } else { Severity::Warning };
            let at = T0 + i * 60 * S;
            let id = engine.open(server, &instance, at, severity).await;
            if i % 2 == 0 {
                engine.resolve(server, &instance, id, at + 30 * S, severity).await;
            }
            all.push(id);
        }
        engine.open(f.lyon_server, "/", T0, Severity::Warning).await;
        let operator = session(&pool, "op", Role::Operator, Some(f.paris)).await;
        let get = |query: String| {
            let (pool, operator) = (pool.clone(), operator.clone());
            async move {
                let (status, body) = call(&pool, &operator, "GET", &format!("/api/incidents{query}"), None).await;
                assert_eq!(status, StatusCode::OK, "{query}: {body}");
                body
            }
        };
        let id = |i: usize| json!(all[i]);
        // Open (5, 3, 1) newest first, then resolved (4, 2, 0).
        assert_eq!(ids(&get(String::new()).await), [id(5), id(3), id(1), id(4), id(2), id(0)]);
        assert_eq!(ids(&get("?state=resolved".into()).await), [id(4), id(2), id(0)]);
        assert_eq!(ids(&get("?state=open&severity=warning".into()).await), [id(5), id(1)]);
        assert_eq!(ids(&get("?severity=critical".into()).await), [id(3), id(0)]);
        assert_eq!(ids(&get(format!("?server_id={server}&site_id={}", f.paris)).await).len(), 6);
        // Active during [T0 + 2 min, T0 + 3 min]: opened by its end and
        // not resolved before its start.
        let range = format!("?from={}&to={}", rfc3339(T0 + 120 * S), rfc3339(T0 + 180 * S));
        assert_eq!(ids(&get(range).await), [id(3), id(1), id(2)]);

        // Pages of 2 walk the same order without repeats.
        let mut walked = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let query = match &cursor { Some(c) => format!("?limit=2&cursor={c}"), None => "?limit=2".into() };
            let body = get(query).await;
            assert!(ids(&body).len() <= 2);
            walked.extend(ids(&body));
            match body["next_cursor"].as_str() { Some(c) => cursor = Some(c.to_owned()), None => break }
        }
        assert_eq!(walked, ids(&get(String::new()).await));
        let body = get("?state=open&limit=3".into()).await;
        assert_eq!(body["next_cursor"], Value::Null);

        for (query, expected) in [
            ("?limit=0", "limit must be between 1 and 500"),
            ("?limit=501", "limit must be between 1 and 500"),
            ("?cursor=nope", "invalid cursor"),
            ("?state=closed", "state"),
            ("?server_id=12", "server_id"),
            ("?from=yesterday", "from"),
            ("?order=asc", "order"),
        ] {
            let (status, body) = call(&pool, &operator, "GET", &format!("/api/incidents{query}"), None).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
            assert!(body["error"].as_str().unwrap().contains(expected), "{query}: {body}");
        }
        let query = format!("/api/incidents?from={}&to={}", rfc3339(T0 + S), rfc3339(T0));
        let (status, body) = call(&pool, &operator, "GET", &query, None).await;
        assert_eq!((status, body["error"].as_str()), (StatusCode::BAD_REQUEST, Some("from must not be after to")));
    }

    #[sqlx::test]
    async fn details_carry_the_timeline_in_order(pool: PgPool) {
        let f = fleet(&pool).await;
        let engine = Engine { store: AlertStore::new(pool.clone()) };
        let server = f.paris_server;
        let key = Engine::key(server, "/");
        let id = engine.open(server, "/", T0, Severity::Warning).await;
        let (w, c) = (Severity::Warning, Severity::Critical);
        engine.apply(&key, T0 + 60 * S, 0.97, IncidentStep::Update { id, severity: c, peak: 0.97 }, Transition::Escalated { from: w, to: c }).await;
        engine.apply(&key, T0 + 120 * S, 0.9, IncidentStep::Update { id, severity: w, peak: 0.97 }, Transition::Deescalated { from: c, to: w }).await;
        engine.resolve(server, "/", id, T0 + 180 * S, w).await;
        let viewer = session(&pool, "viewer", Role::Viewer, Some(f.paris)).await;

        let (status, body) = call(&pool, &viewer, "GET", &format!("/api/incidents/{id}"), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["id"], json!(id));
        assert_eq!(body["state"], "resolved");
        assert_eq!(body["severity"], "warning");
        assert_eq!(body["peak_value"], 0.97);
        assert_eq!(body["reason"], "Peaked at 97% used, above the warning limit of 85%");
        assert_eq!(body["opened_at"], rfc3339(T0));
        assert_eq!(body["resolved_at"], rfc3339(T0 + 180 * S));
        let events: Vec<_> = body["events"].as_array().unwrap().iter()
            .map(|e| (e["kind"].as_str().unwrap(), e["severity"].clone(), e["value"].clone(), e["occurred_at"].as_str().unwrap().to_owned()))
            .collect();
        assert_eq!(
            events,
            [
                ("opened", json!("warning"), json!(0.9), rfc3339(T0)),
                ("escalated", json!("critical"), json!(0.97), rfc3339(T0 + 60 * S)),
                ("deescalated", json!("warning"), json!(0.9), rfc3339(T0 + 120 * S)),
                ("resolved", Value::Null, json!(0.5), rfc3339(T0 + 180 * S)),
            ]
        );
        assert_eq!(body["events"][0]["details"], json!({}));
    }
}
