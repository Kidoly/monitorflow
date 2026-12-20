//! The approval queue and the remediation audit log against a real
//! PostgreSQL (ADR-0045): listing, approving, editing, rejecting, double
//! decisions, deadlines, roles and scoping. Parked incidents are written
//! the way the loop writes them. Ignored without `DATABASE_URL`.

mod api_support;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use monitorflow_common::time::Timestamp;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::{self, ApiSettings, ApiState, Role};
use monitorflow_server::grpc::Registry;
use monitorflow_server::remediation::audit::{self, IncidentState, NewEvent, NewIncident};
use monitorflow_server::remediation::risk::{classify_for, RuleSet, Shell};
use monitorflow_server::remediation::runner::store;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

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

async fn send(pool: &PgPool, request: Request<Body>) -> (StatusCode, Value, Option<String>) {
    let app = api::router(ApiState::new(
        pool.clone(),
        Registry::default(),
        ApiSettings::default(),
    ));
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let cookie = response
        .headers()
        .get("set-cookie")
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_owned());
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, body, cookie)
}

/// A user with one role on `customer`, `site` or globally, logged in.
async fn session(
    pool: &PgPool,
    username: &str,
    role: Role,
    customer: Option<Uuid>,
    site: Option<Uuid>,
) -> String {
    let scope = match (customer, site) {
        (_, Some(site)) => GrantScope::Site(site),
        (Some(customer), None) => GrantScope::Customer(customer),
        (None, None) => GrantScope::Global,
    };
    api_support::login(pool, username, role, scope).await
}

async fn user_id(pool: &PgPool, username: &str) -> Uuid {
    sqlx::query_scalar("SELECT id FROM users WHERE username = $1")
        .bind(username)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn get(pool: &PgPool, cookie: &str, uri: &str) -> (StatusCode, Value) {
    api_support::send(pool, "GET", uri, cookie, None).await
}

async fn post(pool: &PgPool, cookie: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    api_support::send(pool, "POST", uri, cookie, Some(body)).await
}

struct Tenant {
    customer: Uuid,
    sites: Vec<Uuid>,
    servers: Vec<Uuid>,
}

/// A customer with two sites of one server each.
async fn tenant(pool: &PgPool, name: &str) -> Tenant {
    let customer: Uuid =
        sqlx::query_scalar("INSERT INTO customers (name) VALUES ($1) RETURNING id")
            .bind(name)
            .fetch_one(pool)
            .await
            .unwrap();
    let mut tenant = Tenant {
        customer,
        sites: Vec::new(),
        servers: Vec::new(),
    };
    for i in 0..2 {
        let site: Uuid = sqlx::query_scalar(
            "INSERT INTO sites (name, customer_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(format!("{name}-{i}"))
        .bind(customer)
        .fetch_one(pool)
        .await
        .unwrap();
        let server: Uuid = sqlx::query_scalar(
            "INSERT INTO servers (peer_id, site_id, hostname, os_family)
             VALUES ($1, $2, $1, 'debian') RETURNING id",
        )
        .bind(format!("agent-{name}-{i}"))
        .bind(site)
        .fetch_one(pool)
        .await
        .unwrap();
        tenant.sites.push(site);
        tenant.servers.push(server);
    }
    tenant
}

/// An incident on `server` parked on `command`, as the loop parks it.
/// Returns the incident and the pending command.
async fn park(pool: &PgPool, server: Uuid, command: &str, max_duration: Duration) -> (Uuid, Uuid) {
    let incident = audit::open(
        pool,
        &NewIncident {
            server_id: server,
            alert_incident_id: None,
            metric: "monitorflow_disk_used_ratio".into(),
            instance: "/var".into(),
            max_commands: 5,
            max_duration,
        },
    )
    .await
    .unwrap();
    let mut tx = pool.begin().await.unwrap();
    store::transition(
        &mut tx,
        incident,
        IncidentState::Open,
        IncidentState::Running,
    )
    .await
    .unwrap();
    audit::append_in(
        &mut tx,
        incident,
        NewEvent::context_sent(
            "mock/m",
            json!({ "rendered": "BIG CONTEXT", "redactions": {} }),
        ),
    )
    .await
    .unwrap();
    let proposal = audit::append_in(
        &mut tx,
        incident,
        NewEvent::ai_proposal("mock/m", "journal too big", "vacuum it", Some(command)),
    )
    .await
    .unwrap();
    let os_family: String = sqlx::query_scalar("SELECT os_family FROM servers WHERE id = $1")
        .bind(server)
        .fetch_one(pool)
        .await
        .unwrap();
    let decision = classify_for(Shell::of(&os_family), command, &RuleSet::default());
    audit::append_in(
        &mut tx,
        incident,
        NewEvent::classification(command, &decision),
    )
    .await
    .unwrap();
    store::insert_pending(
        &mut tx,
        incident,
        proposal.seq,
        "journal too big",
        command,
        "vacuum it",
        &decision,
    )
    .await
    .unwrap();
    store::transition(
        &mut tx,
        incident,
        IncidentState::Running,
        IncidentState::AwaitingApproval,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let pending =
        sqlx::query_scalar("SELECT id FROM remediation_pending_commands WHERE incident_id = $1")
            .bind(incident)
            .fetch_one(pool)
            .await
            .unwrap();
    (incident, pending)
}

const LOW: &str = "systemctl restart nginx";
const HIGH: &str = "apt-get autoremove -y";
const HOUR: Duration = Duration::from_secs(3600);

fn approve_uri(pending: Uuid) -> String {
    format!("/api/remediation/approvals/{pending}/approve")
}

fn reject_uri(pending: Uuid) -> String {
    format!("/api/remediation/approvals/{pending}/reject")
}

async fn kinds(pool: &PgPool, incident: Uuid) -> Vec<String> {
    audit::events(pool, incident)
        .await
        .unwrap()
        .iter()
        .map(|e| {
            serde_json::to_value(e.kind)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

async fn states(pool: &PgPool, incident: Uuid) -> (String, String) {
    sqlx::query_as(
        "SELECT i.state, p.state FROM remediation_incidents i
         JOIN remediation_pending_commands p ON p.incident_id = i.id WHERE i.id = $1",
    )
    .bind(incident)
    .fetch_one(pool)
    .await
    .unwrap()
}

db_tests! {
    #[sqlx::test]
    async fn the_queue_lists_what_each_user_may_see_and_decide(pool: PgPool) {
        let acme = tenant(&pool, "acme").await;
        let globex = tenant(&pool, "globex").await;
        let (low_incident, low) = park(&pool, acme.servers[0], LOW, HOUR).await;
        let (_, high) = park(&pool, acme.servers[1], HIGH, Duration::from_secs(600)).await;
        let (_, other) = park(&pool, globex.servers[0], LOW, HOUR).await;

        let approver = session(&pool, "approver", Role::Approver, Some(acme.customer), None).await;
        let (status, body) = get(&pool, &approver, "/api/remediation/approvals").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let items = body["approvals"].as_array().unwrap();
        // Nearest deadline first.
        let ids: Vec<&Value> = items.iter().map(|i| &i["id"]).collect();
        assert_eq!(ids, [&json!(high), &json!(low)]);
        let item = &items[1];
        assert_eq!(item["incident_id"], json!(low_incident));
        assert_eq!((item["hostname"].as_str(), item["site_name"].as_str()), (Some("agent-acme-0"), Some("acme-0")));
        assert_eq!(item["customer_name"], "acme");
        assert_eq!((item["metric"].as_str(), item["instance"].as_str()), (Some("monitorflow_disk_used_ratio"), Some("/var")));
        assert_eq!(item["command"], LOW);
        assert_eq!((item["diagnosis"].as_str(), item["reasoning"].as_str()), (Some("journal too big"), Some("vacuum it")));
        assert_eq!(item["tier"], "low_impact");
        assert_eq!(item["rule"]["source"], "builtin");
        assert!(item["reason"].as_str().is_some_and(|r| !r.is_empty()));
        assert_eq!((item["commands_run"].clone(), item["max_commands"].clone()), (json!(0), json!(5)));
        let opened: Timestamp = serde_json::from_value(item["opened_at"].clone()).unwrap();
        let deadline: Timestamp = serde_json::from_value(item["deadline"].clone()).unwrap();
        assert_eq!((deadline - opened).as_secs(), 3600);
        assert_eq!((item["can_approve"].clone(), item["can_reject"].clone()), (json!(true), json!(true)));
        assert_eq!(item["snapshots"]["available"], false);
        assert_eq!(item["snapshots"]["reason"], "disabled");
        // No Proxmox, and no storage report for a local snapshot (ADR-0094).
        assert_eq!(item["snapshots"]["detail"], "the agent has not reported its storage");
        // High impact: an approver may only reject.
        assert_eq!((items[0]["can_approve"].clone(), items[0]["can_reject"].clone()), (json!(false), json!(true)));

        let viewer = session(&pool, "viewer", Role::Viewer, None, Some(acme.sites[0])).await;
        let (_, body) = get(&pool, &viewer, "/api/remediation/approvals").await;
        let items = body["approvals"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!((items[0]["can_approve"].clone(), items[0]["can_reject"].clone()), (json!(false), json!(false)));

        let admin = session(&pool, "admin", Role::Administrator, None, None).await;
        let (_, body) = get(&pool, &admin, &format!("/api/remediation/approvals?customer_id={}", globex.customer)).await;
        assert_eq!(body["approvals"][0]["id"], json!(other));
        assert_eq!(body["approvals"].as_array().unwrap().len(), 1);
        let (_, body) = get(&pool, &admin, &format!("/api/remediation/approvals?server_id={}", acme.servers[1])).await;
        assert_eq!(body["approvals"][0]["can_approve"], true);
        let (status, _) = get(&pool, &admin, "/api/remediation/approvals?state=pending").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[sqlx::test]
    async fn an_approval_resumes_the_incident_once(pool: PgPool) {
        let acme = tenant(&pool, "acme").await;
        let (incident, pending) = park(&pool, acme.servers[0], LOW, HOUR).await;
        let approver = session(&pool, "approver", Role::Approver, None, Some(acme.sites[0])).await;
        let (status, body) = post(&pool, &approver, &approve_uri(pending), json!({})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, json!({
            "id": pending, "incident_id": incident, "state": "approved", "command": LOW, "edited": false,
        }));
        let events = audit::events(&pool, incident).await.unwrap();
        let tail: Vec<_> = events.iter().rev().take(2).collect();
        let me = user_id(&pool, "approver").await;
        assert_eq!(serde_json::to_value(tail[1].kind).unwrap(), "approval");
        assert_eq!(tail[1].payload, json!({ "command": LOW, "tier": "low_impact" }));
        assert_eq!((tail[1].actor_kind.as_str(), tail[1].actor_id.clone()), ("user", me.to_string()));
        assert_eq!(tail[0].payload, json!({ "from": "awaiting_approval", "to": "running" }));
        assert_eq!(tail[0].actor_id, me.to_string());
        assert_eq!(states(&pool, incident).await, ("running".into(), "approved".into()));
        let decided_by: Option<Uuid> = sqlx::query_scalar(
            "SELECT decided_by FROM remediation_pending_commands WHERE id = $1",
        )
        .bind(pending)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(decided_by, Some(me));
        assert!(audit::verify(&pool, incident).await.unwrap().valid);
        let audited: (String, String, Value) = sqlx::query_as(
            "SELECT action, target_id, details FROM audit_log WHERE action LIKE 'remediation.%'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(audited.0, "remediation.approve");
        assert_eq!(audited.1, incident.to_string());
        assert_eq!(audited.2, json!({ "pending_command_id": pending, "tier": "low_impact", "edited": false }));

        // Second decisions conflict and write nothing.
        let before = kinds(&pool, incident).await;
        let (status, body) = post(&pool, &approver, &approve_uri(pending), json!({})).await;
        assert_eq!((status, body), (StatusCode::CONFLICT, json!({ "error": "the command is no longer pending", "code": "conflict" })));
        let (status, _) = post(&pool, &approver, &reject_uri(pending), json!({ "reason": "late" })).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(kinds(&pool, incident).await, before);
        // And the queue no longer lists it.
        let (_, body) = get(&pool, &approver, "/api/remediation/approvals").await;
        assert_eq!(body["approvals"], json!([]));
    }

    #[sqlx::test]
    async fn concurrent_decisions_let_one_through(pool: PgPool) {
        let acme = tenant(&pool, "acme").await;
        let (incident, pending) = park(&pool, acme.servers[0], LOW, HOUR).await;
        let a = session(&pool, "a", Role::Approver, None, None).await;
        let b = session(&pool, "b", Role::Approver, None, None).await;
        let (approve, reject) = (approve_uri(pending), reject_uri(pending));
        let (first, second) = tokio::join!(
            post(&pool, &a, &approve, json!({})),
            post(&pool, &b, &reject, json!({ "reason": "no" })),
        );
        let mut statuses = [first.0, second.0];
        statuses.sort();
        assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
        let kinds = kinds(&pool, incident).await;
        let decisions = kinds.iter().filter(|k| *k == "approval" || *k == "rejection").count();
        assert_eq!(decisions, 1);
        assert!(audit::verify(&pool, incident).await.unwrap().valid);
    }

    #[sqlx::test]
    async fn edits_are_recorded_and_classified_again(pool: PgPool) {
        let acme = tenant(&pool, "acme").await;
        let (incident, pending) = park(&pool, acme.servers[0], LOW, HOUR).await;
        let approver = session(&pool, "approver", Role::Approver, Some(acme.customer), None).await;
        for (command, status) in [
            ("", StatusCode::BAD_REQUEST),
            ("rm -rf --no-preserve-root /", StatusCode::BAD_REQUEST),
            // Editing into a high-impact command needs an administrator.
            (HIGH, StatusCode::FORBIDDEN),
        ] {
            let (got, body) = post(&pool, &approver, &approve_uri(pending), json!({ "command": command })).await;
            assert_eq!(got, status, "{command}: {body}");
        }
        let (_, body) = post(&pool, &approver, &approve_uri(pending), json!({ "command": "x".repeat(4097) })).await;
        assert_eq!(body["error"], "command must be at most 4096 bytes");
        let (status, body) = post(&pool, &approver, &approve_uri(pending), json!({ "command": "rm -rf --no-preserve-root /" })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body["error"].as_str().unwrap().starts_with("the edited command is forbidden"), "{body}");
        assert_eq!(states(&pool, incident).await, ("awaiting_approval".into(), "pending".into()));

        let edited = "systemctl reload nginx";
        let (status, body) = post(&pool, &approver, &approve_uri(pending), json!({ "command": edited })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!((body["command"].as_str(), body["edited"].as_bool()), (Some(edited), Some(true)));
        let events = audit::events(&pool, incident).await.unwrap();
        let n = events.len();
        assert_eq!(kinds(&pool, incident).await[n - 3..], ["edit", "approval", "state_change"]);
        assert_eq!(events[n - 3].payload, json!({ "original": LOW, "edited": edited }));
        assert_eq!(events[n - 2].payload, json!({ "command": edited, "tier": "low_impact" }));

        // An unchanged "edit" is a plain approval.
        let (_, same) = park(&pool, acme.servers[0], LOW, HOUR).await;
        let (_, body) = post(&pool, &approver, &approve_uri(same), json!({ "command": LOW })).await;
        assert_eq!(body["edited"], false);
    }

    #[sqlx::test]
    async fn an_unedited_command_is_classified_again(pool: PgPool) {
        let acme = tenant(&pool, "acme").await;
        let approver = session(&pool, "approver", Role::Approver, Some(acme.customer), None).await;
        // Parked as low impact under an allow rule removed since.
        let (incident, pending) = park(&pool, acme.servers[0], HIGH, HOUR).await;
        sqlx::query("UPDATE remediation_pending_commands SET tier = 'low_impact' WHERE id = $1")
            .bind(pending).execute(&pool).await.unwrap();
        let (status, body) = post(&pool, &approver, &approve_uri(pending), json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(states(&pool, incident).await, ("awaiting_approval".into(), "pending".into()));
        let admin = session(&pool, "admin", Role::Administrator, Some(acme.customer), None).await;
        let (status, body) = post(&pool, &admin, &approve_uri(pending), json!({})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// ADR-0084: on a Windows server, edits are classified by the
    /// PowerShell rules, the list says so, and a refusal says how to turn
    /// AI commands on there.
    #[sqlx::test]
    async fn windows_servers_use_the_powershell_rules(pool: PgPool) {
        let acme = tenant(&pool, "acme").await;
        let server = acme.servers[0];
        sqlx::query("UPDATE servers SET os_family = 'windows' WHERE id = $1")
            .bind(server)
            .execute(&pool)
            .await
            .unwrap();
        let (_, pending) = park(&pool, server, "Restart-Service W3SVC", HOUR).await;
        let approver = session(&pool, "approver", Role::Approver, Some(acme.customer), None).await;
        let (_, body) = get(&pool, &approver, "/api/remediation/approvals").await;
        let item = body["approvals"].as_array().unwrap().iter().find(|a| a["id"] == pending.to_string()).unwrap();
        assert_eq!(item["shell"], "powershell");
        assert_eq!(item["can_approve"], true);
        for (command, status) in [
            ("Stop-Service WinDefend", StatusCode::BAD_REQUEST),
            ("Remove-Item C:\\Windows -Recurse", StatusCode::BAD_REQUEST),
            // Read-only under sh, Set-Content in Windows PowerShell.
            ("sc query W3SVC", StatusCode::FORBIDDEN),
        ] {
            let (got, body) = post(&pool, &approver, &approve_uri(pending), json!({ "command": command })).await;
            assert_eq!(got, status, "{command}: {body}");
        }
        sqlx::query("UPDATE servers SET command_kinds = '{\"shell\": \"off\"}' WHERE id = $1")
            .bind(server)
            .execute(&pool)
            .await
            .unwrap();
        let (status, body) = post(&pool, &approver, &approve_uri(pending), json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(body["error"].as_str().unwrap().contains("ai-commands on"), "{body}");
        sqlx::query("UPDATE servers SET command_kinds = '{\"shell\": \"accepted\"}' WHERE id = $1")
            .bind(server)
            .execute(&pool)
            .await
            .unwrap();
        let edited = "Restart-WebAppPool DefaultAppPool";
        let (status, body) = post(&pool, &approver, &approve_uri(pending), json!({ "command": edited })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // Linux servers keep the POSIX rules.
        park(&pool, acme.servers[1], LOW, HOUR).await;
        let (_, body) = get(&pool, &approver, "/api/remediation/approvals").await;
        assert!(body["approvals"].as_array().unwrap().iter().all(|a| a["shell"] == "posix"));
    }

    #[sqlx::test]
    async fn a_rejection_needs_a_reason_and_resumes_the_incident(pool: PgPool) {
        let acme = tenant(&pool, "acme").await;
        let (incident, pending) = park(&pool, acme.servers[0], HIGH, HOUR).await;
        // Any approver may reject, whatever the tier.
        let approver = session(&pool, "approver", Role::Approver, Some(acme.customer), None).await;
        for body in [json!({}), json!({ "reason": "  " }), json!({ "reason": "x".repeat(1001) })] {
            let (status, _) = post(&pool, &approver, &reject_uri(pending), body.clone()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        }
        let (status, body) = post(&pool, &approver, &reject_uri(pending), json!({ "reason": " not during business hours " })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!((body["state"].as_str(), body["command"].as_str()), (Some("rejected"), Some(HIGH)));
        let events = audit::events(&pool, incident).await.unwrap();
        let rejection = &events[events.len() - 2];
        assert_eq!(serde_json::to_value(rejection.kind).unwrap(), "rejection");
        assert_eq!(rejection.payload, json!({ "command": HIGH, "reason": "not during business hours" }));
        assert_eq!(states(&pool, incident).await, ("running".into(), "rejected".into()));
        let action: String = sqlx::query_scalar("SELECT action FROM audit_log WHERE action LIKE 'remediation.%'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(action, "remediation.reject");
    }

    #[sqlx::test]
    async fn roles_and_sites_decide_who_decides(pool: PgPool) {
        let acme = tenant(&pool, "acme").await;
        let globex = tenant(&pool, "globex").await;
        let (_, low) = park(&pool, acme.servers[0], LOW, HOUR).await;
        let (high_incident, high) = park(&pool, acme.servers[0], HIGH, HOUR).await;

        let viewer = session(&pool, "viewer", Role::Viewer, None, None).await;
        let operator = session(&pool, "operator", Role::Operator, Some(acme.customer), None).await;
        let approver = session(&pool, "approver", Role::Approver, None, Some(acme.sites[0])).await;
        let elsewhere = session(&pool, "elsewhere", Role::Administrator, None, Some(acme.sites[1])).await;
        let foreign = session(&pool, "foreign", Role::Administrator, Some(globex.customer), None).await;
        let site_admin = session(&pool, "site-admin", Role::Administrator, None, Some(acme.sites[0])).await;

        for (who, cookie) in [("viewer", &viewer), ("operator", &operator)] {
            let (status, _) = post(&pool, cookie, &approve_uri(low), json!({})).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{who}");
            let (status, _) = post(&pool, cookie, &reject_uri(low), json!({ "reason": "no" })).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{who}");
        }
        let (status, _) = post(&pool, &approver, &approve_uri(high), json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // An administrator of another site reads the customer's other site
        // only through its own grant: here it does not read site 0 at all.
        for cookie in [&elsewhere, &foreign] {
            let (status, body) = post(&pool, cookie, &approve_uri(high), json!({})).await;
            assert_eq!((status, body), (StatusCode::NOT_FOUND, json!({ "error": "not found", "code": "not_found" })));
        }
        for uri in [approve_uri(Uuid::new_v4()), "/api/remediation/approvals/x/approve".into()] {
            let (status, _) = post(&pool, &site_admin, &uri, json!({})).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        }
        assert_eq!(states(&pool, high_incident).await.0, "awaiting_approval");
        let (status, body) = post(&pool, &site_admin, &approve_uri(high), json!({})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, _) = post(&pool, &approver, &approve_uri(low), json!({})).await;
        assert_eq!(status, StatusCode::OK);
        // Without the CSRF header, nothing is decided.
        let request = Request::post(approve_uri(low))
            .header("cookie", &approver)
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let (status, _, _) = send(&pool, request).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    /// ADR-0076: nobody approves what the agent said it would refuse, and
    /// the approval goes through once it stops refusing. Unknown is no
    /// reason to stop anyone.
    #[sqlx::test]
    async fn approvals_stop_at_what_the_agent_refuses(pool: PgPool) {
        let acme = tenant(&pool, "acme").await;
        let admin = session(&pool, "admin", Role::Administrator, None, None).await;
        let server = acme.servers[0];
        let (incident, pending) = park(&pool, server, LOW, HOUR).await;
        let report = |shell: Option<&'static str>| {
            let (pool, shell) = (pool.clone(), shell.map(|s| json!({ "shell": s })));
            async move {
                sqlx::query("UPDATE servers SET command_kinds = $2 WHERE id = $1")
                    .bind(server)
                    .bind(shell)
                    .execute(&pool)
                    .await
                    .unwrap();
            }
        };
        let (_, body) = get(&pool, &admin, "/api/remediation/approvals").await;
        assert_eq!(body["approvals"][0]["shell_acceptance"], Value::Null);

        report(Some("off")).await;
        let (_, body) = get(&pool, &admin, "/api/remediation/approvals").await;
        assert_eq!(body["approvals"][0]["shell_acceptance"], "off");
        let (status, body) = post(&pool, &admin, &approve_uri(pending), json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(body["error"].as_str().unwrap().contains("MF_ALLOW_COMMANDS=1"), "{body}");
        report(Some("unsupported")).await;
        let (status, body) = post(&pool, &admin, &approve_uri(pending), json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["error"], "this server's system does not run AI commands yet");
        assert_eq!(states(&pool, incident).await, ("awaiting_approval".into(), "pending".into()));

        // Rejecting stays possible on a refusing server.
        let (other_incident, other) = park(&pool, acme.servers[1], LOW, HOUR).await;
        sqlx::query("UPDATE servers SET command_kinds = '{\"shell\": \"off\"}' WHERE id = $1")
            .bind(acme.servers[1])
            .execute(&pool)
            .await
            .unwrap();
        let (status, _) = post(&pool, &admin, &reject_uri(other), json!({ "reason": "no" })).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(states(&pool, other_incident).await.1, "rejected");

        report(Some("accepted")).await;
        let (status, body) = post(&pool, &admin, &approve_uri(pending), json!({})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    #[sqlx::test]
    async fn an_unknown_server_can_still_be_approved(pool: PgPool) {
        let acme = tenant(&pool, "acme").await;
        let admin = session(&pool, "admin", Role::Administrator, None, None).await;
        let (_, pending) = park(&pool, acme.servers[0], LOW, HOUR).await;
        let (status, body) = post(&pool, &admin, &approve_uri(pending), json!({})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    #[sqlx::test]
    async fn decisions_after_the_deadline_or_the_incident_conflict(pool: PgPool) {
        let acme = tenant(&pool, "acme").await;
        let admin = session(&pool, "admin", Role::Administrator, None, None).await;
        let (late_incident, late) = park(&pool, acme.servers[0], LOW, Duration::from_secs(1)).await;
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let (status, body) = post(&pool, &admin, &approve_uri(late), json!({})).await;
        assert_eq!((status, body), (StatusCode::CONFLICT, json!({ "error": "the incident reached its duration limit", "code": "conflict" })));
        assert_eq!(states(&pool, late_incident).await, ("awaiting_approval".into(), "pending".into()));

        // The incident closed (its alert resolved) before the decision.
        let (closed_incident, closed) = park(&pool, acme.servers[0], LOW, HOUR).await;
        let mut tx = pool.begin().await.unwrap();
        store::close_pending(&mut tx, closed_incident, "cancelled").await.unwrap();
        store::transition(&mut tx, closed_incident, IncidentState::AwaitingApproval, IncidentState::Resolved)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let (status, _) = post(&pool, &admin, &reject_uri(closed), json!({ "reason": "no" })).await;
        assert_eq!(status, StatusCode::CONFLICT);
    }

    /// ADR-0223: a person's message restarts the count of commands and the
    /// duration, in the queue and for a decision.
    #[sqlx::test]
    async fn the_limits_count_from_the_last_message(pool: PgPool) {
        let acme = tenant(&pool, "acme").await;
        let admin = session(&pool, "admin", Role::Administrator, None, None).await;
        let (incident, pending) = park(&pool, acme.servers[0], LOW, Duration::from_secs(2)).await;
        audit::append(&pool, incident, NewEvent::command_queued(Uuid::new_v4(), "df -h")).await.unwrap();
        let (_, body) = get(&pool, &admin, "/api/remediation/approvals").await;
        assert_eq!(body["approvals"][0]["commands_run"], 1);
        tokio::time::sleep(Duration::from_millis(2100)).await;
        let (status, _) = post(&pool, &admin, &approve_uri(pending), json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT);

        let message = NewEvent::message(Uuid::new_v4(), "alice", "go ahead");
        let message = audit::append(&pool, incident, message).await.unwrap();
        let (_, body) = get(&pool, &admin, "/api/remediation/approvals").await;
        let item = &body["approvals"][0];
        assert_eq!(item["commands_run"], 0);
        let deadline: Timestamp = serde_json::from_value(item["deadline"].clone()).unwrap();
        assert_eq!((deadline - message.created_at).as_secs(), 2);
        let (status, body) = post(&pool, &admin, &approve_uri(pending), json!({})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    #[sqlx::test]
    async fn the_audit_log_reads_events_across_incidents(pool: PgPool) {
        let acme = tenant(&pool, "acme").await;
        let globex = tenant(&pool, "globex").await;
        let (a, pending) = park(&pool, acme.servers[0], LOW, HOUR).await;
        let (b, _) = park(&pool, acme.servers[1], HIGH, HOUR).await;
        let (g, _) = park(&pool, globex.servers[0], LOW, HOUR).await;
        let admin = session(&pool, "admin", Role::Administrator, None, None).await;
        let (status, _) = post(&pool, &admin, &approve_uri(pending), json!({})).await;
        assert_eq!(status, StatusCode::OK);

        let viewer = session(&pool, "viewer", Role::Viewer, Some(acme.customer), None).await;
        let (status, body) = get(&pool, &viewer, "/api/remediation/events?limit=500").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let events = body["events"].as_array().unwrap();
        // Five events per parked incident, two more for the approval.
        assert_eq!(events.len(), 5 + 5 + 2);
        assert!(events.iter().all(|e| e["incident_id"] != json!(g)));
        assert!(body["next_cursor"].is_null());
        let newest = &events[0];
        assert_eq!((newest["incident_id"].clone(), newest["kind"].as_str()), (json!(a), Some("state_change")));
        assert_eq!((newest["actor_kind"].as_str(), newest["actor_name"].as_str()), (Some("user"), Some("admin")));
        assert_eq!((newest["hostname"].as_str(), newest["site_name"].as_str()), (Some("agent-acme-0"), Some("acme-0")));
        assert_eq!(newest["hash"].as_str().unwrap().len(), 64);
        // The large texts stay in the incident detail.
        let context = events.iter().find(|e| e["kind"] == "context_sent").unwrap();
        assert_eq!(context["payload"], json!({ "model": "mock/m", "context": { "redactions": {} } }));
        assert!(context["actor_name"].is_null());

        let me = user_id(&pool, "admin").await;
        for (query, want) in [
            (format!("incident_id={b}"), 5),
            (format!("server_id={}", acme.servers[0]), 7),
            (format!("site_id={}", acme.sites[1]), 5),
            ("kind=approval".to_owned(), 1),
            ("actor_kind=ai".to_owned(), 2),
            (format!("actor_kind=user&actor_id={me}"), 2),
            ("from=2000-01-01T00:00:00Z&to=2100-01-01T00:00:00Z".to_owned(), 12),
            ("to=2000-01-01T00:00:00Z".to_owned(), 0),
            (format!("customer_id={}", globex.customer), 0),
            (format!("incident_id={g}"), 0),
        ] {
            let (status, body) = get(&pool, &viewer, &format!("/api/remediation/events?{query}")).await;
            assert_eq!(status, StatusCode::OK, "{query}");
            assert_eq!(body["events"].as_array().unwrap().len(), want, "{query}");
        }

        // Pages follow the same order without gaps or repeats.
        let mut seen = Vec::new();
        let mut uri = "/api/remediation/events?limit=4".to_owned();
        loop {
            let (_, body) = get(&pool, &viewer, &uri).await;
            seen.extend(body["events"].as_array().unwrap().iter().map(|e| (e["incident_id"].clone(), e["seq"].clone())));
            match body["next_cursor"].as_str() {
                Some(cursor) => uri = format!("/api/remediation/events?limit=4&cursor={cursor}"),
                None => break,
            }
        }
        let all: Vec<_> = events.iter().map(|e| (e["incident_id"].clone(), e["seq"].clone())).collect();
        assert_eq!(seen, all);
        for bad in ["kind=deletion", "actor_kind=root", "limit=0", "cursor=!!", "from=today"] {
            let (status, _) = get(&pool, &viewer, &format!("/api/remediation/events?{bad}")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        }
    }
}
