//! The script library, its runs and automation rules (ADR-0189): who may
//! manage and run scripts, versions, classification and approval, the
//! signed command each server gets, servers that refuse scripts, rules
//! fired by events with their limits, tags as targets (ADR-0240), and
//! scripts the AI proposes.
//! Ignored without `DATABASE_URL`.

mod api_support;

use axum::http::StatusCode;
use jiff::SignedDuration;
use monitorflow_common::proto::v1::RunScript;
use monitorflow_common::time::Timestamp;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::Role;
use monitorflow_server::remediation::risk::{RuleSet, Shell, Tier};
use monitorflow_server::scripts::{ai, automation};
use prost::Message;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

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

struct Harness {
    pool: PgPool,
    customer: Uuid,
    site: Uuid,
    /// Reports scripts accepted.
    web1: Uuid,
    /// Reports scripts off.
    web2: Uuid,
}

impl Harness {
    async fn new(pool: &PgPool) -> Self {
        monitorflow_server::secrets::install_for_tests();
        let one = |sql: &'static str| sqlx::query_scalar::<_, Uuid>(sql);
        let customer = one("INSERT INTO customers (name) VALUES ('acme') RETURNING id")
            .fetch_one(pool)
            .await
            .unwrap();
        let site = one("INSERT INTO sites (name, customer_id) VALUES ('paris', $1) RETURNING id")
            .bind(customer)
            .fetch_one(pool)
            .await
            .unwrap();
        let mut servers = Vec::new();
        for (name, word) in [("web-1", "accepted"), ("web-2", "off")] {
            servers.push(
                one(
                    "INSERT INTO servers (peer_id, site_id, hostname, os_family, command_kinds)
                     VALUES ($1, $2, $1, 'debian', jsonb_build_object('run_script', $3::text))
                     RETURNING id",
                )
                .bind(name)
                .bind(site)
                .bind(word)
                .fetch_one(pool)
                .await
                .unwrap(),
            );
        }
        Self {
            pool: pool.clone(),
            customer,
            site,
            web1: servers[0],
            web2: servers[1],
        }
    }

    async fn send(
        &self,
        method: &str,
        uri: &str,
        cookie: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        api_support::send(&self.pool, method, uri, cookie, body).await
    }

    async fn login(&self, name: &str, role: Role, scope: GrantScope) -> String {
        api_support::login(&self.pool, name, role, scope).await
    }

    fn script(&self, name: &str, body: &str, run_role: &str) -> Value {
        json!({
            "customer_id": self.customer, "name": name, "interpreter": "sh", "run_role": run_role,
            "body": body, "ai_allowed": true,
            "parameters": [{"name": "days", "type": "integer", "required": true}],
        })
    }

    /// The `run_script` commands of `server`.
    async fn commands(&self, server: Uuid) -> Vec<RunScript> {
        let payloads: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT payload FROM commands WHERE server_id = $1 AND kind = 'run_script' ORDER BY issued_at",
        )
        .bind(server)
        .fetch_all(&self.pool)
        .await
        .unwrap();
        payloads
            .iter()
            .map(|p| RunScript::decode(p.as_slice()).unwrap())
            .collect()
    }

    async fn audited(&self, action: &str) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = $1")
            .bind(action)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// An `incident.opened` event of `metric` on `server`, as the trigger
    /// of integrations writes it.
    async fn incident_opened(&self, server: Uuid, metric: &str) {
        sqlx::query(
            "SELECT integration_emit('incident.opened', 'incident:' || gen_random_uuid(), $1, NULL,
                jsonb_build_object('incident', jsonb_build_object('id', gen_random_uuid(),
                                                                  'metric', $2::text)))",
        )
        .bind(server)
        .bind(metric)
        .execute(&self.pool)
        .await
        .unwrap();
    }
}

db_tests! {
    #[sqlx::test]
    async fn scripts_are_managed_by_administrators_and_versioned(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("alice", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let operator = h.login("bob", Role::Operator, GrantScope::Site(h.site)).await;
        let other = sqlx::query_scalar::<_, Uuid>("INSERT INTO customers (name) VALUES ('other') RETURNING id")
            .fetch_one(&pool).await.unwrap();
        let outsider = h.login("eve", Role::Administrator, GrantScope::Customer(other)).await;
        let body = h.script("disk", "df -h\n", "operator");

        assert_eq!(h.send("POST", "/api/remediation/scripts", &operator, Some(body.clone())).await.0, StatusCode::FORBIDDEN);
        assert_eq!(h.send("POST", "/api/remediation/scripts", &outsider, Some(body.clone())).await.0, StatusCode::NOT_FOUND);
        let mut global = body.clone();
        global["customer_id"] = Value::Null;
        assert_eq!(h.send("POST", "/api/remediation/scripts", &admin, Some(global)).await.0, StatusCode::FORBIDDEN);
        let (status, created) = h.send("POST", "/api/remediation/scripts", &admin, Some(body.clone())).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let id = created["script"]["id"].as_str().unwrap().to_owned();
        assert_eq!(h.send("POST", "/api/remediation/scripts", &admin, Some(body.clone())).await.0, StatusCode::CONFLICT);

        // Readers of the customer see it, others do not.
        let (_, list) = h.send("GET", "/api/remediation/scripts", &operator, None).await;
        assert_eq!(list["scripts"][0]["can_manage"], false);
        let (_, list) = h.send("GET", "/api/remediation/scripts", &outsider, None).await;
        assert_eq!(list["scripts"], json!([]));
        let uri = format!("/api/remediation/scripts/{id}");
        assert_eq!(h.send("GET", &uri, &outsider, None).await.0, StatusCode::NOT_FOUND);

        // Only a new text or new parameters make a version.
        let mut change = body.clone();
        change["description"] = json!("Disk usage");
        let (_, same) = h.send("PUT", &uri, &admin, Some(change.clone())).await;
        assert_eq!(same["script"]["version"], 1);
        change["body"] = json!("df -h\nfree -m\n");
        change["note"] = json!("memory too");
        let (status, changed) = h.send("PUT", &uri, &admin, Some(change)).await;
        assert_eq!(status, StatusCode::OK, "{changed}");
        assert_eq!(changed["script"]["version"], 2);
        assert_eq!(changed["versions"][0]["note"], "memory too");
        assert_eq!(changed["versions"][1]["body"], "df -h\n");
        assert_eq!(h.audited("script.update").await, 2);

        assert_eq!(h.send("DELETE", &uri, &operator, None).await.0, StatusCode::FORBIDDEN);
        assert_eq!(h.send("DELETE", &uri, &admin, None).await.0, StatusCode::NO_CONTENT);
        let (_, list) = h.send("GET", "/api/remediation/scripts", &admin, None).await;
        assert_eq!(list["scripts"], json!([]));
        let (_, kept) = h.send("GET", &uri, &admin, None).await;
        assert!(kept["script"]["deleted_at"].is_string());
    }

    #[sqlx::test]
    async fn runs_are_classified_approved_and_sent(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("alice", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let approver = h.login("carol", Role::Approver, GrantScope::Site(h.site)).await;
        let operator = h.login("bob", Role::Operator, GrantScope::Site(h.site)).await;
        let viewer = h.login("vic", Role::Viewer, GrantScope::Site(h.site)).await;
        let hr = &h;
        let admin_cookie = admin.as_str();
        let create = |b: Value| async move {
            hr.send("POST", "/api/remediation/scripts", admin_cookie, Some(b)).await.1["script"]["id"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let read_only = create(h.script("disk", "# usage\ndf -h\n", "operator")).await;
        let risky = create(h.script("clean", "for d in /tmp/x; do rm -r \"$d\"; done\n", "operator")).await;
        let forbidden = create(h.script("wipe", "df -h\nrm -rf /\n", "operator")).await;
        let site = json!({"kind": "site", "site_id": h.site});
        let run = |id: &str, cookie: &str, body: Value| {
            let uri = format!("/api/remediation/scripts/{id}/runs");
            let cookie = cookie.to_owned();
            async move { hr.send("POST", &uri, &cookie, Some(body)).await }
        };

        assert_eq!(run(&read_only, &viewer, json!({"target": site, "parameters": {"days": "3"}})).await.0, StatusCode::FORBIDDEN);
        assert_eq!(run(&read_only, &operator, json!({"target": site})).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(run(&read_only, &operator, json!({"target": site, "parameters": {"days": "x"}})).await.0, StatusCode::BAD_REQUEST);
        let (status, refused) = run(&forbidden, &admin, json!({"target": site, "parameters": {"days": "1"}})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(refused["error"].as_str().unwrap().contains("line 2"), "{refused}");

        // An operator may not approve, so even a read-only run waits.
        let (status, waiting) = run(&read_only, &operator, json!({"target": site, "parameters": {"days": "3"}})).await;
        assert_eq!(status, StatusCode::CREATED, "{waiting}");
        assert_eq!(waiting["run"]["state"], "awaiting_approval");
        assert_eq!(waiting["run"]["tier"], "read_only");
        assert!(h.commands(h.web1).await.is_empty());

        // An approver approves it; web-1 gets it, web-2 refuses scripts.
        let approve = format!("/api/remediation/script-runs/{}/approve", waiting["run"]["id"].as_str().unwrap());
        let (status, sent) = h.send("POST", &approve, &approver, None).await;
        assert_eq!(status, StatusCode::OK, "{sent}");
        assert_eq!(sent["run"]["state"], "dispatched");
        let by_host: Vec<(&str, &str)> = sent["servers"].as_array().unwrap().iter()
            .map(|s| (s["hostname"].as_str().unwrap(), s["status"].as_str().unwrap())).collect();
        assert_eq!(by_host, [("web-1", "queued"), ("web-2", "skipped")]);
        assert!(sent["servers"][1]["error"].as_str().unwrap().contains("MF_ALLOW_SCRIPTS=1"));
        assert!(h.commands(h.web2).await.is_empty(), "web-2 refuses scripts");
        let commands = h.commands(h.web1).await;
        assert_eq!(commands.len(), 1);
        assert_eq!((commands[0].interpreter.as_str(), commands[0].body.as_str()), ("sh", "# usage\ndf -h\n"));
        assert_eq!(commands[0].parameters[0].name, "days");
        assert_eq!(commands[0].parameters[0].value, "3");
        assert_eq!(h.send("POST", &approve, &approver, None).await.0, StatusCode::CONFLICT);

        // High impact: an approver may reject but not approve; an administrator runs it directly.
        let (_, high) = run(&risky, &operator, json!({"target": {"kind": "servers", "server_ids": [h.web1]}, "parameters": {"days": "1"}})).await;
        assert_eq!(high["run"]["tier"], "high_impact");
        let id = high["run"]["id"].as_str().unwrap();
        assert_eq!(h.send("POST", &format!("/api/remediation/script-runs/{id}/approve"), &approver, None).await.0, StatusCode::FORBIDDEN);
        let reject = format!("/api/remediation/script-runs/{id}/reject");
        assert_eq!(h.send("POST", &reject, &approver, Some(json!({"reason": " "}))).await.0, StatusCode::BAD_REQUEST);
        let (_, rejected) = h.send("POST", &reject, &approver, Some(json!({"reason": "not now"}))).await;
        assert_eq!(rejected["run"]["state"], "rejected");
        let (_, direct) = run(&risky, &admin, json!({"target": {"kind": "servers", "server_ids": [h.web1]}, "parameters": {"days": "1"}})).await;
        assert_eq!(direct["run"]["state"], "dispatched");
        assert_eq!(h.commands(h.web1).await.len(), 2);

        // Scheduled later: nothing sent, cancelled by its requester.
        let later = json!({"target": site, "parameters": {"days": "3"}, "scheduled_at": "2099-01-01T00:00:00Z"});
        assert_eq!(run(&read_only, &admin, later).await.0, StatusCode::BAD_REQUEST);
        let later = json!({"target": site, "parameters": {"days": "3"},
                           "scheduled_at": (Timestamp::now() + SignedDuration::from_hours(2)).rfc3339_offset()});
        let (_, scheduled) = run(&read_only, &admin, later).await;
        assert_eq!(scheduled["run"]["state"], "scheduled");
        let cancel = format!("/api/remediation/script-runs/{}/cancel", scheduled["run"]["id"].as_str().unwrap());
        assert_eq!(h.send("POST", &cancel, &operator, None).await.0, StatusCode::FORBIDDEN);
        assert_eq!(h.send("POST", &cancel, &admin, None).await.1["run"]["state"], "cancelled");
        assert_eq!(h.commands(h.web1).await.len(), 2);

        // Listings: the approval queue, and runs of one script.
        let (_, queue) = h.send("GET", "/api/remediation/script-runs?state=awaiting_approval", &admin, None).await;
        assert_eq!(queue["runs"], json!([]));
        let (_, of) = h.send("GET", &format!("/api/remediation/script-runs?script_id={risky}"), &viewer, None).await;
        assert_eq!(of["runs"].as_array().unwrap().len(), 2);
        assert_eq!(of["runs"][0]["can_cancel"], false);
        assert_eq!(h.audited("script.run").await, 4);
        assert_eq!(h.audited("script_run.approve").await, 1);
    }

    #[sqlx::test]
    async fn cancelling_a_sent_run_stops_the_servers_that_have_not_started(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("alice", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let viewer = h.login("dave", Role::Viewer, GrantScope::Customer(h.customer)).await;
        // web-2 accepts scripts here, unlike elsewhere.
        sqlx::query("UPDATE servers SET command_kinds = '{\"run_script\": \"accepted\"}' WHERE id = $1")
            .bind(h.web2).execute(&pool).await.unwrap();
        let (_, script) = h.send("POST", "/api/remediation/scripts", &admin,
            Some(h.script("usage", "df -h\n", "operator"))).await;
        let runs = format!("/api/remediation/scripts/{}/runs", script["script"]["id"].as_str().unwrap());
        let both = json!({"target": {"kind": "servers", "server_ids": [h.web1, h.web2]}, "parameters": {"days": "3"}});
        let states = |detail: &Value| -> Vec<String> {
            detail["servers"].as_array().unwrap().iter().map(|s| s["status"].as_str().unwrap().to_owned()).collect()
        };

        // web-1 took its command, web-2 has not: only web-2 is cancelled.
        let (status, sent) = h.send("POST", &runs, &admin, Some(both.clone())).await;
        assert_eq!(status, StatusCode::CREATED, "{sent}");
        assert_eq!((states(&sent), sent["run"]["can_cancel"].as_bool()), (vec!["queued".into(), "queued".into()], Some(true)));
        sqlx::query("UPDATE commands SET state = 'running', sent_at = now(), started_at = now() WHERE server_id = $1")
            .bind(h.web1).execute(&pool).await.unwrap();
        let cancel = format!("/api/remediation/script-runs/{}/cancel", sent["run"]["id"].as_str().unwrap());
        assert_eq!(h.send("POST", &cancel, &viewer, None).await.0, StatusCode::FORBIDDEN);
        let (status, detail) = h.send("POST", &cancel, &admin, None).await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        assert_eq!(states(&detail), ["running", "cancelled"]);
        assert!(detail["servers"][1]["error"].as_str().unwrap().contains("cancelled before"));
        assert_eq!((detail["run"]["state"].as_str(), detail["run"]["can_cancel"].as_bool()), (Some("dispatched"), Some(false)));
        assert_eq!(h.send("POST", &cancel, &admin, None).await.0, StatusCode::CONFLICT);

        // Nobody took it: the whole run is cancelled.
        let (_, sent) = h.send("POST", &runs, &admin, Some(both)).await;
        let cancel = format!("/api/remediation/script-runs/{}/cancel", sent["run"]["id"].as_str().unwrap());
        let (_, detail) = h.send("POST", &cancel, &admin, None).await;
        assert_eq!((detail["run"]["state"].as_str(), states(&detail)), (Some("cancelled"), vec!["cancelled".into(), "cancelled".into()]));
        assert_eq!(h.send("POST", &cancel, &admin, None).await.0, StatusCode::CONFLICT);
        let counted: Vec<i64> = sqlx::query_scalar(
            "SELECT (details->>'cancelled_commands')::bigint FROM audit_log WHERE action = 'script_run.cancel' ORDER BY id",
        ).fetch_all(&pool).await.unwrap();
        assert_eq!(counted, [1, 2]);
    }

    #[sqlx::test]
    async fn a_run_rated_higher_since_its_approval_is_not_sent(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("alice", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let approver = h.login("carol", Role::Approver, GrantScope::Site(h.site)).await;
        // `nginx -t` is unknown, so high impact, until an allow rule makes
        // it read-only.
        let (status, rule) = h.send("POST", "/api/remediation/rules", &admin, Some(json!({
            "customer_id": h.customer, "kind": "allow", "pattern": "nginx -t", "tier": "read_only",
        }))).await;
        assert_eq!(status, StatusCode::CREATED, "{rule}");
        let (_, script) = h.send("POST", "/api/remediation/scripts", &admin,
            Some(h.script("check", "nginx -t\n", "approver"))).await;
        let id = script["script"]["id"].as_str().unwrap();
        let later = (Timestamp::now() + SignedDuration::from_hours(2)).rfc3339_offset();
        let (status, run) = h.send("POST", &format!("/api/remediation/scripts/{id}/runs"), &approver,
            Some(json!({"target": {"kind": "servers", "server_ids": [h.web1]},
                        "parameters": {"days": "1"}, "scheduled_at": later}))).await;
        assert_eq!(status, StatusCode::CREATED, "{run}");
        assert_eq!((run["run"]["state"].as_str(), run["run"]["tier"].as_str()), (Some("scheduled"), Some("read_only")));
        let run_id: Uuid = run["run"]["id"].as_str().unwrap().parse().unwrap();

        // The rule goes before the run is due: an approver may not run it now.
        let rule_id = rule["id"].as_str().unwrap();
        assert_eq!(h.send("DELETE", &format!("/api/remediation/rules/{rule_id}"), &admin, None).await.0, StatusCode::NO_CONTENT);
        sqlx::query("UPDATE script_runs SET scheduled_at = now() - interval '1 minute' WHERE id = $1")
            .bind(run_id).execute(&pool).await.unwrap();
        assert!(monitorflow_server::scripts::run::dispatch(&pool, None, run_id).await.unwrap());
        assert!(h.commands(h.web1).await.is_empty(), "nothing is sent at a tier nobody approved");
        let (_, detail) = h.send("GET", &format!("/api/remediation/script-runs/{run_id}"), &admin, None).await;
        assert_eq!(detail["servers"][0]["status"], "skipped");
        assert!(detail["servers"][0]["error"].as_str().unwrap().contains("now rate it high_impact"), "{detail}");
    }

    #[sqlx::test]
    async fn rules_run_scripts_when_something_happens(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("alice", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let operator = h.login("bob", Role::Operator, GrantScope::Customer(h.customer)).await;
        let (_, script) = h.send("POST", "/api/remediation/scripts", &admin, Some(h.script("disk", "df -h\n", "operator"))).await;
        let script = script["script"]["id"].as_str().unwrap().to_owned();
        let rule = json!({
            "name": "Disk report", "customer_id": h.customer, "event": "incident_opened",
            "metric": "monitorflow_disk_used_ratio", "script_id": script, "parameters": {"days": "2"},
            "cooldown_minutes": 30,
        });
        assert_eq!(h.send("POST", "/api/remediation/automation-rules", &operator, Some(rule.clone())).await.0, StatusCode::FORBIDDEN);
        let mut bad = rule.clone();
        bad["event"] = json!("check_failed");
        bad["metric"] = Value::Null;
        assert_eq!(h.send("POST", "/api/remediation/automation-rules", &admin, Some(bad)).await.0, StatusCode::BAD_REQUEST);
        let mut no_values = rule.clone();
        no_values["parameters"] = json!({});
        assert_eq!(h.send("POST", "/api/remediation/automation-rules", &admin, Some(no_values)).await.0, StatusCode::BAD_REQUEST);
        let (status, created) = h.send("POST", "/api/remediation/automation-rules", &admin, Some(rule)).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let rule_id = created["rule"]["id"].as_str().unwrap().to_owned();

        // Another metric, then the rule's: one run, read-only, sent at once.
        h.incident_opened(h.web1, "monitorflow_cpu_usage_ratio").await;
        h.incident_opened(h.web1, "monitorflow_disk_used_ratio").await;
        assert_eq!(automation::fire(&pool, None).await.unwrap(), 1);
        assert_eq!(automation::fire(&pool, None).await.unwrap(), 0, "an event is taken once");
        let commands = h.commands(h.web1).await;
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].parameters[0].value, "2");

        // Within the cooldown: skipped, and said why.
        h.incident_opened(h.web1, "monitorflow_disk_used_ratio").await;
        assert_eq!(automation::fire(&pool, None).await.unwrap(), 0);
        let (_, detail) = h.send("GET", &format!("/api/remediation/automation-rules/{rule_id}"), &operator, None).await;
        let firings = detail["firings"].as_array().unwrap();
        assert_eq!(firings.len(), 2);
        assert!(firings[0]["skipped"].as_str().unwrap().contains("30 minutes"), "{detail}");
        assert!(firings[1]["run_id"].is_string());
        let (_, runs) = h.send("GET", &format!("/api/remediation/script-runs?rule_id={rule_id}"), &operator, None).await;
        assert_eq!(runs["runs"][0]["rule_name"], "Disk report");
        assert_eq!(runs["runs"][0]["requested_by"], Value::Null);

        // A rule's script cannot be deleted; the rule can.
        let script_uri = format!("/api/remediation/scripts/{script}");
        assert_eq!(h.send("DELETE", &script_uri, &admin, None).await.0, StatusCode::CONFLICT);
        let rule_uri = format!("/api/remediation/automation-rules/{rule_id}");
        assert_eq!(h.send("DELETE", &rule_uri, &operator, None).await.0, StatusCode::FORBIDDEN);
        assert_eq!(h.send("DELETE", &rule_uri, &admin, None).await.0, StatusCode::NO_CONTENT);
        assert_eq!(h.send("DELETE", &script_uri, &admin, None).await.0, StatusCode::NO_CONTENT);
    }

    #[sqlx::test]
    async fn the_ai_proposes_library_scripts_by_name(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("alice", Role::Administrator, GrantScope::Customer(h.customer)).await;
        h.send("POST", "/api/remediation/scripts", &admin, Some(h.script("disk", "df -h\n", "operator"))).await;
        let mut hidden = h.script("hidden", "df -h\n", "operator");
        hidden["ai_allowed"] = json!(false);
        h.send("POST", "/api/remediation/scripts", &admin, Some(hidden)).await;

        let offered = ai::offered(&pool, h.customer, Shell::Posix).await.unwrap();
        assert_eq!(offered.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["disk"]);
        assert!(ai::offered(&pool, h.customer, Shell::PowerShell).await.unwrap().is_empty());
        assert!(ai::describe(&offered).contains("- disk: "));

        let rules = RuleSet::default();
        let (pool_ref, rules_ref, customer) = (&pool, &rules, h.customer);
        let classify = move |command: &'static str| {
            ai::classify_command(pool_ref, customer, Shell::Posix, command, rules_ref)
        };
        let (decision, resolved) = classify("mf-script disk days=4").await.unwrap();
        assert_eq!(decision.tier, Tier::ReadOnly);
        assert_eq!(resolved.unwrap().values, [("days".to_owned(), "4".to_owned())]);
        for refused in ["mf-script hidden days=1", "mf-script disk", "mf-script nothing"] {
            let (decision, resolved) = classify(refused).await.unwrap();
            assert_eq!(decision.tier, Tier::Forbidden, "{refused}");
            assert!(resolved.is_none());
        }
        let (decision, resolved) = classify("df -h").await.unwrap();
        assert_eq!((decision.tier, resolved.is_none()), (Tier::ReadOnly, true));
    }

    #[sqlx::test]
    async fn runs_and_rules_take_the_servers_of_a_tag(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let root = h.login("root", Role::Administrator, GrantScope::Global).await;
        let admin = h.login("alice", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let id = |v: &Value, path: &[&str]| {
            path.iter().fold(v, |v, k| &v[*k]).as_str().unwrap().to_owned()
        };
        let (_, script) = h.send("POST", "/api/remediation/scripts", &admin, Some(h.script("disk", "df -h\n", "operator"))).await;
        let script = id(&script, &["script", "id"]);
        // web-1 has the customer's tag and a global one; a server of
        // another customer has the global one too.
        let (_, front) = h.send("POST", "/api/tags", &admin, Some(json!({"customer_id": h.customer, "name": "front"}))).await;
        let front = id(&front, &["id"]);
        let (_, linux) = h.send("POST", "/api/tags", &root, Some(json!({"name": "linux"}))).await;
        let linux = id(&linux, &["id"]);
        let (status, _) = h.send("PUT", &format!("/api/servers/{}/tags", h.web1), &admin, Some(json!({"tag_ids": [front, linux]}))).await;
        assert_eq!(status, StatusCode::OK);
        let other: Uuid = sqlx::query_scalar(
            "WITH c AS (INSERT INTO customers (name) VALUES ('other') RETURNING id),
                  s AS (INSERT INTO sites (name, customer_id) SELECT 'lyon', id FROM c RETURNING id),
                  v AS (INSERT INTO servers (peer_id, site_id, hostname, os_family)
                        SELECT 'db-9', id, 'db-9', 'debian' FROM s RETURNING id),
                  t AS (INSERT INTO server_tags (server_id, tag_id, by_hand)
                        SELECT id, $1, true FROM v)
             SELECT id FROM c")
            .bind(Uuid::parse_str(&linux).unwrap())
            .fetch_one(&pool).await.unwrap();

        // A run on a tag: the customer's servers with it, frozen when made.
        let runs = format!("/api/remediation/scripts/{script}/runs");
        let run = |target: Value| Some(json!({"target": target, "parameters": {"days": "1"}}));
        let hosts = |detail: &Value| -> Vec<String> {
            detail["servers"].as_array().unwrap().iter()
                .map(|s| s["hostname"].as_str().unwrap().to_owned()).collect()
        };
        let (status, made) = h.send("POST", &runs, &admin, run(json!({"kind": "tag", "tag_id": front}))).await;
        assert_eq!(status, StatusCode::CREATED, "{made}");
        assert_eq!(hosts(&made), ["web-1"]);
        assert_eq!(made["run"]["target"], json!({"kind": "tag", "tag_id": front, "customer_id": h.customer}));
        // A global tag needs its customer, and gives only that customer's
        // servers the caller reads.
        assert_eq!(h.send("POST", &runs, &admin, run(json!({"kind": "tag", "tag_id": linux}))).await.0, StatusCode::BAD_REQUEST);
        let mut wrong = json!({"kind": "tag", "tag_id": front, "customer_id": other});
        assert_eq!(h.send("POST", &runs, &root, run(wrong.clone())).await.0, StatusCode::BAD_REQUEST);
        wrong["tag_id"] = json!(linux);
        assert_eq!(h.send("POST", &runs, &admin, run(wrong)).await.0, StatusCode::NOT_FOUND);
        let (status, global) = h.send("POST", &runs, &root, run(json!({"kind": "tag", "tag_id": linux, "customer_id": h.customer}))).await;
        assert_eq!(status, StatusCode::CREATED, "{global}");
        assert_eq!(hosts(&global), ["web-1"]);

        // A rule with the tag takes only events of servers that have it.
        let rule = json!({
            "name": "Disk on front", "customer_id": h.customer, "tag_id": front,
            "event": "incident_opened", "metric": "monitorflow_disk_used_ratio",
            "script_id": script, "parameters": {"days": "2"},
        });
        let mut elsewhere = rule.clone();
        elsewhere["customer_id"] = Value::Null;
        assert_eq!(h.send("POST", "/api/remediation/automation-rules", &root, Some(elsewhere)).await.0, StatusCode::BAD_REQUEST);
        let (status, created) = h.send("POST", "/api/remediation/automation-rules", &admin, Some(rule)).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(created["rule"]["tag_id"], json!(front));
        let rule_id = id(&created, &["rule", "id"]);
        h.incident_opened(h.web2, "monitorflow_disk_used_ratio").await;
        assert_eq!(automation::fire(&pool, None).await.unwrap(), 0);
        h.incident_opened(h.web1, "monitorflow_disk_used_ratio").await;
        assert_eq!(automation::fire(&pool, None).await.unwrap(), 1);

        // The tag cannot go while the rule follows it; runs made keep
        // their servers once it went.
        let tag_uri = format!("/api/tags/{front}");
        let (status, refused) = h.send("DELETE", &tag_uri, &admin, None).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(refused["error"].as_str().unwrap().contains("automation rule \"Disk on front\""), "{refused}");
        let rule_uri = format!("/api/remediation/automation-rules/{rule_id}");
        assert_eq!(h.send("DELETE", &rule_uri, &admin, None).await.0, StatusCode::NO_CONTENT);
        assert_eq!(h.send("DELETE", &tag_uri, &admin, None).await.0, StatusCode::NO_CONTENT);
        let run_uri = format!("/api/remediation/script-runs/{}", id(&made, &["run", "id"]));
        let (_, kept) = h.send("GET", &run_uri, &admin, None).await;
        assert_eq!(hosts(&kept), ["web-1"]);
    }

    #[sqlx::test]
    async fn hosts_without_an_agent_take_no_script(pool: PgPool) {
        let h = Harness::new(&pool).await;
        let admin = h.login("alice", Role::Administrator, GrantScope::Customer(h.customer)).await;
        let switch: Uuid = sqlx::query_scalar(
            "INSERT INTO servers (peer_id, site_id, hostname, os_family, kind, address, package_updates)
             VALUES ('sw-01', $1, 'sw-01', 'device', 'device', '192.0.2.10', false) RETURNING id")
            .bind(h.site).fetch_one(&pool).await.unwrap();
        let waiting: Uuid = sqlx::query_scalar(
            "INSERT INTO servers (peer_id, site_id, hostname, os_family, awaiting_agent)
             VALUES ('db-1', $1, 'db-1', 'debian', true) RETURNING id")
            .bind(h.site).fetch_one(&pool).await.unwrap();
        let (_, script) = h.send("POST", "/api/remediation/scripts", &admin, Some(h.script("disk", "df -h\n", "operator"))).await;
        let script = script["script"]["id"].as_str().unwrap().to_owned();
        let runs = format!("/api/remediation/scripts/{script}/runs");
        let run = |target: Value| Some(json!({"target": target, "parameters": {"days": "1"}}));

        // Named: refused, with their names.
        let (status, refused) = h.send("POST", &runs, &admin,
            run(json!({"kind": "servers", "server_ids": [h.web1, switch, waiting]}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert!(refused["error"].as_str().unwrap().ends_with("db-1, sw-01."), "{refused}");

        // A site, a tag or a business service: left out.
        let (_, tag) = h.send("POST", "/api/tags", &admin, Some(json!({"customer_id": h.customer, "name": "net"}))).await;
        let service: Uuid = sqlx::query_scalar(
            "INSERT INTO business_services (customer_id, name) VALUES ($1, 'shop') RETURNING id")
            .bind(h.customer).fetch_one(&pool).await.unwrap();
        for server in [h.web1, switch, waiting] {
            sqlx::query("INSERT INTO server_tags (server_id, tag_id, by_hand) VALUES ($1, $2::uuid, true)")
                .bind(server).bind(Uuid::parse_str(tag["id"].as_str().unwrap()).unwrap())
                .execute(&pool).await.unwrap();
            sqlx::query("INSERT INTO business_service_members (service_id, server_id) VALUES ($1, $2)")
                .bind(service).bind(server).execute(&pool).await.unwrap();
        }
        let hosts = |detail: &Value| -> Vec<String> {
            detail["servers"].as_array().unwrap().iter()
                .map(|s| s["hostname"].as_str().unwrap().to_owned()).collect()
        };
        for (target, expected) in [
            (json!({"kind": "site", "site_id": h.site}), vec!["web-1", "web-2"]),
            (json!({"kind": "tag", "tag_id": tag["id"]}), vec!["web-1"]),
            (json!({"kind": "business_service", "business_service_id": service}), vec!["web-1"]),
        ] {
            let (status, made) = h.send("POST", &runs, &admin, run(target)).await;
            assert_eq!(status, StatusCode::CREATED, "{made}");
            assert_eq!(hosts(&made), expected);
        }

        // Nothing but hosts without an agent: refused.
        sqlx::query("DELETE FROM business_service_members WHERE server_id = $1")
            .bind(h.web1).execute(&pool).await.unwrap();
        let (status, refused) = h.send("POST", &runs, &admin,
            run(json!({"kind": "business_service", "business_service_id": service}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");

        // A run made before, or by an earlier version, skips them when due.
        let made: Uuid = sqlx::query_scalar("SELECT id FROM script_runs ORDER BY created_at LIMIT 1")
            .fetch_one(&pool).await.unwrap();
        sqlx::query("UPDATE script_runs SET state = 'scheduled', dispatched_at = NULL WHERE id = $1").bind(made).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO script_run_targets (run_id, server_id) VALUES ($1, $2)")
            .bind(made).bind(switch).execute(&pool).await.unwrap();
        monitorflow_server::scripts::run::dispatch(&pool, None, made).await.unwrap();
        let (_, detail) = h.send("GET", &format!("/api/remediation/script-runs/{made}"), &admin, None).await;
        assert_eq!(detail["servers"][0]["hostname"], "sw-01");
        assert_eq!(detail["servers"][0]["status"], "skipped", "{detail}");
        assert!(h.commands(switch).await.is_empty());

        // A rule skips an incident of a device and says why.
        let (status, rule) = h.send("POST", "/api/remediation/automation-rules", &admin, Some(json!({
            "name": "Ping", "customer_id": h.customer, "event": "check_failed",
            "metric": "monitorflow_ping_up", "script_id": script, "parameters": {"days": "2"},
        }))).await;
        assert_eq!(status, StatusCode::CREATED, "{rule}");
        h.incident_opened(switch, "monitorflow_ping_up").await;
        assert_eq!(automation::fire(&pool, None).await.unwrap(), 0);
        let (_, detail) = h.send("GET",
            &format!("/api/remediation/automation-rules/{}", rule["rule"]["id"].as_str().unwrap()), &admin, None).await;
        assert!(detail["firings"][0]["skipped"].as_str().unwrap().contains("no MonitorFlow agent"), "{detail}");
    }
}
