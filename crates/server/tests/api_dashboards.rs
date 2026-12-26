//! Dashboards (ADR-0095) against a real PostgreSQL and a fake
//! VictoriaMetrics that records every request: who sees and edits what,
//! concurrent edits, audit, and what panels show when the stored spec was
//! edited by hand, a server was removed, or the same dashboard is opened
//! twice. Ignored without `DATABASE_URL`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{OriginalUri, State};
use axum::http::{Request, StatusCode};
use axum::Router;
use monitorflow_common::redact::Secret;
use monitorflow_server::api::auth::CSRF_HEADER;
use monitorflow_server::api::users::{self, GrantScope};
use monitorflow_server::api::{self, ApiSettings, ApiState, Role};
use monitorflow_server::grpc::Registry;
use monitorflow_server::vm_query::VmQuery;
use serde_json::{json, Value};
use sqlx::PgPool;
use tokio::net::TcpListener;
use tower::ServiceExt;
use uuid::Uuid;

#[macro_use]
mod shared;

const PASSWORD: &str = "correct horse battery";

/// Records decoded query strings and answers one series per peer named
/// in the query, so answers show which servers were asked for.
#[derive(Clone, Default)]
struct FakeVm {
    seen: Arc<Mutex<Vec<String>>>,
}

impl FakeVm {
    async fn start(&self) -> String {
        async fn answer(State(vm): State<FakeVm>, OriginalUri(uri): OriginalUri) -> String {
            let url = reqwest::Url::parse(&format!("http://fake{uri}")).unwrap();
            let decoded: Vec<String> = url.query_pairs().map(|(k, v)| format!("{k}={v}")).collect();
            vm.seen.lock().unwrap().push(decoded.join("&"));
            let data = if url.path().contains("/label/") {
                json!(["monitorflow_cpu_usage_ratio", "up"])
            } else {
                // A series for each peer of the test, as if the backend
                // ignored every filter.
                let result: Vec<Value> = ["agent-a1", "agent-a2", "agent-b1"]
                    .iter()
                    .map(|peer| {
                        json!({"metric": {"peer": peer, "instance": "total"},
                               "values": [[1, "0.5"]], "value": [1, "0.5"]})
                    })
                    .collect();
                json!({ "resultType": "matrix", "result": result })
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

struct World {
    app: Router,
    vm: FakeVm,
    pool: PgPool,
    customer_a: Uuid,
    site_a1: Uuid,
    site_a2: Uuid,
    a1: Uuid,
    a2: Uuid,
    b1: Uuid,
}

async fn world(pool: &PgPool) -> World {
    let vm = FakeVm::default();
    let url = vm.start().await;
    let client = VmQuery::with_timeout(&url, Duration::from_millis(500)).unwrap();
    // One state, so the cache is shared between requests.
    let app = api::router(
        ApiState::new(pool.clone(), Registry::default(), ApiSettings::default())
            .with_metrics(client),
    );
    let one = |sql: &'static str| sqlx::query_scalar::<_, Uuid>(sql);
    let customer = |name: &'static str| {
        one("INSERT INTO customers (name) VALUES ($1) RETURNING id")
            .bind(name)
            .fetch_one(pool)
    };
    let (customer_a, customer_b) = (customer("a").await.unwrap(), customer("b").await.unwrap());
    let site = |name: &'static str, customer: Uuid| {
        one("INSERT INTO sites (name, customer_id) VALUES ($1, $2) RETURNING id")
            .bind(name)
            .bind(customer)
            .fetch_one(pool)
    };
    let site_a1 = site("a1", customer_a).await.unwrap();
    let site_a2 = site("a2.x", customer_a).await.unwrap();
    let site_b1 = site("b1", customer_b).await.unwrap();
    let server = |peer: &'static str, site: Uuid| {
        one("INSERT INTO servers (peer_id, site_id, hostname, os_family)
             VALUES ($1, $2, 'host-' || $1, 'debian') RETURNING id")
        .bind(peer)
        .bind(site)
        .fetch_one(pool)
    };
    let a1 = server("agent-a1", site_a1).await.unwrap();
    let a2 = server("agent-a2", site_a2).await.unwrap();
    let b1 = server("agent-b1", site_b1).await.unwrap();
    for (name, role, scope) in [
        (
            "admin",
            Role::Administrator,
            GrantScope::Customer(customer_a),
        ),
        ("viewer", Role::Viewer, GrantScope::Customer(customer_a)),
        ("operator1", Role::Operator, GrantScope::Site(site_a1)),
        ("viewer1", Role::Viewer, GrantScope::Site(site_a1)),
        ("global", Role::Administrator, GrantScope::Global),
    ] {
        users::create_user_with(pool, name, &Secret::new(PASSWORD), role, scope, "test")
            .await
            .unwrap();
    }
    World {
        app,
        vm,
        pool: pool.clone(),
        customer_a,
        site_a1,
        site_a2,
        a1,
        a2,
        b1,
    }
}

async fn send(
    app: &Router,
    cookie: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(CSRF_HEADER, "1")
        .header("content-type", "application/json")
        .header("cookie", cookie)
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn login(app: &Router, username: &str) -> String {
    let request = Request::post("/api/auth/login")
        .header("content-type", "application/json")
        .header(CSRF_HEADER, "1")
        .body(Body::from(
            json!({ "username": username, "password": PASSWORD }).to_string(),
        ))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

fn chart(id: &str, servers: Value) -> Value {
    json!({ "id": id, "title": "CPU", "kind": "chart", "metric": "monitorflow_cpu_usage_ratio",
            "instance": "total", "combine": "each", "servers": servers })
}

fn dashboard(name: &str, sharing: Value, panels: Value) -> Value {
    json!({ "name": name, "shared_with": sharing,
            "spec": { "version": 1, "range": "6h", "panels": panels } })
}

fn ids(body: &Value) -> Vec<String> {
    body["dashboards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap().to_owned())
        .collect()
}

db_tests! {
    #[sqlx::test]
    async fn roles_decide_who_sees_and_edits_each_sharing(pool: PgPool) {
        let w = world(&pool).await;
        let [admin, viewer, operator1, viewer1] = [
            login(&w.app, "admin").await,
            login(&w.app, "viewer").await,
            login(&w.app, "operator1").await,
            login(&w.app, "viewer1").await,
        ];
        let all = json!([chart("c", json!({ "kind": "all" }))]);
        let customer = json!({ "kind": "customer", "id": w.customer_a });
        let site = json!({ "kind": "site", "id": w.site_a1 });

        // A viewer keeps dashboards for itself but shares none.
        let (status, mine) = send(&w.app, &viewer, "POST", "/api/dashboards",
            Some(dashboard("Viewer's", json!({ "kind": "personal" }), all.clone()))).await;
        assert_eq!(status, StatusCode::CREATED, "{mine}");
        assert_eq!(mine["shared_with"], json!({ "kind": "personal" }));
        assert_eq!((mine["can_edit"].clone(), mine["revision"].clone()), (json!(true), json!(1)));
        let status = send(&w.app, &viewer, "POST", "/api/dashboards",
            Some(dashboard("x", customer.clone(), all.clone()))).await.0;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, shared) = send(&w.app, &admin, "POST", "/api/dashboards",
            Some(dashboard("Customer's", customer.clone(), all.clone()))).await;
        assert_eq!(status, StatusCode::CREATED, "{shared}");
        assert_eq!(shared["shared_with"]["name"], "a");
        let (status, site_board) = send(&w.app, &operator1, "POST", "/api/dashboards",
            Some(dashboard("Site's", site.clone(), json!([chart("c", json!({ "kind": "list", "ids": [w.a1] }))])))).await;
        assert_eq!(status, StatusCode::CREATED, "{site_board}");
        // A site's dashboard names only that site's servers.
        let status = send(&w.app, &operator1, "POST", "/api/dashboards",
            Some(dashboard("x", site.clone(), json!([chart("c", json!({ "kind": "list", "ids": [w.a2] }))])))).await.0;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        // An operator of one site cannot share with the whole customer,
        // which it does not see as a whole.
        let status = send(&w.app, &operator1, "POST", "/api/dashboards",
            Some(dashboard("x", customer.clone(), all.clone()))).await.0;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let list = |cookie: String| {
            let app = w.app.clone();
            async move { ids(&send(&app, &cookie, "GET", "/api/dashboards", None).await.1) }
        };
        assert_eq!(list(viewer.clone()).await, ["Customer's", "Site's", "Viewer's"]);
        assert_eq!(list(admin.clone()).await, ["Customer's", "Site's"]);
        // A role on one site does not show the customer's dashboards.
        assert_eq!(list(viewer1.clone()).await, ["Site's"]);
        assert_eq!(list(operator1.clone()).await, ["Site's"]);

        let uri = |d: &Value| format!("/api/dashboards/{}", d["id"].as_str().unwrap());
        assert_eq!(send(&w.app, &admin, "GET", &uri(&mine), None).await.0, StatusCode::NOT_FOUND);
        assert_eq!(send(&w.app, &viewer1, "GET", &uri(&shared), None).await.0, StatusCode::NOT_FOUND);
        let (status, seen) = send(&w.app, &viewer, "GET", &uri(&shared), None).await;
        assert_eq!((status, seen["can_edit"].clone()), (StatusCode::OK, json!(false)));
        let mut change = dashboard("Renamed", customer.clone(), all.clone());
        change["revision"] = json!(1);
        assert_eq!(send(&w.app, &viewer, "PUT", &uri(&shared), Some(change.clone())).await.0, StatusCode::FORBIDDEN);
        assert_eq!(send(&w.app, &viewer, "DELETE", &uri(&shared), None).await.0, StatusCode::FORBIDDEN);

        // Two editors from revision 1: the second is refused.
        let (status, saved) = send(&w.app, &admin, "PUT", &uri(&shared), Some(change.clone())).await;
        assert_eq!((status, saved["revision"].clone(), saved["name"].clone()), (StatusCode::OK, json!(2), json!("Renamed")));
        let (status, body) = send(&w.app, &admin, "PUT", &uri(&shared), Some(change)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(body["error"].as_str().unwrap().contains("Someone changed"), "{body}");

        // Sharing a personal dashboard needs the right on the new sharing.
        let mut share = dashboard("Viewer's", customer.clone(), all.clone());
        share["revision"] = json!(1);
        assert_eq!(send(&w.app, &viewer, "PUT", &uri(&mine), Some(share)).await.0, StatusCode::FORBIDDEN);

        assert_eq!(send(&w.app, &operator1, "DELETE", &uri(&site_board), None).await.0, StatusCode::NO_CONTENT);
        assert_eq!(send(&w.app, &operator1, "GET", &uri(&site_board), None).await.0, StatusCode::NOT_FOUND);

        let actions: Vec<String> = sqlx::query_scalar(
            "SELECT action FROM audit_log WHERE target_kind = 'dashboard' ORDER BY id",
        )
        .fetch_all(&w.pool)
        .await
        .unwrap();
        assert_eq!(actions, ["dashboard.create", "dashboard.create", "dashboard.create", "dashboard.update", "dashboard.delete"]);
    }

    #[sqlx::test]
    async fn bad_specs_are_refused_with_a_sentence(pool: PgPool) {
        let w = world(&pool).await;
        let admin = login(&w.app, "admin").await;
        for (spec, words) in [
            (json!({ "version": 2, "range": "6h", "panels": [] }), "newer version"),
            (json!({ "version": 1, "range": "6h", "panels": [{ "id": "a", "title": "x", "kind": "chart",
                "metric": "up", "combine": "avg" }] }), "metric must be"),
            (json!({ "version": 1, "range": "6h", "panels": [{ "id": "a", "title": "x", "kind": "chart",
                "metric": "monitorflow_cpu_usage_ratio", "combine": "avg", "query": "up" }] }), "unknown field"),
        ] {
            let body = json!({ "name": "x", "shared_with": { "kind": "personal" }, "spec": spec });
            let (status, body) = send(&w.app, &admin, "POST", "/api/dashboards", Some(body)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert!(body["error"].as_str().unwrap().contains(words), "{body}");
        }
        let body = dashboard(" ", json!({ "kind": "personal" }), json!([]));
        assert_eq!(send(&w.app, &admin, "POST", "/api/dashboards", Some(body)).await.0, StatusCode::BAD_REQUEST);
    }

    #[sqlx::test]
    async fn new_kinds_and_display_options_are_kept_and_drawn_from_their_base(pool: PgPool) {
        let w = world(&pool).await;
        let admin = login(&w.app, "admin").await;
        let cpu = "monitorflow_cpu_usage_ratio";
        let panels = json!([
            { "id": "g", "title": "CPU now", "kind": "gauge", "metric": cpu, "combine": "max",
              "thresholds": { "warning": 0.8, "critical": 0.95 }, "min": 0.0, "max": 1.0, "color": 2,
              "servers": { "kind": "all" }, "width": 1 },
            { "id": "b", "title": "Busiest", "kind": "bars", "metric": cpu, "order": "highest", "count": 3,
              "unit": "ratio", "servers": { "kind": "all" }, "width": 1 },
            { "id": "a", "title": "CPU", "kind": "area", "metric": cpu, "combine": "each", "legend": false,
              "servers": { "kind": "all" }, "width": 2 },
            { "id": "c", "title": "CPU", "kind": "columns", "metric": cpu, "combine": "avg",
              "servers": { "kind": "all" }, "width": 1 },
        ]);
        let (status, saved) = send(&w.app, &admin, "POST", "/api/dashboards",
            Some(dashboard("Kinds", json!({ "kind": "personal" }), panels.clone()))).await;
        assert_eq!(status, StatusCode::CREATED, "{saved}");
        // What is stored is what was sent.
        assert_eq!(saved["spec"]["panels"], panels);

        let request = json!({ "range": "1h", "within": { "kind": "all" }, "panels": panels });
        let (status, body) = send(&w.app, &admin, "POST", "/api/dashboard-data", Some(request)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let kinds: Vec<&str> = body["panels"].as_array().unwrap().iter().map(|p| p["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["figure", "top", "chart", "chart"]);

        // A heatmap reads a chart's data, a table a query per column, a text panel nothing.
        let before = w.vm.seen().len();
        let request = json!({ "range": "1h", "within": { "kind": "all" }, "panels": [
            { "id": "h", "title": "Heat", "kind": "heatmap", "metric": cpu, "count": 5 },
            { "id": "t", "title": "Servers", "kind": "table", "order": "highest", "count": 10,
              "columns": [{ "metric": cpu, "instance": "total" }, { "metric": "monitorflow_disk_used_ratio" }] },
            { "id": "x", "title": "Read me", "kind": "text", "text": "Call **Bob**." },
        ] });
        let (status, body) = send(&w.app, &admin, "POST", "/api/dashboard-data", Some(request)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let kinds: Vec<&str> = body["panels"].as_array().unwrap().iter().map(|p| p["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["chart", "table", "text"]);
        let seen = w.vm.seen()[before..].to_vec();
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert!(seen.iter().any(|q| q.contains("topk_max(5, ")), "{seen:?}");
        assert!(seen.iter().any(|q| q.contains("and on (peer) topk(10, ")), "{seen:?}");

        // States, a pie of them and a timeline read the database, not the metrics.
        let before = w.vm.seen().len();
        sqlx::query(
            "INSERT INTO incidents (server_id, metric, instance, severity, opened_at, last_value,
                                    last_value_at, peak_value, threshold)
             VALUES ($1, 'monitorflow_cpu_usage_ratio', 'total', 'critical', now() - interval '10 minutes',
                     0.99, now(), 0.99, '{}')",
        )
        .bind(w.a1)
        .execute(&w.pool)
        .await
        .unwrap();
        let request = json!({ "range": "1h", "within": { "kind": "all" }, "panels": [
            { "id": "s", "title": "States", "kind": "states" },
            { "id": "p", "title": "States", "kind": "pie" },
            { "id": "t", "title": "Alerts", "kind": "timeline", "count": 2 },
        ] });
        let (status, body) = send(&w.app, &admin, "POST", "/api/dashboard-data", Some(request)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(w.vm.seen().len(), before);
        // No agent is connected here: every server is offline, as on the fleet's pages.
        let cells = body["panels"][0]["cells"].as_array().unwrap();
        assert!(!cells.is_empty() && cells.iter().all(|c| c["state"] == "offline"), "{body}");
        assert_eq!(body["panels"][1]["slices"], json!([{ "label": "offline", "state": "offline", "value": cells.len() as f64 }]));
        let row = &body["panels"][2]["rows"][0];
        assert_eq!(row["server_id"], json!(w.a1), "{body}");
        assert_eq!(row["spans"][0]["severity"], "critical", "{body}");
        assert_eq!(body["panels"][2]["rows"].as_array().unwrap().len(), 2, "{body}");

        // A display option of the wrong kind is refused with a sentence.
        let alerts = json!([{ "id": "x", "title": "Alerts", "kind": "alerts", "count": 5, "color": 2 }]);
        let (status, body) = send(&w.app, &admin, "POST", "/api/dashboards",
            Some(dashboard("x", json!({ "kind": "personal" }), alerts))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body["error"].as_str().unwrap().contains("servers and a count only"), "{body}");
    }

    #[sqlx::test]
    async fn panels_show_only_what_the_viewer_reads(pool: PgPool) {
        let w = world(&pool).await;
        let viewer1 = login(&w.app, "viewer1").await;
        // Edited by hand: a site dashboard whose panels name every server,
        // the other customer's included.
        let panels = json!([
            chart("each", json!({ "kind": "list", "ids": [w.a1, w.a2, w.b1] })),
            chart("all", json!({ "kind": "all" })),
            { "id": "top", "title": "Top", "kind": "top", "metric": "monitorflow_cpu_usage_ratio",
              "order": "highest", "count": 5, "servers": { "kind": "all" } },
        ]);
        let request = |within: Value| json!({ "range": "1h", "within": within, "panels": panels });
        let (status, body) = send(&w.app, &viewer1, "POST", "/api/dashboard-data",
            Some(request(json!({ "kind": "all" })))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let shown = body.to_string();
        assert!(shown.contains("host-agent-a1"), "{body}");
        assert!(!shown.contains("agent-a2") && !shown.contains("agent-b1"), "{body}");
        assert_eq!(body["panels"][0]["servers"], 1);
        assert_eq!(body["panels"][0]["unavailable"], 2);
        assert_eq!(body["panels"][0]["kind"], "chart");
        assert_eq!(body["panels"][2]["rows"].as_array().unwrap().len(), 1);
        for query in w.vm.seen() {
            assert!(query.contains(r#"extra_filters[]={site=~"a1"}"#), "{query}");
            assert!(!query.contains("a2") && !query.contains("b1"), "{query}");
        }

        // The same dashboard again is answered from the cache.
        let before = w.vm.seen().len();
        send(&w.app, &viewer1, "POST", "/api/dashboard-data", Some(request(json!({ "kind": "all" })))).await;
        assert_eq!(w.vm.seen().len(), before);

        // Within another site of the customer: nothing, and no query.
        let (status, body) = send(&w.app, &viewer1, "POST", "/api/dashboard-data",
            Some(request(json!({ "kind": "site", "id": w.site_a2 })))).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body["panels"].as_array().unwrap().iter().all(|p| p["servers"] == 0), "{body}");
        assert_eq!(w.vm.seen().len(), before);
    }

    #[sqlx::test]
    async fn a_figure_without_a_metric_counts_the_servers_online(pool: PgPool) {
        let w = world(&pool).await;
        let viewer = login(&w.app, "viewer1").await;
        // No agent of the test is connected; a device has none to connect.
        sqlx::query("UPDATE servers SET kind = 'device', os_family = 'device', address = '192.0.2.1', package_updates = false WHERE id = ANY($1)")
            .bind(vec![w.a1, w.b1])
            .execute(&pool)
            .await
            .unwrap();
        let (status, body) = send(&w.app, &viewer, "POST", "/api/dashboard-data",
            Some(json!({ "range": "1h", "within": { "kind": "all" }, "panels": [
                { "id": "online", "title": "Online", "kind": "figure", "combine": "count" },
            ] }))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!((&body["panels"][0]["value"], &body["panels"][0]["servers"]), (&json!(1.0), &json!(1)));
        let global = login(&w.app, "global").await;
        let (_, body) = send(&w.app, &global, "POST", "/api/dashboard-data",
            Some(json!({ "range": "1h", "within": { "kind": "all" }, "panels": [
                { "id": "online", "title": "Online", "kind": "figure", "combine": "count" },
            ] }))).await;
        assert_eq!((&body["panels"][0]["value"], &body["panels"][0]["servers"]), (&json!(2.0), &json!(3)));
        assert!(w.vm.seen().is_empty(), "{:?}", w.vm.seen());
    }

    #[sqlx::test]
    async fn a_panel_of_a_tag_follows_it_and_says_when_it_is_gone(pool: PgPool) {
        let w = world(&pool).await;
        let admin = login(&w.app, "admin").await;
        let global = login(&w.app, "global").await;
        let tag = |customer: Option<Uuid>, name: &'static str| {
            sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO tags (customer_id, name) VALUES ($1, $2) RETURNING id",
            )
            .bind(customer)
            .bind(name)
            .fetch_one(&w.pool)
        };
        let databases = tag(Some(w.customer_a), "databases").await.unwrap();
        let b: Uuid = sqlx::query_scalar("SELECT id FROM customers WHERE name = 'b'")
            .fetch_one(&w.pool)
            .await
            .unwrap();
        let theirs = tag(Some(b), "theirs").await.unwrap();
        let put = |server: Uuid| {
            sqlx::query("INSERT INTO server_tags (server_id, tag_id, by_hand) VALUES ($1, $2, true)")
                .bind(server)
                .bind(databases)
                .execute(&w.pool)
        };
        put(w.a2).await.unwrap();
        let sharing = json!({ "kind": "customer", "id": w.customer_a });
        let panels = |tag: Uuid| json!([chart("tagged", json!({ "kind": "tag", "id": tag }))]);
        let (status, body) = send(&w.app, &admin, "POST", "/api/dashboards",
            Some(dashboard("Databases", sharing.clone(), panels(databases)))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        // Another customer's tag: unknown to its administrator, outside
        // the sharing for a global one.
        for cookie in [&admin, &global] {
            let (status, _) = send(&w.app, cookie, "POST", "/api/dashboards",
                Some(dashboard("Theirs", sharing.clone(), panels(theirs)))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
        }

        let request = json!({ "range": "1h", "within": sharing, "panels": panels(databases) });
        let data = || send(&w.app, &admin, "POST", "/api/dashboard-data", Some(request.clone()));
        let (status, body) = data().await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["panels"][0]["servers"], 1);
        let query = w.vm.seen().pop().unwrap();
        assert!(query.contains(r#"peer=~"agent-a2""#), "{query}");
        // It follows the tag.
        put(w.a1).await.unwrap();
        assert_eq!(data().await.1["panels"][0]["servers"], 2);
        // A removed tag: no server, and the panel says why.
        let (status, _) = send(&w.app, &admin, "DELETE", &format!("/api/tags/{databases}"), None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, body) = data().await;
        assert_eq!(body["panels"][0]["servers"], 0);
        assert_eq!(body["panels"][0]["kind"], "error");
        assert!(body["panels"][0]["error"].as_str().unwrap().contains("tag was removed"), "{body}");
    }

    #[sqlx::test]
    async fn removed_servers_leave_panels_and_queries(pool: PgPool) {
        let w = world(&pool).await;
        let global = login(&w.app, "global").await;
        sqlx::query("UPDATE servers SET revoked_at = now() WHERE id = $1")
            .bind(w.a2)
            .execute(&w.pool)
            .await
            .unwrap();
        let request = json!({ "range": "24h", "within": { "kind": "customer", "id": w.customer_a }, "panels": [
            chart("all", json!({ "kind": "all" })),
            chart("named", json!({ "kind": "list", "ids": [w.a2] })),
            { "id": "f", "title": "Servers", "kind": "figure", "metric": "monitorflow_cpu_usage_ratio",
              "combine": "count", "servers": { "kind": "site", "id": w.site_a2 } },
        ] });
        let (status, body) = send(&w.app, &global, "POST", "/api/dashboard-data", Some(request)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["panels"][0]["servers"], 1);
        assert_eq!(body["panels"][1]["servers"], 0);
        assert_eq!(body["panels"][1]["unavailable"], 1);
        assert_eq!(body["panels"][1]["series"], json!([]));
        assert_eq!(body["panels"][2]["value"], Value::Null);
        let seen = w.vm.seen();
        assert_eq!(seen.len(), 1, "{seen:?}");
        // The rollup of a day, the 8 worst, one site, its removed server left out.
        assert!(seen[0].contains(r#"topk_max(8, max_over_time(monitorflow_cpu_usage_ratio{site=~"a1",instance="total"}[300s]))"#), "{seen:?}");
        assert!(!seen[0].contains("b1"), "{seen:?}");

        // The catalogue lists only monitorflow metrics.
        let (status, body) = send(&w.app, &global, "GET",
            &format!("/api/dashboard-metrics?customer_id={}&metric=monitorflow_cpu_usage_ratio", w.customer_a), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["metrics"], json!(["monitorflow_cpu_usage_ratio"]));
        let last = w.vm.seen().pop().unwrap();
        assert!(last.contains(r#"site=~"a1|a2\\.x""#), "{last}");
    }

    #[sqlx::test]
    async fn impossible_thresholds_are_refused_on_save_and_stored_ones_still_read(pool: PgPool) {
        let w = world(&pool).await;
        let admin = login(&w.app, "admin").await;
        let gauge = |thresholds: Value| json!([
            { "id": "g", "title": "CPU now", "kind": "gauge", "metric": "monitorflow_cpu_usage_ratio",
              "combine": "max", "thresholds": thresholds, "servers": { "kind": "all" }, "width": 1 }
        ]);
        let personal = json!({ "kind": "personal" });
        // Percent for a ratio, then backwards (ADR-0221).
        for (thresholds, words) in [
            (json!({ "warning": 80, "critical": 95 }), "from 0 to 1"),
            (json!({ "warning": 0.95, "critical": 0.8 }), "below the critical one"),
        ] {
            let (status, body) = send(&w.app, &admin, "POST", "/api/dashboards",
                Some(dashboard("CPU", personal.clone(), gauge(thresholds)))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert!(body["error"].as_str().unwrap().contains(words), "{body}");
        }

        // One stored before the check still opens and draws.
        let (status, saved) = send(&w.app, &admin, "POST", "/api/dashboards",
            Some(dashboard("CPU", personal.clone(), gauge(json!({ "warning": 0.8, "critical": 0.95 }))))).await;
        assert_eq!(status, StatusCode::CREATED, "{saved}");
        let id = saved["id"].as_str().unwrap();
        // Floats, as the API writes them back.
        let impossible = gauge(json!({ "warning": 95.0, "critical": 80.0 }));
        sqlx::query("UPDATE dashboards SET spec = jsonb_set(spec, '{panels}', $2) WHERE id = $1")
            .bind(Uuid::parse_str(id).unwrap())
            .bind(&impossible)
            .execute(&w.pool).await.unwrap();
        let uri = format!("/api/dashboards/{id}");
        let (status, stored) = send(&w.app, &admin, "GET", &uri, None).await;
        assert_eq!(status, StatusCode::OK, "{stored}");
        assert_eq!(stored["spec"]["panels"], impossible);
        let request = json!({ "range": "1h", "within": { "kind": "all" }, "panels": impossible });
        let (status, body) = send(&w.app, &admin, "POST", "/api/dashboard-data", Some(request)).await;
        assert_eq!(status, StatusCode::OK, "{body}");

        // Saving it again, or a copy of it, is refused until fixed.
        let mut again = dashboard("CPU", personal.clone(), impossible.clone());
        again["revision"] = stored["revision"].clone();
        let (status, body) = send(&w.app, &admin, "PUT", &uri, Some(again.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let copy = dashboard("Copy of CPU", personal.clone(), impossible);
        let (status, _) = send(&w.app, &admin, "POST", "/api/dashboards", Some(copy)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        again["spec"]["panels"] = gauge(json!({ "warning": 0.8, "critical": 0.95 }));
        let (status, body) = send(&w.app, &admin, "PUT", &uri, Some(again)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
}
