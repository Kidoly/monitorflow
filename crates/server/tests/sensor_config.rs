//! `sensor_configs`: schema checks, precedence of site and server rows over
//! the built-in defaults, and revisions (ADR-0016).

use monitorflow_common::time::Timestamp;

use monitorflow_server::sensor_config::{Applied, Problem, SensorConfigStore, Spec};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

#[macro_use]
mod shared;

const CHECK_VIOLATION: &str = "23514";
const UNIQUE_VIOLATION: &str = "23505";

async fn site(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO sites (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn server(pool: &PgPool, peer_id: &str, site_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO servers (peer_id, site_id, hostname, os_family)
         VALUES ($1, $2, $1, 'debian') RETURNING id",
    )
    .bind(peer_id)
    .bind(site_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Inserts a row for a site (`site_id`) or a server (`server_id`).
async fn insert(
    pool: &PgPool,
    owner: (Option<Uuid>, Option<Uuid>),
    name: &str,
    instance: &str,
    interval_ms: i64,
    params: serde_json::Value,
    enabled: bool,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO sensor_configs (site_id, server_id, kind, name, instance, interval_ms, params, enabled)
         VALUES ($1, $2, $3, $3, $4, $5, $6, $7) RETURNING id",
    )
    .bind(owner.0)
    .bind(owner.1)
    .bind(name)
    .bind(instance)
    .bind(interval_ms)
    .bind(params)
    .bind(enabled)
    .fetch_one(pool)
    .await
}

fn sqlstate<T: std::fmt::Debug>(result: Result<T, sqlx::Error>) -> String {
    let err = result.expect_err("statement should fail");
    err.as_database_error()
        .and_then(|e| e.code())
        .unwrap_or_else(|| panic!("not a database error: {err}"))
        .into_owned()
}

fn keys(specs: &[Spec]) -> Vec<(&str, &str, u64)> {
    specs
        .iter()
        .map(|s| (s.name.as_str(), s.instance.as_str(), s.interval_ms))
        .collect()
}

async fn revision(store: &SensorConfigStore, peer_id: &str) -> u64 {
    store.load(peer_id).await.unwrap().unwrap().revision
}

db_tests! {
    #[sqlx::test]
    async fn rows_follow_the_sensor_model(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let web = server(&pool, "web-01", paris).await;
        let at_site = (Some(paris), None);
        insert(&pool, at_site, "port", "22", 10_000, json!({"port": 22}), true).await.unwrap();
        // Exactly one owner.
        assert_eq!(sqlstate(insert(&pool, (None, None), "cpu", "", 60_000, json!({}), true).await), CHECK_VIOLATION);
        assert_eq!(sqlstate(insert(&pool, (Some(paris), Some(web)), "cpu", "", 60_000, json!({}), true).await), CHECK_VIOLATION);
        // ADR-0012 names and intervals.
        for (name, instance, interval) in [("CPU", "", 60_000), ("cpu", "a\nb", 60_000), ("cpu", "", 999), ("cpu", "", 86_400_001)] {
            assert_eq!(sqlstate(insert(&pool, at_site, name, instance, interval, json!({}), true).await), CHECK_VIOLATION, "{name} {instance:?} {interval}");
        }
        // Flat objects of scalars only.
        for params in [json!([1]), json!({"a": {"b": 1}}), json!({"a": [1]}), json!({"a": null})] {
            assert_eq!(sqlstate(insert(&pool, at_site, "cpu", "", 60_000, params.clone(), true).await), CHECK_VIOLATION, "{params}");
        }
        // A timeout longer than the interval.
        let long_timeout = sqlx::query(
            "INSERT INTO sensor_configs (site_id, kind, name, interval_ms, timeout_ms) VALUES ($1, 'cpu', 'cpu', 5000, 6000)",
        )
        .bind(paris)
        .execute(&pool)
        .await;
        assert_eq!(sqlstate(long_timeout), CHECK_VIOLATION);
        // (name, instance) is unique per owner, and may repeat across owners.
        assert_eq!(sqlstate(insert(&pool, at_site, "port", "22", 20_000, json!({}), true).await), UNIQUE_VIOLATION);
        insert(&pool, (None, Some(web)), "port", "22", 20_000, json!({}), true).await.unwrap();
    }

    #[sqlx::test]
    async fn server_rows_override_site_rows_which_override_defaults(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let lyon = site(&pool, "lyon").await;
        let web = server(&pool, "web-01", paris).await;
        server(&pool, "db-01", paris).await;
        server(&pool, "app-01", lyon).await;
        let store = SensorConfigStore::new(pool.clone());

        // Nothing configured: the built-in defaults.
        let defaults = store.load("web-01").await.unwrap().unwrap();
        assert_eq!(
            keys(&defaults.sensors),
            [("cpu", "", 60_000), ("disk", "", 60_000), ("diskio", "", 60_000), ("memory", "", 60_000), ("net", "", 60_000)]
        );
        assert!(store.load("nobody").await.unwrap().is_none());

        let (at_paris, at_web) = ((Some(paris), None), (None, Some(web)));
        insert(&pool, at_paris, "cpu", "", 30_000, json!({}), true).await.unwrap();
        insert(&pool, at_paris, "port", "22", 10_000, json!({"port": 22, "host": "localhost"}), true).await.unwrap();
        insert(&pool, at_paris, "port", "443", 10_000, json!({}), true).await.unwrap();
        insert(&pool, at_paris, "disk", "", 60_000, json!({}), false).await.unwrap();
        insert(&pool, at_web, "cpu", "", 5_000, json!({}), true).await.unwrap();
        insert(&pool, at_web, "port", "443", 10_000, json!({}), false).await.unwrap();
        insert(&pool, at_web, "service", "nginx", 15_000, json!({"unit": "nginx"}), true).await.unwrap();
        insert(&pool, (Some(lyon), None), "memory", "", 1_000, json!({}), false).await.unwrap();

        let web = store.load("web-01").await.unwrap().unwrap();
        assert_eq!(
            keys(&web.sensors),
            [
                ("cpu", "", 5_000),
                ("diskio", "", 60_000),
                ("memory", "", 60_000),
                ("net", "", 60_000),
                ("port", "22", 10_000),
                ("service", "nginx", 15_000)
            ]
        );
        let port = &web.sensors[4];
        assert_eq!((port.params["port"].as_str(), port.params["host"].as_str()), ("22", "localhost"));
        assert_eq!(web.sensors[5].params["unit"], "nginx");

        // Another server of the site sees the site rows only.
        let db = store.load("db-01").await.unwrap().unwrap();
        assert_eq!(
            keys(&db.sensors),
            [
                ("cpu", "", 30_000),
                ("diskio", "", 60_000),
                ("memory", "", 60_000),
                ("net", "", 60_000),
                ("port", "22", 10_000),
                ("port", "443", 10_000)
            ]
        );
        // Another site's rows stay there.
        let app = store.load("app-01").await.unwrap().unwrap();
        assert_eq!(keys(&app.sensors), [("cpu", "", 60_000), ("disk", "", 60_000), ("diskio", "", 60_000), ("net", "", 60_000)]);
    }

    #[sqlx::test]
    async fn a_site_interval_applies_to_its_builtin_checks_and_moves_the_revision(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let lyon = site(&pool, "lyon").await;
        let web = server(&pool, "web-01", paris).await;
        server(&pool, "app-01", lyon).await;
        let store = SensorConfigStore::new(pool.clone());
        insert(&pool, (Some(paris), None), "port", "22", 30_000, json!({"port": 22}), true).await.unwrap();
        insert(&pool, (None, Some(web)), "cpu", "", 10_000, json!({}), true).await.unwrap();
        let before = revision(&store, "web-01").await;

        let set = |ms: Option<i32>| {
            sqlx::query("UPDATE sites SET check_interval_ms = $2 WHERE id = $1").bind(paris).bind(ms).execute(&pool)
        };
        set(Some(3_600_000)).await.unwrap();
        let after = revision(&store, "web-01").await;
        assert!(after > before);
        let web_config = store.load("web-01").await.unwrap().unwrap();
        assert_eq!(
            keys(&web_config.sensors),
            [("cpu", "", 10_000), ("disk", "", 3_600_000), ("diskio", "", 3_600_000), ("memory", "", 3_600_000), ("net", "", 3_600_000), ("port", "22", 30_000)]
        );
        // The timeout sent to the agent scales with the interval.
        let proto = web_config.to_proto();
        assert_eq!((proto.sensors[0].timeout_ms, proto.sensors[1].timeout_ms), (10_000, 60_000));
        // The same value again does not move it; another site is untouched.
        set(Some(3_600_000)).await.unwrap();
        assert_eq!(revision(&store, "web-01").await, after);
        assert_eq!(revision(&store, "app-01").await, 0);
        assert_eq!(keys(&store.load("app-01").await.unwrap().unwrap().sensors)[0], ("cpu", "", 60_000));
        // Back to the built-in interval.
        set(None).await.unwrap();
        assert!(revision(&store, "web-01").await > after);
        assert_eq!(keys(&store.load("web-01").await.unwrap().unwrap().sensors)[1], ("disk", "", 60_000));
        // The schema keeps the API's bounds.
        for ms in [9_999, 86_400_001] {
            assert_eq!(sqlstate(set(Some(ms)).await), CHECK_VIOLATION, "{ms}");
        }
    }

    #[sqlx::test]
    async fn every_change_of_either_layer_moves_the_revision(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let lyon = site(&pool, "lyon").await;
        let web = server(&pool, "web-01", paris).await;
        server(&pool, "db-01", paris).await;
        server(&pool, "app-01", lyon).await;
        let store = SensorConfigStore::new(pool.clone());
        assert_eq!(revision(&store, "web-01").await, 0);

        let mut last = 0;
        let mut moved = |now: u64| {
            assert!(now > last, "revision {now} not above {last}");
            last = now;
        };
        let row = insert(&pool, (Some(paris), None), "cpu", "", 30_000, json!({}), true).await.unwrap();
        moved(revision(&store, "web-01").await);
        insert(&pool, (None, Some(web)), "cpu", "", 5_000, json!({}), true).await.unwrap();
        moved(revision(&store, "web-01").await);
        sqlx::query("UPDATE sensor_configs SET interval_ms = 20000 WHERE id = $1").bind(row).execute(&pool).await.unwrap();
        moved(revision(&store, "web-01").await);
        sqlx::query("DELETE FROM sensor_configs WHERE id = $1").bind(row).execute(&pool).await.unwrap();
        moved(revision(&store, "web-01").await);

        // Site changes reach every server of the site, and only them.
        let mut revisions = store
            .revisions(&["web-01".into(), "db-01".into(), "app-01".into(), "nobody".into()])
            .await
            .unwrap();
        revisions.sort();
        assert_eq!(revisions, [("app-01".into(), 0), ("db-01".into(), 4), ("web-01".into(), last)]);

        // Deleting a server removes its rows without tripping the trigger.
        sqlx::query("DELETE FROM servers WHERE id = $1").bind(web).execute(&pool).await.unwrap();
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM sensor_configs").fetch_one(&pool).await.unwrap();
        assert_eq!(left, 0);
    }

    #[sqlx::test]
    async fn applied_revisions_are_recorded(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        server(&pool, "web-01", paris).await;
        let store = SensorConfigStore::new(pool.clone());
        store.record_applied("web-01", 7).await.unwrap();
        let (applied, at): (Option<i64>, Option<Timestamp>) = sqlx::query_as(
            "SELECT sensor_revision_applied, sensor_applied_at FROM servers WHERE peer_id = 'web-01'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(applied, Some(7));
        assert!(at.is_some());
        // An unknown agent is not an error.
        store.record_applied("nobody", 1).await.unwrap();
        // Several at once, in one statement.
        server(&pool, "db-01", paris).await;
        let problem = Problem { name: "systemd".into(), instance: "".into(), message: "odd output".into() };
        let broken = Applied { revision: 8, problems: vec![problem] };
        store
            .record_applied_many(&[("web-01".into(), broken.clone()), ("db-01".into(), Applied::new(3)), ("nobody".into(), Applied::new(2))])
            .await
            .unwrap();
        let applied: Vec<(String, Option<i64>)> =
            sqlx::query_as("SELECT peer_id, sensor_revision_applied FROM servers ORDER BY peer_id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(applied, [("db-01".into(), Some(3)), ("web-01".into(), Some(8))]);
        // Each with the checks that do not work, until it says otherwise.
        let problems = || sqlx::query_scalar::<_, Value>("SELECT sensor_problems FROM servers ORDER BY peer_id").fetch_all(&pool);
        let expected = json!([{"name": "systemd", "instance": "", "message": "odd output"}]);
        assert_eq!(problems().await.unwrap(), [json!([]), expected]);
        store.record_applied("web-01", 8).await.unwrap();
        assert_eq!(problems().await.unwrap(), [json!([]), json!([])]);
    }

    #[sqlx::test]
    async fn a_whole_site_acknowledging_at_once_is_recorded(pool: PgPool) {
        use monitorflow_server::grpc::Registry;
        use monitorflow_server::sensor_config::{SensorConfigs, WatcherSettings};

        // The load test's 1,600 agents of one site acknowledged a change
        // within a second; the watcher queued 1,024 and dropped the rest,
        // which then showed out of sync until they reconnected. A queue of
        // 16,384 dropped the same way at 20,000 agents: none is dropped
        // now, whatever the fleet.
        const AGENTS: i64 = 20_000;
        let paris = site(&pool, "paris").await;
        sqlx::query(
            "INSERT INTO servers (peer_id, site_id, hostname, os_family)
             SELECT 'agent-' || n, $1, 'agent-' || n, 'debian' FROM generate_series(1, $2) AS n",
        )
        .bind(paris)
        .bind(AGENTS)
        .execute(&pool)
        .await
        .unwrap();
        let configs = SensorConfigs::spawn(
            SensorConfigStore::new(pool.clone()),
            Registry::default(),
            WatcherSettings::default(),
        );
        for n in 1..=AGENTS {
            configs.applied(&format!("agent-{n}"), Applied::new(9));
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            let recorded: i64 =
                sqlx::query_scalar("SELECT count(*) FROM servers WHERE sensor_revision_applied = 9")
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            if recorded == AGENTS {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "{recorded} of {AGENTS} recorded");
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    #[sqlx::test]
    async fn agents_get_the_check_plugins_of_their_site_granted_to_them(pool: PgPool) {
        use monitorflow_common::plugin_grant;
        use monitorflow_server::ca::{CaOptions, CertificateAuthority};

        let paris = site(&pool, "paris").await;
        let lyon = site(&pool, "lyon").await;
        server(&pool, "web-01", paris).await;
        server(&pool, "app-01", lyon).await;
        let dir = tempfile::TempDir::new().unwrap();
        let ca = std::sync::Arc::new(
            CertificateAuthority::open_or_create(&dir.path().join("ca"), CaOptions::default()).unwrap(),
        );
        let store = SensorConfigStore::new(pool.clone()).with_plugin_grants(ca.clone());
        // A stand-in package: the agent checks it, not the store.
        let plugin: Uuid = sqlx::query_scalar(
            "INSERT INTO plugins (name, kind, version, title, manifest, package, sha256, public_key, official)
             VALUES ('web', 'check', '1.0.0', 'Web', '{}', 'package bytes', $1, $1, false) RETURNING id",
        )
        .bind(vec![0u8; 32])
        .fetch_one(&pool)
        .await
        .unwrap();
        for at in [paris, lyon] {
            sqlx::query(
                "INSERT INTO sensor_configs (site_id, kind, name, interval_ms, params)
                 VALUES ($1, 'plugin', 'shop', 60000, '{\"plugin\": \"web\", \"url\": \"https://shop.example\"}')",
            )
            .bind(at)
            .execute(&pool)
            .await
            .unwrap();
        }
        // Used nowhere yet: no grant, and the check shows as refused.
        let config = store.load("web-01").await.unwrap().unwrap();
        assert!(config.sensors.iter().any(|s| s.kind == "plugin"));
        assert!(config.plugins.is_empty());
        // "No plugin" is signed too, so that it cannot be taken away.
        let none = config.plugin_set.clone().unwrap();
        assert_eq!(plugin_grant::verify_set(&none, &[], "web-01", &ca.trusted_certs()), Ok(()));

        let before = config.revision;
        sqlx::query("INSERT INTO plugin_places (plugin_id, site_id) VALUES ($1, $2)")
            .bind(plugin)
            .bind(paris)
            .execute(&pool)
            .await
            .unwrap();
        let config = store.load("web-01").await.unwrap().unwrap();
        assert!(config.revision > before, "agents hear of it");
        let grant = &config.to_proto().plugins[0];
        assert_eq!((grant.name.as_str(), grant.package.as_slice()), ("web", b"package bytes".as_slice()));
        assert_eq!(plugin_grant::verify(grant, "web-01", &ca.trusted_certs()), Ok(()));
        assert!(plugin_grant::verify(grant, "app-01", &ca.trusted_certs()).is_err());
        // The grants are signed as a set, for this agent, newer than the
        // one before and for a week.
        let proto = config.to_proto();
        let set = proto.plugin_set.clone().unwrap();
        assert_eq!(plugin_grant::verify_set(&set, &proto.plugins, "web-01", &ca.trusted_certs()), Ok(()));
        assert!(plugin_grant::verify_set(&set, &proto.plugins, "app-01", &ca.trusted_certs()).is_err());
        assert!(plugin_grant::verify_set(&set, &[], "web-01", &ca.trusted_certs()).is_err());
        assert!(set.issued_at_unix_ms >= none.issued_at_unix_ms);
        assert_eq!(set.expires_at_unix_ms - set.issued_at_unix_ms, plugin_grant::SET_LIFETIME_MS);
        // Lyon is not a place of the plugin.
        assert!(store.load("app-01").await.unwrap().unwrap().plugins.is_empty());
        // Turned off, it is granted nowhere.
        sqlx::query("UPDATE plugins SET enabled = false").execute(&pool).await.unwrap();
        assert!(store.load("web-01").await.unwrap().unwrap().plugins.is_empty());
        // Without a signer, as in tests of other parts, nothing is granted.
        sqlx::query("UPDATE plugins SET enabled = true").execute(&pool).await.unwrap();
        let unsigned = SensorConfigStore::new(pool.clone()).load("web-01").await.unwrap().unwrap();
        assert!(unsigned.plugins.is_empty() && unsigned.plugin_set.is_none());
    }
}
