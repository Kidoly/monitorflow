//! A tag's checks and thresholds (ADR-0240): the layer between the site
//! and the server, the higher priority then the first name winning between
//! two tags, and the revisions that make agents and the engine reload.
//! Ignored without `DATABASE_URL`.

use monitorflow_server::alerting::store::AlertStore;
use monitorflow_server::sensor_config::SensorConfigStore;
use sqlx::PgPool;
use uuid::Uuid;

#[macro_use]
mod shared;

/// A metric without a built-in threshold, so only the rows below count.
const LOAD: &str = "monitorflow_load_per_cpu";

async fn site(pool: &PgPool) -> Uuid {
    sqlx::query_scalar("INSERT INTO sites (name) VALUES ('paris') RETURNING id")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn server(pool: &PgPool, site: Uuid, peer: &str, kind: &str) -> Uuid {
    // A device's family is `device`, and it has an address (ADR-0148).
    sqlx::query_scalar(
        "INSERT INTO servers (peer_id, site_id, hostname, kind, os_family, address,
                              awaiting_agent, package_updates)
         VALUES ($1, $2, $1, $3, CASE $3 WHEN 'device' THEN 'device' ELSE 'debian' END,
                 CASE $3 WHEN 'device' THEN '10.0.0.2' END, false, false)
         RETURNING id",
    )
    .bind(peer)
    .bind(site)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn tag(pool: &PgPool, name: &str, priority: i16) -> Uuid {
    sqlx::query_scalar("INSERT INTO tags (name, priority) VALUES ($1, $2) RETURNING id")
        .bind(name)
        .bind(priority)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn put(pool: &PgPool, server: Uuid, tag: Uuid) {
    sqlx::query("INSERT INTO server_tags (server_id, tag_id, by_hand) VALUES ($1, $2, true)")
        .bind(server)
        .bind(tag)
        .execute(pool)
        .await
        .unwrap();
}

/// A `cpu` check every `interval_ms` for a site, a server or a tag.
async fn cpu_every(
    pool: &PgPool,
    owner: (Option<Uuid>, Option<Uuid>, Option<Uuid>),
    interval_ms: i64,
) {
    sqlx::query(
        "INSERT INTO sensor_configs (site_id, server_id, tag_id, kind, name, interval_ms)
         VALUES ($1, $2, $3, 'cpu', 'cpu', $4)",
    )
    .bind(owner.0)
    .bind(owner.1)
    .bind(owner.2)
    .bind(interval_ms)
    .execute(pool)
    .await
    .unwrap();
}

/// A LOAD warning at `warning` for a site, a server or a tag.
async fn load_warning(
    pool: &PgPool,
    owner: (Option<Uuid>, Option<Uuid>, Option<Uuid>),
    warning: f64,
) {
    sqlx::query(
        "INSERT INTO thresholds (site_id, server_id, tag_id, metric, comparison, warning)
         VALUES ($1, $2, $3, $4, '>', $5)",
    )
    .bind(owner.0)
    .bind(owner.1)
    .bind(owner.2)
    .bind(LOAD)
    .bind(warning)
    .execute(pool)
    .await
    .unwrap();
}

async fn cpu_interval(store: &SensorConfigStore, peer: &str) -> u64 {
    let resolved = store.load(peer).await.unwrap().unwrap();
    resolved
        .sensors
        .iter()
        .find(|s| s.name == "cpu")
        .unwrap()
        .interval_ms
}

async fn warning(store: &AlertStore, peer: &str) -> Option<f64> {
    let rules = store.load_rules(peer).await.unwrap().unwrap();
    rules.rules.lookup(LOAD, "total").and_then(|r| r.warning)
}

async fn revisions(pool: &PgPool, server: Uuid) -> (i64, i64) {
    sqlx::query_as("SELECT sensor_revision, threshold_revision FROM servers WHERE id = $1")
        .bind(server)
        .fetch_one(pool)
        .await
        .unwrap()
}

db_tests! {
    #[sqlx::test]
    async fn tags_come_between_the_site_and_the_server(pool: PgPool) {
        let paris = site(&pool).await;
        let db = server(&pool, paris, "db-1", "agent").await;
        let switch = server(&pool, paris, "switch-1", "device").await;
        let linux = tag(&pool, "linux", 50).await;
        let databases = tag(&pool, "databases", 70).await;
        let checks = SensorConfigStore::new(pool.clone());
        let engine = AlertStore::new(pool.clone());

        cpu_every(&pool, (Some(paris), None, None), 30_000).await;
        load_warning(&pool, (Some(paris), None, None), 0.8).await;
        cpu_every(&pool, (None, None, Some(linux)), 20_000).await;
        load_warning(&pool, (None, None, Some(linux)), 0.7).await;
        cpu_every(&pool, (None, None, Some(databases)), 10_000).await;
        load_warning(&pool, (None, None, Some(databases)), 0.6).await;

        // Without tags, the site's rows.
        assert_eq!(cpu_interval(&checks, "db-1").await, 30_000);
        assert_eq!(warning(&engine, "db-1").await, Some(0.8));

        // Putting a tag that has rows bumps both revisions.
        let before = revisions(&pool, db).await;
        put(&pool, db, linux).await;
        let after = revisions(&pool, db).await;
        assert!(after.0 > before.0 && after.1 > before.1, "{before:?} {after:?}");
        assert_eq!(cpu_interval(&checks, "db-1").await, 20_000);
        assert_eq!(warning(&engine, "db-1").await, Some(0.7));

        // The higher priority wins, whatever the order they came in.
        put(&pool, db, databases).await;
        assert_eq!(cpu_interval(&checks, "db-1").await, 10_000);
        assert_eq!(warning(&engine, "db-1").await, Some(0.6));
        // At the same priority, the first name; a new priority bumps.
        let before = revisions(&pool, db).await;
        sqlx::query("UPDATE tags SET priority = 50 WHERE id = $1")
            .bind(databases)
            .execute(&pool)
            .await
            .unwrap();
        assert!(revisions(&pool, db).await.0 > before.0);
        assert_eq!(cpu_interval(&checks, "db-1").await, 10_000, "databases before linux");
        sqlx::query("UPDATE tags SET name = 'pg' WHERE id = $1")
            .bind(databases)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(cpu_interval(&checks, "db-1").await, 20_000, "linux before pg");
        assert_eq!(warning(&engine, "db-1").await, Some(0.7));

        // The server's own row still wins over every tag.
        cpu_every(&pool, (None, Some(db), None), 5_000).await;
        load_warning(&pool, (None, Some(db), None), 0.5).await;
        assert_eq!(cpu_interval(&checks, "db-1").await, 5_000);
        assert_eq!(warning(&engine, "db-1").await, Some(0.5));

        // A device runs no tag's checks, but its thresholds apply.
        put(&pool, switch, linux).await;
        let device = checks.load("switch-1").await.unwrap().unwrap();
        assert!(device.sensors.is_empty());
        assert_eq!(warning(&engine, "switch-1").await, Some(0.7));

        // A tag without rows changes nothing when put on.
        let empty = tag(&pool, "empty", 90).await;
        let before = revisions(&pool, db).await;
        put(&pool, db, empty).await;
        assert_eq!(revisions(&pool, db).await, before);

        // Taking a tag off, or changing its rows, bumps its servers.
        let before = revisions(&pool, switch).await;
        sqlx::query("DELETE FROM server_tags WHERE server_id = $1")
            .bind(switch)
            .execute(&pool)
            .await
            .unwrap();
        let after = revisions(&pool, switch).await;
        assert!(after.0 > before.0 && after.1 > before.1);
        let before = revisions(&pool, db).await;
        sqlx::query("UPDATE thresholds SET warning = 0.65 WHERE tag_id = $1")
            .bind(linux)
            .execute(&pool)
            .await
            .unwrap();
        assert!(revisions(&pool, db).await.1 > before.1);
        // Removing a tag removes its rows.
        sqlx::query("DELETE FROM tags WHERE id = $1").bind(linux).execute(&pool).await.unwrap();
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM thresholds WHERE tag_id IS NOT NULL")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, 1, "the pg tag's");
    }

    #[sqlx::test]
    async fn a_row_belongs_to_one_owner_and_a_tag_runs_no_probe(pool: PgPool) {
        let paris = site(&pool).await;
        let db = server(&pool, paris, "db-1", "agent").await;
        let linux = tag(&pool, "linux", 50).await;
        let refused = sqlx::query(
            "INSERT INTO sensor_configs (site_id, tag_id, kind, name, interval_ms)
             VALUES ($1, $2, 'cpu', 'cpu', 60000)",
        )
        .bind(paris)
        .bind(linux)
        .execute(&pool)
        .await
        .unwrap_err();
        assert!(refused.to_string().contains("sensor_configs_owner"), "{refused}");
        let refused = sqlx::query(
            "INSERT INTO sensor_configs (tag_id, kind, name, interval_ms, probe, params)
             VALUES ($1, 'ping', 'ping', 60000, 'central', '{\"host\": \"10.0.0.1\"}')",
        )
        .bind(linux)
        .execute(&pool)
        .await
        .unwrap_err();
        assert!(refused.to_string().contains("sensor_configs_probe_shape"), "{refused}");
        let refused = sqlx::query(
            "INSERT INTO thresholds (server_id, tag_id, metric, comparison, warning)
             VALUES ($1, $2, $3, '>', 0.5)",
        )
        .bind(db)
        .bind(linux)
        .bind(LOAD)
        .execute(&pool)
        .await
        .unwrap_err();
        assert!(refused.to_string().contains("thresholds_owner"), "{refused}");
        // One row per check and tag.
        cpu_every(&pool, (None, None, Some(linux)), 20_000).await;
        let twice = sqlx::query(
            "INSERT INTO sensor_configs (tag_id, kind, name, interval_ms) VALUES ($1, 'cpu', 'cpu', 30000)",
        )
        .bind(linux)
        .execute(&pool)
        .await
        .unwrap_err();
        assert!(twice.to_string().contains("sensor_configs_key"), "{twice}");
    }
}
