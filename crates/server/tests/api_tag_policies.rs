//! A tag's checks and thresholds through the API (ADR-0240): who reads and
//! changes them, the effective views that name the tag a value comes from
//! and the tags it won over, and the audit log. Ignored without
//! `DATABASE_URL`.

use axum::http::StatusCode;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::Role;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

#[macro_use]
mod shared;
mod api_support;

use api_support::{login, send};

const DEFAULT_CUSTOMER: Uuid = Uuid::from_u128(1);
const DISK: &str = "monitorflow_disk_used_ratio";

async fn site(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO sites (name, customer_id) VALUES ($1, $2) RETURNING id")
        .bind(name)
        .bind(DEFAULT_CUSTOMER)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn server(pool: &PgPool, site: Uuid, name: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO servers (peer_id, site_id, hostname, os_family)
         VALUES ($1, $2, $1, 'debian') RETURNING id",
    )
    .bind(name)
    .bind(site)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Sends `body` and checks the status; the answer.
async fn expect(
    pool: &PgPool,
    (method, uri): (&str, &str),
    cookie: &str,
    body: Option<Value>,
    status: StatusCode,
) -> Value {
    let (got, answer) = send(pool, method, uri, cookie, body).await;
    assert_eq!(got, status, "{method} {uri}: {answer}");
    answer
}

fn id(value: &Value) -> String {
    value["id"].as_str().unwrap().to_owned()
}

/// The item of `list` whose `field` is `value`, for every instance.
fn find<'a>(list: &'a Value, field: &str, value: &str) -> &'a Value {
    let every = |t: &Value| t["instance"].is_null() || t["instance"] == "";
    list.as_array()
        .unwrap()
        .iter()
        .find(|t| t[field] == value && every(t))
        .unwrap_or_else(|| panic!("no {value} in {list}"))
}

fn names(tags: &Value) -> Vec<&str> {
    tags.as_array()
        .map(|a| a.iter().map(|t| t["name"].as_str().unwrap()).collect())
        .unwrap_or_default()
}

fn disk(warning: f64) -> Value {
    json!({"metric": DISK, "comparison": ">", "warning": warning})
}

db_tests! {
    #[sqlx::test]
    async fn a_tag_brings_checks_and_thresholds_the_panel_names(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let db = server(&pool, paris, "db-1").await;
        let root = login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        let admin = login(&pool, "admin", Role::Administrator, GrantScope::Customer(DEFAULT_CUSTOMER)).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Customer(DEFAULT_CUSTOMER)).await;
        let viewer = login(&pool, "viewer", Role::Viewer, GrantScope::Site(paris)).await;

        let linux = id(&expect(&pool, ("POST", "/api/tags"), &root,
            Some(json!({"name": "linux", "priority": 50})), StatusCode::CREATED).await);
        let databases = id(&expect(&pool, ("POST", "/api/tags"), &admin,
            Some(json!({"customer_id": DEFAULT_CUSTOMER, "name": "databases", "priority": 70})),
            StatusCode::CREATED).await);
        expect(&pool, ("PUT", &format!("/api/servers/{db}/tags")), &operator,
            Some(json!({"tag_ids": [linux, databases]})), StatusCode::OK).await;

        // Those who manage a tag change its rows; the others only read them.
        let site_rows = format!("/api/sites/{paris}/thresholds");
        expect(&pool, ("POST", &site_rows), &operator, Some(disk(0.8)), StatusCode::CREATED).await;
        let linux_rows = format!("/api/tags/{linux}/thresholds");
        expect(&pool, ("POST", &linux_rows), &admin, Some(disk(0.85)), StatusCode::FORBIDDEN).await;
        expect(&pool, ("POST", &linux_rows), &root, Some(disk(0.85)), StatusCode::CREATED).await;
        let db_rows = format!("/api/tags/{databases}/thresholds");
        expect(&pool, ("POST", &db_rows), &operator, Some(disk(0.95)), StatusCode::FORBIDDEN).await;
        let row = expect(&pool, ("POST", &db_rows), &admin, Some(disk(0.95)), StatusCode::CREATED).await;
        assert_eq!((row["tag_id"].as_str(), &row["site_id"]), (Some(databases.as_str()), &Value::Null));
        expect(&pool, ("POST", &db_rows), &admin, Some(disk(0.9)), StatusCode::CONFLICT).await;
        let list = expect(&pool, ("GET", &db_rows), &viewer, None, StatusCode::OK).await;
        assert_eq!(list["entries"].as_array().unwrap().len(), 1, "{list}");
        let unknown = format!("/api/tags/{}/thresholds", Uuid::new_v4());
        expect(&pool, ("GET", &unknown), &viewer, None, StatusCode::NOT_FOUND).await;

        // The stronger tag wins over the weaker one and the site; the panel
        // names it and the tag it won over.
        let effective = format!("/api/servers/{db}/thresholds/effective");
        let view = expect(&pool, ("GET", &effective), &viewer, None, StatusCode::OK).await;
        let threshold = find(&view["thresholds"], "metric", DISK);
        assert_eq!(threshold["origin"], "tag", "{threshold}");
        assert_eq!(threshold["warning"], 0.95);
        assert_eq!(threshold["threshold_id"], row["id"]);
        assert_eq!(threshold["tag"]["name"], "databases");
        assert_eq!(names(&threshold["also_set_by"]), ["linux"]);
        // The site's own view knows no tag.
        let site_view = expect(&pool, ("GET", &format!("/api/sites/{paris}/thresholds/effective")),
            &viewer, None, StatusCode::OK).await;
        let threshold = find(&site_view["thresholds"], "metric", DISK);
        assert_eq!((&threshold["origin"], &threshold["warning"]), (&json!("site"), &json!(0.8)));
        assert!(threshold.get("also_set_by").is_none(), "{threshold}");

        // The server's own row wins over every tag.
        let own = format!("/api/servers/{db}/thresholds");
        expect(&pool, ("POST", &own), &operator, Some(disk(0.7)), StatusCode::CREATED).await;
        let view = expect(&pool, ("GET", &effective), &viewer, None, StatusCode::OK).await;
        let threshold = find(&view["thresholds"], "metric", DISK);
        assert_eq!((&threshold["origin"], &threshold["warning"]), (&json!("server"), &json!(0.7)));
        assert!(threshold.get("tag").is_none(), "{threshold}");
        assert_eq!(names(&threshold["also_set_by"]), ["databases", "linux"]);

        // Checks layer the same way; a tag's checks run on agents.
        let checks = format!("/api/tags/{databases}/sensor_configs");
        let cpu = json!({"kind": "cpu", "interval_ms": 10_000});
        expect(&pool, ("POST", &checks), &operator, Some(cpu.clone()), StatusCode::FORBIDDEN).await;
        let check = expect(&pool, ("POST", &checks), &admin, Some(cpu), StatusCode::CREATED).await;
        let probe = json!({"kind": "port", "name": "https", "interval_ms": 30_000, "probe": "central",
                           "params": {"host": "127.0.0.1", "port": 443}});
        expect(&pool, ("POST", &checks), &admin, Some(probe), StatusCode::BAD_REQUEST).await;
        let sensors = expect(&pool, ("GET", &format!("/api/servers/{db}/sensors")), &viewer, None,
            StatusCode::OK).await;
        let sensor = find(&sensors["sensors"], "name", "cpu");
        assert_eq!((&sensor["origin"], &sensor["interval_ms"]), (&json!("tag"), &json!(10_000)));
        assert_eq!(sensor["entry_id"], check["id"]);
        assert_eq!(sensor["tag"]["name"], "databases");
        let list = expect(&pool, ("GET", &checks), &viewer, None, StatusCode::OK).await;
        assert_eq!(list["entries"][0]["tag_id"].as_str(), Some(databases.as_str()));

        // A template's alerts go on the tag too (ADR-0183).
        let postgresql = json!({"kind": "postgresql", "interval_ms": 60_000, "default_alerts": true,
                                "params": {"user": "monitorflow", "password": "pg-s3cret"}});
        expect(&pool, ("POST", &checks), &admin, Some(postgresql), StatusCode::CREATED).await;
        let alerts: Vec<String> = sqlx::query_scalar(
            "SELECT metric FROM thresholds WHERE tag_id = $1 AND metric LIKE 'monitorflow_postgresql_%'")
            .bind(Uuid::parse_str(&databases).unwrap())
            .fetch_all(&pool)
            .await
            .unwrap();
        assert!(alerts.contains(&"monitorflow_postgresql_up".to_owned()), "{alerts:?}");

        // A tag's row is changed and deleted by those who manage the tag.
        let threshold = format!("/api/thresholds/{}", id(&row));
        expect(&pool, ("PUT", &threshold), &operator, Some(disk(0.9)), StatusCode::FORBIDDEN).await;
        let changed = expect(&pool, ("PUT", &threshold), &admin, Some(disk(0.9)), StatusCode::OK).await;
        assert_eq!(changed["tag_id"].as_str(), Some(databases.as_str()));
        let check = format!("/api/sensor_configs/{}", id(&check));
        expect(&pool, ("DELETE", &check), &operator, None, StatusCode::FORBIDDEN).await;
        expect(&pool, ("DELETE", &check), &admin, None, StatusCode::NO_CONTENT).await;
        expect(&pool, ("DELETE", &threshold), &admin, None, StatusCode::NO_CONTENT).await;
        expect(&pool, ("DELETE", &threshold), &admin, None, StatusCode::NOT_FOUND).await;

        // Every change is audited with its tag.
        let created: Vec<Value> = sqlx::query_scalar(
            "SELECT details FROM audit_log WHERE action = 'threshold.create' ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(created[2]["tag_id"].as_str(), Some(databases.as_str()), "{created:?}");
        let deleted: Vec<Value> = sqlx::query_scalar(
            "SELECT details FROM audit_log WHERE action = 'sensor_config.delete'")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(deleted[0]["tag_id"].as_str(), Some(databases.as_str()), "{deleted:?}");
        let secret: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_log WHERE details::text LIKE '%pg-s3cret%'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(secret, 0);
    }

    #[sqlx::test]
    async fn a_tag_s_own_view_overlays_the_built_in_values(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let root = login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        let viewer = login(&pool, "viewer", Role::Viewer, GrantScope::Site(paris)).await;
        let databases = id(&expect(&pool, ("POST", "/api/tags"), &root,
            Some(json!({"customer_id": DEFAULT_CUSTOMER, "name": "databases"})), StatusCode::CREATED).await);
        let row = expect(&pool, ("POST", &format!("/api/tags/{databases}/thresholds")), &root,
            Some(disk(0.75)), StatusCode::CREATED).await;
        let check = json!({"kind": "systemd", "name": "services", "interval_ms": 30000,
                           "params": {"units": "postgresql.service"}});
        expect(&pool, ("POST", &format!("/api/tags/{databases}/sensor_configs")), &root,
            Some(check), StatusCode::CREATED).await;
        // A site's rows stay out of what the tag brings.
        expect(&pool, ("POST", &format!("/api/sites/{paris}/thresholds")), &root,
            Some(disk(0.8)), StatusCode::CREATED).await;

        let view = expect(&pool, ("GET", &format!("/api/tags/{databases}/thresholds/effective")),
            &viewer, None, StatusCode::OK).await;
        assert_eq!(view["tag_id"], databases.as_str());
        let threshold = find(&view["thresholds"], "metric", DISK);
        assert_eq!((&threshold["origin"], &threshold["warning"]), (&json!("tag"), &json!(0.75)));
        assert_eq!((&threshold["threshold_id"], &threshold["tag"]["name"]), (&row["id"], &json!("databases")));
        let thresholds = view["thresholds"].as_array().unwrap();
        assert!(thresholds.iter().any(|t| t["origin"] == "default"), "{view}");
        assert!(thresholds.iter().all(|t| t["origin"] != "site"), "{view}");

        let view = expect(&pool, ("GET", &format!("/api/tags/{databases}/sensors")),
            &viewer, None, StatusCode::OK).await;
        assert!(view["check_interval_ms"].as_u64().unwrap() > 0, "{view}");
        let services = find(&view["sensors"], "name", "services");
        assert_eq!((&services["origin"], &services["tag"]["name"]), (&json!("tag"), &json!("databases")));
        assert_eq!(find(&view["sensors"], "name", "cpu")["origin"], "default");

        for uri in [format!("/api/tags/{}/sensors", Uuid::new_v4()),
                    format!("/api/tags/{}/thresholds/effective", Uuid::new_v4())] {
            expect(&pool, ("GET", &uri), &viewer, None, StatusCode::NOT_FOUND).await;
        }
    }

    #[sqlx::test]
    async fn another_customer_never_reads_a_tag_s_rows(pool: PgPool) {
        let other: Uuid = sqlx::query_scalar("INSERT INTO customers (name) VALUES ('other') RETURNING id")
            .fetch_one(&pool)
            .await
            .unwrap();
        let root = login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        let stranger = login(&pool, "stranger", Role::Administrator, GrantScope::Customer(other)).await;
        let tag = id(&expect(&pool, ("POST", "/api/tags"), &root,
            Some(json!({"customer_id": DEFAULT_CUSTOMER, "name": "databases"})), StatusCode::CREATED).await);
        let row = expect(&pool, ("POST", &format!("/api/tags/{tag}/thresholds")), &root,
            Some(disk(0.9)), StatusCode::CREATED).await;
        for (method, uri, body) in [
            ("GET", format!("/api/tags/{tag}/thresholds"), None),
            ("GET", format!("/api/tags/{tag}/sensor_configs"), None),
            ("GET", format!("/api/tags/{tag}/sensors"), None),
            ("GET", format!("/api/tags/{tag}/thresholds/effective"), None),
            ("POST", format!("/api/tags/{tag}/thresholds"), Some(disk(0.5))),
            ("PUT", format!("/api/thresholds/{}", id(&row)), Some(disk(0.5))),
            ("DELETE", format!("/api/thresholds/{}", id(&row)), None),
        ] {
            expect(&pool, (method, &uri), &stranger, body, StatusCode::NOT_FOUND).await;
        }
        // A global tag is seen by all, changed by global administrators.
        let global = id(&expect(&pool, ("POST", "/api/tags"), &root,
            Some(json!({"name": "linux"})), StatusCode::CREATED).await);
        let rows = format!("/api/tags/{global}/thresholds");
        expect(&pool, ("GET", &rows), &stranger, None, StatusCode::OK).await;
        expect(&pool, ("POST", &rows), &stranger, Some(disk(0.5)), StatusCode::FORBIDDEN).await;
    }
}
