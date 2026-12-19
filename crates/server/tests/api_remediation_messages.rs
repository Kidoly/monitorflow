//! Writing to the AI on a remediation incident through the API (ADR-0223)
//! against a real PostgreSQL: who may, what is refused, what the chain
//! records and how an incident handed over reopens. The loop reading the
//! message is in `remediation_loop.rs`. Ignored without `DATABASE_URL`.

mod api_support;

use api_support::{login, send_with};
use axum::http::StatusCode;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::{ApiSettings, Role};
use monitorflow_server::remediation::audit::{self, IncidentState, NewEvent, NewIncident};
use monitorflow_server::remediation::runner::store;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

const SECRET: &str = "AKIAIOSFODNN7EXAMPLE";

/// Marks every test in the block as ignored when `DATABASE_URL` is unset.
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

/// A user with one role on `site`, or on everything, signed in.
async fn session(pool: &PgPool, username: &str, role: Role, site: Option<Uuid>) -> String {
    let scope = site.map_or(GrantScope::Global, GrantScope::Site);
    login(pool, username, role, scope).await
}

/// Writes `body` on `incident` as `cookie`, with AI remediation on or off.
async fn write(
    pool: &PgPool,
    ai: bool,
    cookie: &str,
    incident: Uuid,
    body: Value,
) -> (StatusCode, Value) {
    let mut settings = ApiSettings::default();
    settings.ai.config.enabled = ai;
    let uri = format!("/api/remediation/incidents/{incident}/messages");
    send_with(pool, settings, "POST", &uri, cookie, Some(body)).await
}

struct Setup {
    site: Uuid,
    server: Uuid,
    alert: Uuid,
    /// The alert's remediation, escalated by the AI.
    incident: Uuid,
}

/// A customer, site and server with an open disk alert whose remediation
/// the AI handed over, as the loop records it.
async fn setup(pool: &PgPool, name: &str) -> Setup {
    let customer: Uuid =
        sqlx::query_scalar("INSERT INTO customers (name) VALUES ($1) RETURNING id")
            .bind(name)
            .fetch_one(pool)
            .await
            .unwrap();
    let site: Uuid =
        sqlx::query_scalar("INSERT INTO sites (name, customer_id) VALUES ($1, $2) RETURNING id")
            .bind(name)
            .bind(customer)
            .fetch_one(pool)
            .await
            .unwrap();
    let server: Uuid = sqlx::query_scalar(
        "INSERT INTO servers (peer_id, site_id, hostname, os_family) VALUES ($1, $2, 'web-01', 'debian')
         RETURNING id",
    )
    .bind(format!("agent-{name}"))
    .bind(site)
    .fetch_one(pool)
    .await
    .unwrap();
    let alert: Uuid = sqlx::query_scalar(
        "INSERT INTO incidents (server_id, metric, instance, severity, opened_at, last_value,
                                last_value_at, peak_value, threshold)
         VALUES ($1, 'monitorflow_disk_used_ratio', '/', 'critical', now(), 0.97, now(),
                 0.97, '{\"op\": \">\", \"critical\": 0.95}')
         RETURNING id",
    )
    .bind(server)
    .fetch_one(pool)
    .await
    .unwrap();
    let incident = open(pool, server, alert).await;
    let mut tx = pool.begin().await.unwrap();
    store::transition(
        &mut tx,
        incident,
        IncidentState::Open,
        IncidentState::Running,
    )
    .await
    .unwrap();
    for event in [
        NewEvent::ai_stop(
            "mock/m",
            "the apt cache holds 2 GB",
            "escalate",
            "a person must allow it",
        ),
        NewEvent::closing(
            IncidentState::Running,
            IncidentState::Escalated,
            "the AI escalated: a person must allow it",
            "ai_escalated",
            None,
            None,
        ),
    ] {
        audit::append_in(&mut tx, incident, event).await.unwrap();
    }
    store::set_state(&mut tx, incident, IncidentState::Escalated)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    Setup {
        site,
        server,
        alert,
        incident,
    }
}

async fn open(pool: &PgPool, server: Uuid, alert: Uuid) -> Uuid {
    audit::open(
        pool,
        &NewIncident {
            server_id: server,
            alert_incident_id: Some(alert),
            metric: "monitorflow_disk_used_ratio".into(),
            instance: "/".into(),
            max_commands: 5,
            max_duration: std::time::Duration::from_secs(600),
        },
    )
    .await
    .unwrap()
}

async fn state(pool: &PgPool, incident: Uuid) -> String {
    sqlx::query_scalar("SELECT state FROM remediation_incidents WHERE id = $1")
        .bind(incident)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn messages(pool: &PgPool, incident: Uuid) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM remediation_incident_events WHERE incident_id = $1 AND kind = 'message'")
        .bind(incident)
        .fetch_one(pool)
        .await
        .unwrap()
}

db_tests! {
    #[sqlx::test]
    async fn a_message_is_redacted_and_reopens_an_escalated_incident(pool: PgPool) {
        let s = setup(&pool, "acme").await;
        let alice = session(&pool, "alice", Role::Approver, Some(s.site)).await;
        let text = format!("  go ahead and clean the apt cache; the key is aws_access_key_id {SECRET}\n");
        let (code, body) = write(&pool, true, &alice, s.incident, json!({ "text": text })).await;
        assert_eq!(code, StatusCode::CREATED, "{body}");
        assert_eq!(body["kind"], "message");
        assert_eq!(body["actor_kind"], "user");
        assert_eq!(body["payload"]["username"], "alice");
        let stored = body["payload"]["text"].as_str().unwrap();
        assert!(stored.starts_with("go ahead and clean the apt cache; the key is"), "{stored}");
        assert!(!stored.contains(SECRET) && stored.contains("REDACTED"), "{stored}");

        // Back to open with the state change by the person, chain intact.
        assert_eq!(state(&pool, s.incident).await, "open");
        let events = audit::events(&pool, s.incident).await.unwrap();
        let last = events.last().unwrap();
        assert_eq!(last.payload, json!({ "from": "escalated", "to": "open" }));
        assert_eq!((last.actor_kind.as_str(), last.actor_id.as_str()), ("user", body["actor_id"].as_str().unwrap()));
        assert_eq!(events[events.len() - 2].seq, body["seq"].as_i64().unwrap());
        assert!(audit::verify(&pool, s.incident).await.unwrap().valid);
        let closed_at: Option<monitorflow_common::time::Timestamp> =
            sqlx::query_scalar("SELECT closed_at FROM remediation_incidents WHERE id = $1")
                .bind(s.incident)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(closed_at, None);
        let logged: Value = sqlx::query_scalar("SELECT details FROM audit_log WHERE action = 'remediation.message'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(logged, json!({ "seq": body["seq"], "reopened": true }));

        // Shown with the incident's events; a second message while it is
        // open changes nothing else.
        let (code, again) = write(&pool, true, &alice, s.incident, json!({ "text": "and the journal" })).await;
        assert_eq!(code, StatusCode::CREATED, "{again}");
        assert_eq!(state(&pool, s.incident).await, "open");
        assert_eq!(messages(&pool, s.incident).await, 2);
    }

    #[sqlx::test]
    async fn writing_needs_the_approver_role_on_a_visible_incident(pool: PgPool) {
        let s = setup(&pool, "acme").await;
        let other = setup(&pool, "globex").await;
        let text = json!({ "text": "why df again?" });
        let viewer = session(&pool, "victor", Role::Viewer, Some(s.site)).await;
        let operator = session(&pool, "olga", Role::Operator, Some(s.site)).await;
        let stranger = session(&pool, "sam", Role::Approver, Some(other.site)).await;
        for cookie in [&viewer, &operator] {
            let (code, body) = write(&pool, true, cookie, s.incident, text.clone()).await;
            assert_eq!(code, StatusCode::FORBIDDEN, "{body}");
        }
        let (code, _) = write(&pool, true, &stranger, s.incident, text.clone()).await;
        assert_eq!(code, StatusCode::NOT_FOUND);
        let (code, _) = write(&pool, true, &stranger, Uuid::new_v4(), text.clone()).await;
        assert_eq!(code, StatusCode::NOT_FOUND);
        assert_eq!(messages(&pool, s.incident).await, 0);
        assert_eq!(state(&pool, s.incident).await, "escalated");
        // An administrator of everything may.
        let admin = session(&pool, "ada", Role::Administrator, None).await;
        let (code, body) = write(&pool, true, &admin, s.incident, text).await;
        assert_eq!(code, StatusCode::CREATED, "{body}");
    }

    #[sqlx::test]
    async fn bad_texts_are_refused(pool: PgPool) {
        let s = setup(&pool, "acme").await;
        let alice = session(&pool, "alice", Role::Approver, Some(s.site)).await;
        for body in [
            json!({ "text": "" }),
            json!({ "text": " \n\t " }),
            json!({ "text": "é".repeat(2001) }),
            json!({ "text": "a\u{0}b" }),
            json!({}),
            json!({ "text": "ok", "to": "ai" }),
        ] {
            let (code, answer) = write(&pool, true, &alice, s.incident, body.clone()).await;
            assert_eq!(code, StatusCode::BAD_REQUEST, "{body}: {answer}");
        }
        let (code, _) = write(&pool, true, &alice, s.incident, json!({ "text": "é".repeat(2000) })).await;
        assert_eq!(code, StatusCode::CREATED);
    }

    #[sqlx::test]
    async fn it_is_refused_where_the_ai_would_not_read_it(pool: PgPool) {
        let s = setup(&pool, "acme").await;
        let alice = session(&pool, "alice", Role::Approver, Some(s.site)).await;
        let text = json!({ "text": "go ahead" });
        let conflict = |body: &Value, words: &str| {
            assert!(body["error"].as_str().unwrap().contains(words), "{body}");
        };

        let (code, body) = write(&pool, false, &alice, s.incident, text.clone()).await;
        assert_eq!(code, StatusCode::CONFLICT);
        conflict(&body, "AI remediation is off");

        // A later attempt of the same alert is the one to write on.
        let later = open(&pool, s.server, s.alert).await;
        let (code, body) = write(&pool, true, &alice, s.incident, text.clone()).await;
        assert_eq!(code, StatusCode::CONFLICT);
        conflict(&body, "later AI remediation attempt");
        // That one waits for approval: recorded, still waiting.
        sqlx::query("UPDATE remediation_incidents SET state = 'awaiting_approval' WHERE id = $1")
            .bind(later)
            .execute(&pool)
            .await
            .unwrap();
        let (code, body) = write(&pool, true, &alice, later, text.clone()).await;
        assert_eq!(code, StatusCode::CREATED, "{body}");
        assert_eq!(state(&pool, later).await, "awaiting_approval");
        let logged: Value = sqlx::query_scalar("SELECT details FROM audit_log WHERE action = 'remediation.message'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(logged["reopened"], false);

        // Once the alert resolved, nothing is read any more.
        sqlx::query("UPDATE incidents SET state = 'resolved', resolved_at = now() WHERE id = $1")
            .bind(s.alert)
            .execute(&pool)
            .await
            .unwrap();
        let (code, body) = write(&pool, true, &alice, later, text.clone()).await;
        assert_eq!(code, StatusCode::CONFLICT);
        conflict(&body, "the alert is resolved");
        let mut tx = pool.begin().await.unwrap();
        audit::append_in(
            &mut tx,
            later,
            NewEvent::closing(IncidentState::AwaitingApproval, IncidentState::Resolved, "back to normal", "sensor_normal", None, None),
        )
        .await
        .unwrap();
        store::set_state(&mut tx, later, IncidentState::Resolved).await.unwrap();
        tx.commit().await.unwrap();
        let (code, body) = write(&pool, true, &alice, later, text).await;
        assert_eq!(code, StatusCode::CONFLICT);
        conflict(&body, "the incident is resolved");
        assert_eq!(messages(&pool, s.incident).await, 0);
        assert_eq!(messages(&pool, later).await, 1);
    }
}
