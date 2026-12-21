//! Tags (ADR-0240): who manages global and customer tags, rules that put
//! them on servers as they arrive and change, tags put by hand, the fleet's
//! filter, and the audit log. Ignored without `DATABASE_URL`.

use axum::http::StatusCode;
use monitorflow_common::time::Timestamp;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::Role;
use monitorflow_server::tags::{changed_since, evaluate, Scope};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

#[macro_use]
mod shared;
mod api_support;

use api_support::{login, send};

const TAGS: &str = "/api/tags";
const DEFAULT_CUSTOMER: Uuid = Uuid::from_u128(1);

async fn customer(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO customers (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn site(pool: &PgPool, customer: Uuid, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO sites (name, customer_id) VALUES ($1, $2) RETURNING id")
        .bind(name)
        .bind(customer)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn server(pool: &PgPool, site: Uuid, name: &str, family: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO servers (peer_id, site_id, hostname, os_family, os_version)
         VALUES ($1, $2, $1, $3, 'Debian GNU/Linux 12 (bookworm)') RETURNING id",
    )
    .bind(name)
    .bind(site)
    .bind(family)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn package(pool: &PgPool, server: Uuid, name: &str) {
    sqlx::query(
        "INSERT INTO server_packages (server_id, name, arch, version) VALUES ($1, $2, 'amd64', '1')",
    )
    .bind(server)
    .bind(name)
    .execute(pool)
    .await
    .unwrap();
}

/// The names of the tags on `server`, with how each came.
async fn tags_of(pool: &PgPool, server: Uuid) -> Vec<(String, bool, bool)> {
    sqlx::query_as(
        "SELECT t.name, st.by_hand, st.by_rule FROM server_tags st JOIN tags t ON t.id = st.tag_id
         WHERE st.server_id = $1 ORDER BY t.name",
    )
    .bind(server)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn audited(pool: &PgPool, action: &str) -> Vec<Value> {
    sqlx::query_scalar("SELECT details FROM audit_log WHERE action = $1 ORDER BY id")
        .bind(action)
        .fetch_all(pool)
        .await
        .unwrap()
}

fn names(list: &Value) -> Vec<&str> {
    list["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect()
}

db_tests! {
    #[sqlx::test]
    async fn global_and_customer_tags_have_their_managers(pool: PgPool) {
        let other = customer(&pool, "other").await;
        let paris = site(&pool, DEFAULT_CUSTOMER, "paris").await;
        let lyon = site(&pool, other, "lyon").await;
        let db = server(&pool, paris, "db-1", "debian").await;
        let web = server(&pool, lyon, "web-1", "debian").await;
        package(&pool, db, "postgresql-16").await;

        let root = login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        let admin = login(&pool, "admin", Role::Administrator, GrantScope::Customer(DEFAULT_CUSTOMER)).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Customer(DEFAULT_CUSTOMER)).await;
        let viewer = login(&pool, "viewer", Role::Viewer, GrantScope::Site(paris)).await;

        let linux = json!({"name": "linux", "color": "green", "rules": [{"system": "linux"}]});
        let (status, view) = send(&pool, "POST", TAGS, &root, Some(linux.clone())).await;
        assert_eq!(status, StatusCode::CREATED, "{view}");
        assert_eq!(view["customer_id"], Value::Null);
        assert_eq!(view["server_count"], 2, "{view}");
        // Only global administrators make global tags.
        let (status, _) = send(&pool, "POST", TAGS, &admin, Some(json!({"name": "mine"}))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let databases = json!({"customer_id": DEFAULT_CUSTOMER, "name": "databases",
                               "priority": 70, "rules": [{"software": "postgresql*"}]});
        let (status, view) = send(&pool, "POST", TAGS, &admin, Some(databases)).await;
        assert_eq!(status, StatusCode::CREATED, "{view}");
        assert_eq!(view["server_count"], 1, "{view}");
        assert_eq!(view["can_change"], true);
        let databases_id = view["id"].as_str().unwrap().to_owned();
        assert_eq!(
            tags_of(&pool, db).await,
            [("databases".into(), false, true), ("linux".into(), false, true)]
        );
        assert_eq!(tags_of(&pool, web).await, [("linux".into(), false, true)]);

        // One name means one tag on a server's page.
        let clash = json!({"customer_id": DEFAULT_CUSTOMER, "name": "Linux"});
        let (status, body) = send(&pool, "POST", TAGS, &admin, Some(clash)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        let (status, _) = send(&pool, "POST", TAGS, &root, Some(json!({"name": "DATABASES"}))).await;
        assert_eq!(status, StatusCode::CONFLICT);
        // Another customer may use the name.
        let theirs = json!({"customer_id": other, "name": "databases"});
        let (status, _) = send(&pool, "POST", TAGS, &root, Some(theirs)).await;
        assert_eq!(status, StatusCode::CREATED);

        // Operators put tags by hand but do not make them.
        let (status, _) = send(
            &pool, "POST", TAGS, &operator,
            Some(json!({"customer_id": DEFAULT_CUSTOMER, "name": "web"})),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // A viewer of one site sees the global tags and its customer's,
        // never another's, and no rules.
        let (status, list) = send(&pool, "GET", TAGS, &viewer, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(names(&list), ["linux", "databases"]);
        assert_eq!(list["tags"][0]["rules"], Value::Null);
        assert_eq!(list["tags"][1]["can_change"], false);
        let (status, _) = send(&pool, "PUT", &format!("{TAGS}/{databases_id}"), &viewer,
                               Some(json!({"name": "dbs"}))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // The administrator sees its rules.
        let (_, list) = send(&pool, "GET", &format!("{TAGS}?customer_id={DEFAULT_CUSTOMER}"), &admin, None).await;
        assert_eq!(list["tags"][1]["rules"][0]["software"], "postgresql*");

        let audit = audited(&pool, "tag.create").await;
        assert_eq!(audit.len(), 3);
        assert_eq!(audit[1]["name"], "databases");
        assert_eq!(audit[1]["priority"], 70);
    }

    #[sqlx::test]
    async fn rules_follow_servers_as_they_arrive_and_change(pool: PgPool) {
        let paris = site(&pool, DEFAULT_CUSTOMER, "paris").await;
        let lyon = site(&pool, DEFAULT_CUSTOMER, "lyon").await;
        let root = login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        let web = json!({"customer_id": DEFAULT_CUSTOMER, "name": "web", "rules": [
            {"hostname": "WEB-*", "site_id": paris},
            {"service": "nginx"},
            {"service": "world wide web*"},
            {"version": "*trixie*", "system": "windows"}
        ]});
        let (status, view) = send(&pool, "POST", TAGS, &root, Some(web)).await;
        assert_eq!(status, StatusCode::CREATED, "{view}");
        assert_eq!(view["server_count"], 0);

        // Machines that arrive later, the next pass of the rules.
        let web_1 = server(&pool, paris, "web-1", "debian").await;
        let web_2 = server(&pool, lyon, "web-2", "debian").await;
        let proxy = server(&pool, lyon, "proxy", "rhel").await;
        let iis = server(&pool, lyon, "iis-1", "windows").await;
        let discovered = |server: Uuid, report: Value| {
            sqlx::query(
                "INSERT INTO server_discovery (server_id, report, reported_at) VALUES ($1, $2, now())",
            )
            .bind(server)
            .bind(report)
        };
        discovered(proxy, json!({"services": ["nginx.service"]})).execute(&pool).await.unwrap();
        let w3svc = json!({"services": [], "windows_services": [
            {"name": "W3SVC", "display_name": "World Wide Web Publishing Service"}]});
        discovered(iis, w3svc).execute(&pool).await.unwrap();
        let mut conn = pool.acquire().await.unwrap();
        let changed = evaluate(&mut conn, Scope::Servers(&[web_1, web_2, proxy, iis])).await.unwrap();
        assert_eq!((changed.added, changed.removed), (3, 0));
        assert_eq!(tags_of(&pool, iis).await, [("web".into(), false, true)]);
        assert_eq!(tags_of(&pool, web_1).await, [("web".into(), false, true)]);
        assert!(tags_of(&pool, web_2).await.is_empty(), "web-2 is in lyon");
        assert_eq!(tags_of(&pool, proxy).await, [("web".into(), false, true)]);

        // Put by hand as well, it stays when its rule stops matching.
        let (status, body) = send(&pool, "PUT", &format!("/api/servers/{proxy}/tags"), &root,
            Some(json!({"tag_ids": [view["id"]]}))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["tags"][0]["by_hand"], true);
        assert_eq!(body["tags"][0]["by_rule"], true);
        // An agent seen again is no change; a new name is.
        let since: Timestamp = sqlx::query_scalar("SELECT now()").fetch_one(&pool).await.unwrap();
        sqlx::query("UPDATE servers SET last_seen_at = now()").execute(&pool).await.unwrap();
        assert!(changed_since(&mut conn, since).await.unwrap().is_empty());
        sqlx::query("UPDATE servers SET hostname = 'app-1' WHERE id = $1").bind(web_1)
            .execute(&pool).await.unwrap();
        assert_eq!(changed_since(&mut conn, since).await.unwrap(), [web_1]);
        sqlx::query("DELETE FROM server_discovery").execute(&pool).await.unwrap();
        let changed = evaluate(&mut conn, Scope::Everything).await.unwrap();
        assert_eq!((changed.added, changed.removed), (0, 3));
        assert!(tags_of(&pool, web_1).await.is_empty());
        assert_eq!(tags_of(&pool, proxy).await, [("web".into(), true, false)]);
        // Twice is the same answer.
        let changed = evaluate(&mut conn, Scope::Everything).await.unwrap();
        assert!(!changed.any());

        // The preview says what rules would match, saving nothing.
        let preview = json!({"customer_id": DEFAULT_CUSTOMER, "rules": [{"hostname": "web-?"}]});
        let (status, body) = send(&pool, "POST", "/api/tags/preview", &root, Some(preview)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["total"], 1);
        assert_eq!(body["servers"][0]["hostname"], "web-2");
    }

    #[sqlx::test]
    async fn tags_by_hand_stay_within_their_customer(pool: PgPool) {
        let other = customer(&pool, "other").await;
        let paris = site(&pool, DEFAULT_CUSTOMER, "paris").await;
        let lyon = site(&pool, other, "lyon").await;
        let mine = server(&pool, paris, "web-1", "debian").await;
        let theirs = server(&pool, lyon, "web-2", "debian").await;
        let root = login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(paris)).await;
        let viewer = login(&pool, "viewer", Role::Viewer, GrantScope::Site(paris)).await;
        let make = |customer: Option<Uuid>, name: &str| json!({"customer_id": customer, "name": name});
        let (_, prod) = send(&pool, "POST", TAGS, &root, Some(make(Some(DEFAULT_CUSTOMER), "prod"))).await;
        let (_, critical) = send(&pool, "POST", TAGS, &root, Some(make(None, "critical"))).await;
        let (_, other_tag) = send(&pool, "POST", TAGS, &root, Some(make(Some(other), "prod"))).await;

        let uri = format!("/api/servers/{mine}/tags");
        let set = |ids: Vec<&Value>| Some(json!({"tag_ids": ids}));
        let (status, body) = send(&pool, "PUT", &uri, &operator,
                                  set(vec![&prod["id"], &critical["id"]])).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(names(&body), ["critical", "prod"]);
        // Another customer's tag never goes on it, through the API or SQL.
        let (status, _) = send(&pool, "PUT", &uri, &operator, set(vec![&other_tag["id"]])).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let refused = sqlx::query("INSERT INTO server_tags (server_id, tag_id, by_hand) VALUES ($1, $2, true)")
            .bind(theirs)
            .bind(Uuid::parse_str(prod["id"].as_str().unwrap()).unwrap())
            .execute(&pool)
            .await
            .unwrap_err();
        assert!(refused.to_string().contains("cannot go on a server of another"), "{refused}");
        // A viewer reads but does not tag.
        let (status, _) = send(&pool, "PUT", &uri, &viewer, set(vec![])).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // The fleet shows them and filters by them.
        let (_, list) = send(&pool, "GET", &format!("/api/servers?tag_id={}", prod["id"].as_str().unwrap()), &viewer, None).await;
        assert_eq!(list["servers"].as_array().unwrap().len(), 1, "{list}");
        assert_eq!(list["servers"][0]["tags"][1]["name"], "prod");
        assert_eq!(list["servers"][0]["tags"][1]["by_hand"], true);
        let (_, detail) = send(&pool, "GET", &format!("/api/servers/{mine}"), &viewer, None).await;
        assert_eq!(detail["tags"][0]["name"], "critical");
        let (_, summary) = send(&pool, "GET", &format!("/api/servers/summary?tag_id={}", critical["id"].as_str().unwrap()), &root, None).await;
        assert_eq!(summary["total"], 1, "{summary}");

        // Taking one off by hand; removing a tag takes it off every server.
        let (status, body) = send(&pool, "PUT", &uri, &operator, set(vec![&critical["id"]])).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(names(&body), ["critical"]);
        let audit = audited(&pool, "server.tags").await;
        assert_eq!(audit.last().unwrap()["names"], json!(["critical"]));
        let critical_uri = format!("{TAGS}/{}", critical["id"].as_str().unwrap());
        let (status, _) = send(&pool, "DELETE", &critical_uri, &operator, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = send(&pool, "DELETE", &critical_uri, &root, None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(tags_of(&pool, mine).await.is_empty());
        assert_eq!(audited(&pool, "tag.delete").await[0]["name"], "critical");
        let (status, _) = send(&pool, "GET", &critical_uri, &root, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}
