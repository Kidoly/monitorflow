//! `GET /api/audit-log/chain` (ADR-0236): who may read it, what it says
//! once a row was changed behind the triggers, and the minute an answer is
//! kept. Ignored without `DATABASE_URL`.

use axum::http::StatusCode;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::{ApiSettings, ApiState, Role};
use monitorflow_server::grpc::Registry;
use sqlx::PgPool;
use uuid::Uuid;

#[macro_use]
mod shared;
mod api_support;

use api_support::{login, send, send_to};

const CHAIN: &str = "/api/audit-log/chain";

db_tests! {
    #[sqlx::test]
    async fn global_administrators_see_whether_the_chain_holds(pool: PgPool) {
        let admin = login(&pool, "alice", Role::Administrator, GrantScope::Global).await;
        let customer: Uuid = sqlx::query_scalar("INSERT INTO customers (name) VALUES ('acme') RETURNING id")
            .fetch_one(&pool)
            .await
            .unwrap();
        let customer_admin = login(&pool, "bob", Role::Administrator, GrantScope::Customer(customer)).await;
        let operator = login(&pool, "carol", Role::Operator, GrantScope::Global).await;
        for cookie in [&customer_admin, &operator] {
            let (status, _) = send(&pool, "GET", CHAIN, cookie, None).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }

        sqlx::query("INSERT INTO audit_log (actor_kind, actor_id, action) VALUES ('user', 'alice', 'site.update')")
            .execute(&pool)
            .await
            .unwrap();
        let state = ApiState::new(pool.clone(), Registry::default(), ApiSettings::default());
        let (status, body) = send_to(state.clone(), "GET", CHAIN, &admin, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["valid"], true, "{body}");
        assert_eq!(body["reason"], serde_json::Value::Null);
        let entries = body["entries"].as_u64().unwrap();
        assert!(entries >= 1, "{body}");
        assert_eq!(body["head_hash"].as_str().map(str::len), Some(64));

        // Changed behind the triggers, as a superuser can.
        let mut conn = pool.acquire().await.unwrap();
        for sql in [
            "SET session_replication_role = replica",
            "UPDATE audit_log SET actor_id = 'mallory' WHERE action = 'site.update'",
        ] {
            sqlx::query(sql).execute(&mut *conn).await.unwrap();
        }
        // The same central server gives the same answer within the minute.
        let (_, again) = send_to(state, "GET", CHAIN, &admin, None).await;
        assert_eq!(again, body);
        // Another one checks anew and finds the entry.
        let (status, body) = send(&pool, "GET", CHAIN, &admin, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["valid"], false, "{body}");
        assert_eq!(body["reason"], "hash");
        assert_eq!(body["broken_at"]["action"], "site.update");
        assert!(body["broken_at"]["seq"].as_i64().is_some(), "{body}");
    }
}
