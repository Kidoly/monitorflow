//! Tags (ADR-0240): who manages global and customer tags, what each user
//! sees, and the audit log. Ignored without `DATABASE_URL`.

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

        let root = login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        let admin = login(&pool, "admin", Role::Administrator, GrantScope::Customer(DEFAULT_CUSTOMER)).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Customer(DEFAULT_CUSTOMER)).await;
        let viewer = login(&pool, "viewer", Role::Viewer, GrantScope::Site(paris)).await;

        let linux = json!({"name": "linux", "color": "green"});
        let (status, view) = send(&pool, "POST", TAGS, &root, Some(linux)).await;
        assert_eq!(status, StatusCode::CREATED, "{view}");
        assert_eq!(view["customer_id"], Value::Null);
        assert_eq!(view["priority"], 50);
        let linux_id = view["id"].as_str().unwrap().to_owned();
        // Only global administrators make global tags.
        let (status, _) = send(&pool, "POST", TAGS, &admin, Some(json!({"name": "mine"}))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let databases = json!({"customer_id": DEFAULT_CUSTOMER, "name": "databases", "priority": 70});
        let (status, view) = send(&pool, "POST", TAGS, &admin, Some(databases)).await;
        assert_eq!(status, StatusCode::CREATED, "{view}");
        assert_eq!(view["can_change"], true);
        let databases_id = view["id"].as_str().unwrap().to_owned();

        // One name means one tag on a server's page.
        let clash = json!({"customer_id": DEFAULT_CUSTOMER, "name": "Linux"});
        let (status, body) = send(&pool, "POST", TAGS, &admin, Some(clash)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        let (status, _) = send(&pool, "POST", TAGS, &root, Some(json!({"name": "DATABASES"}))).await;
        assert_eq!(status, StatusCode::CONFLICT);
        // Another customer may use the name.
        let theirs = json!({"customer_id": other, "name": "databases"});
        let (status, theirs) = send(&pool, "POST", TAGS, &root, Some(theirs)).await;
        assert_eq!(status, StatusCode::CREATED);

        // Operators do not make tags.
        let (status, _) = send(
            &pool, "POST", TAGS, &operator,
            Some(json!({"customer_id": DEFAULT_CUSTOMER, "name": "web"})),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // A customer's tag goes on that customer's servers only.
        let put = |server: Uuid, tag: &str| {
            sqlx::query("INSERT INTO server_tags (server_id, tag_id, by_hand) VALUES ($1, $2, true)")
                .bind(server)
                .bind(Uuid::parse_str(tag).unwrap())
        };
        put(db, &linux_id).execute(&pool).await.unwrap();
        put(web, &linux_id).execute(&pool).await.unwrap();
        put(db, &databases_id).execute(&pool).await.unwrap();
        let refused = put(web, &databases_id).execute(&pool).await.unwrap_err();
        assert!(refused.to_string().contains("cannot go on a server of another"), "{refused}");

        // A viewer of one site sees the global tags and its customer's,
        // never another's, and counts only the servers it reads.
        let (status, list) = send(&pool, "GET", TAGS, &viewer, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(names(&list), ["linux", "databases"]);
        assert_eq!(list["tags"][0]["server_count"], 1);
        assert_eq!(list["tags"][1]["can_change"], false);
        let uri = format!("{TAGS}/{}", theirs["id"].as_str().unwrap());
        let (status, _) = send(&pool, "GET", &uri, &viewer, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = send(&pool, "PUT", &format!("{TAGS}/{databases_id}"), &viewer,
                               Some(json!({"name": "dbs"}))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (_, list) = send(&pool, "GET", TAGS, &root, None).await;
        assert_eq!(list["tags"][0]["server_count"], 2);

        // A change keeps the customer; removing the tag takes it off.
        let (status, view) = send(&pool, "PUT", &format!("{TAGS}/{databases_id}"), &admin,
                                  Some(json!({"name": "dbs", "color": "blue"}))).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!((view["name"].as_str(), view["priority"].as_u64()), (Some("dbs"), Some(50)));
        let (status, _) = send(&pool, "DELETE", &format!("{TAGS}/{databases_id}"), &admin, None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM server_tags WHERE server_id = $1")
            .bind(db)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, 1);

        let audit = audited(&pool, "tag.create").await;
        assert_eq!(audit.len(), 3);
        assert_eq!(audit[1]["name"], "databases");
        assert_eq!(audit[1]["priority"], 70);
        assert_eq!(audited(&pool, "tag.update").await[0]["name"], "dbs");
        assert_eq!(audited(&pool, "tag.delete").await[0]["name"], "dbs");
    }
}
