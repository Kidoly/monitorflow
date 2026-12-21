//! What the AI reads to suggest checks (ADR-0239), from PostgreSQL:
//! every part, bounded to the server and its last 30 days, redacted.
//! Ignored without `DATABASE_URL`.

use monitorflow_common::time::Timestamp;
use monitorflow_server::api::ai_suggestions::context;
use monitorflow_server::discovery::{self, Discovered};
use monitorflow_server::remediation::language::Language;
use serde_json::Value;
use sqlx::PgPool;

#[macro_use]
mod alert_common;

use alert_common::{incident, server, site};

const TOKEN: &str = "Zx8qWm3LpR7vT2nK9sY4bH6cJ1dF5gQ0";

db_tests! {
    #[sqlx::test]
    async fn the_ai_reads_every_part_of_one_server_redacted(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let web = server(&pool, "web-01", paris).await;
        let other = server(&pool, "web-02", paris).await;
        let found = Discovered {
            services: vec!["nginx.service".into(), "postgresql@16-main.service".into()],
            ..Discovered::default()
        };
        assert!(discovery::record(&pool, "web-01", Timestamp::now(), &found, 0).await.unwrap());
        sqlx::query(
            "INSERT INTO sensor_configs (server_id, kind, name, interval_ms, params)
             VALUES ($1, 'http', 'http_shop', 60000, $2)",
        )
        .bind(web)
        .bind(serde_json::json!({
            "url": "https://shop.example.com/",
            "headers": format!("Authorization: Bearer {TOKEN}"),
        }))
        .execute(&pool)
        .await
        .unwrap();
        incident(&pool, web, "monitorflow_service_nginx_active", &[]).await;
        let old = incident(&pool, web, "monitorflow_port_25_up", &[]).await;
        sqlx::query("UPDATE incidents SET opened_at = now() - interval '31 days' WHERE id = $1")
            .bind(old)
            .execute(&pool)
            .await
            .unwrap();
        incident(&pool, other, "monitorflow_port_3306_up", &[]).await;

        let target = context::server(&pool, web).await.unwrap().unwrap();
        assert_eq!((target.site, target.hostname.as_str()), (paris, "web-01"));
        let request = context::request(&pool, &target, Language::Fr).await.unwrap();
        assert!(request.system_prompt.contains("`systemd`"));
        assert!(request.system_prompt.contains("in French"));

        let titles: Vec<&str> = request.context.iter().map(|b| b.title.as_str()).collect();
        assert_eq!(titles, [
            "The server",
            "What its agent found running",
            "Its checks",
            "Its alerts",
            "Its incidents of the last 30 days",
            "Checks suggested without AI",
            "Checks suggested by the AI before",
        ]);
        let part = |title: &str| {
            request.context.iter().find(|b| b.title == title).unwrap().content.clone()
        };
        assert!(part("What its agent found running").contains("postgresql@16-main.service"));
        let checks = part("Its checks");
        assert!(checks.contains("http_shop") && checks.contains("shop.example.com"));
        assert!(!checks.contains(TOKEN), "{checks}");
        let incidents: Value = serde_json::from_str(&part("Its incidents of the last 30 days")).unwrap();
        let metrics: Vec<&str> =
            incidents.as_array().unwrap().iter().map(|i| i["metric"].as_str().unwrap()).collect();
        assert_eq!(metrics, ["monitorflow_service_nginx_active"]);
        assert!(part("Checks suggested without AI").contains("postgresql"));
        assert_eq!(part("Checks suggested by the AI before"), "[]");

        // A server the agent has not described yet.
        let quiet = context::server(&pool, other).await.unwrap().unwrap();
        let request = context::request(&pool, &quiet, Language::En).await.unwrap();
        assert_eq!(request.context[1].content, "null");
        assert_eq!(request.context[5].content, "[]");
    }
}
