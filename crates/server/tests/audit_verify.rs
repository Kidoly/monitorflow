//! What the audit log's verifier and `monitorflow-server audit verify`
//! find (ADR-0236) once a role that can switch the triggers off, here the
//! tests' superuser, has changed, removed or added rows. The server's own
//! role cannot (see db_roles.rs). Ignored without `DATABASE_URL`.

use std::process::{Command, Output};

use monitorflow_server::audit_chain::{self, ChainBreak, ChainReport};
use monitorflow_server::db;
use sqlx::migrate::Migrator;
use sqlx::PgPool;

#[macro_use]
mod shared;

const CHAIN_MIGRATION: i64 = 20270113170000;

async fn write(pool: &PgPool, action: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO audit_log (actor_kind, actor_id, action, target_kind, target_id, details)
         VALUES ('user', 'alice', $1, 'site', 'paris', '{\"name\": \"web-01\"}') RETURNING id",
    )
    .bind(action)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn verify(pool: &PgPool) -> ChainReport {
    audit_chain::verify(pool).await.unwrap()
}

/// The reason and the `seq` of the entry where the chain breaks.
fn found(report: &ChainReport) -> (Option<ChainBreak>, Option<i64>) {
    (report.reason, report.broken_at.as_ref().and_then(|e| e.seq))
}

/// A connection whose user triggers are off: what a superuser, or the
/// owner with `ALTER TABLE ... DISABLE TRIGGER`, can do.
async fn behind_the_triggers(pool: &PgPool) -> sqlx::pool::PoolConnection<sqlx::Postgres> {
    let mut conn = pool.acquire().await.unwrap();
    sqlx::query("SET session_replication_role = replica")
        .execute(&mut *conn)
        .await
        .unwrap();
    conn
}

/// `monitorflow-server audit verify` on the test database.
async fn verify_command(pool: &PgPool) -> Output {
    let name: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(pool)
        .await
        .unwrap();
    let base = std::env::var("DATABASE_URL").unwrap();
    let (server_url, _) = base.rsplit_once('/').unwrap();
    let url = format!("{server_url}/{name}");
    tokio::task::spawn_blocking(move || {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("server.toml");
        std::fs::write(&config, "").unwrap();
        Command::new(env!("CARGO_BIN_EXE_monitorflow-server"))
            .arg("--config")
            .arg(&config)
            .args(["audit", "verify"])
            .env("MONITORFLOW_DATABASE_URL", url)
            .env("MONITORFLOW_DATA_DIR", dir.path())
            .output()
            .unwrap()
    })
    .await
    .unwrap()
}

db_tests! {
    #[sqlx::test]
    async fn verification_finds_a_row_changed_behind_the_triggers(pool: PgPool) {
        let mut ids = Vec::new();
        for i in 1..=5 {
            ids.push(write(&pool, &format!("site.update.{i}")).await);
        }
        let output = verify_command(&pool).await;
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{output:?}");
        assert!(stdout.starts_with("Audit log intact: 5 entries chained since "), "{stdout}");

        let mut conn = behind_the_triggers(&pool).await;
        sqlx::query("UPDATE audit_log SET details = '{\"name\": \"web-02\"}' WHERE seq = 3")
            .execute(&mut *conn)
            .await
            .unwrap();
        let report = verify(&pool).await;
        assert!(!report.valid);
        assert_eq!(found(&report), (Some(ChainBreak::Hash), Some(3)));
        let entry = report.broken_at.unwrap();
        assert_eq!((entry.id, entry.action.as_str()), (ids[2], "site.update.3"));

        let output = verify_command(&pool).await;
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let expected = format!("Audit log broken: entry {} (seq 3, ", ids[2]);
        assert!(stdout.starts_with(&expected), "{stdout}");
        assert!(stdout.trim_end().ends_with("site.update.3) was changed after it was written."), "{stdout}");

        // Recomputing that row's hash moves the break to the next row.
        sqlx::query("UPDATE audit_log e SET hash = audit_log_hash(prev_hash, e) WHERE seq = 3")
            .execute(&mut *conn)
            .await
            .unwrap();
        assert_eq!(found(&verify(&pool).await), (Some(ChainBreak::PrevHash), Some(4)));

        // Put back as it was, the row checks out again.
        for sql in [
            "UPDATE audit_log SET details = '{\"name\": \"web-01\"}' WHERE seq = 3",
            "UPDATE audit_log e SET hash = audit_log_hash(prev_hash, e) WHERE seq = 3",
        ] {
            sqlx::query(sql).execute(&mut *conn).await.unwrap();
        }
        assert!(verify(&pool).await.valid);
    }

    #[sqlx::test]
    async fn verification_finds_rows_removed_or_added_behind_the_triggers(pool: PgPool) {
        for i in 1..=4 {
            write(&pool, &format!("site.update.{i}")).await;
        }
        let mut conn = behind_the_triggers(&pool).await;
        let forged: i64 = sqlx::query_scalar(
            "INSERT INTO audit_log (actor_kind, actor_id, action) VALUES ('user', 'mallory', 'user.grant')
             RETURNING id",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        let report = verify(&pool).await;
        assert_eq!(found(&report), (Some(ChainBreak::Unchained), None));
        assert_eq!(report.broken_at.map(|e| e.id), Some(forged));

        // A gap in the chain comes before a row outside it.
        sqlx::query("DELETE FROM audit_log WHERE seq = 2").execute(&mut *conn).await.unwrap();
        assert_eq!(found(&verify(&pool).await), (Some(ChainBreak::Gap), Some(3)));

        // Without the newest rows the chain still checks out, shorter: only
        // the newest hash, copied elsewhere before, shows what is missing.
        let first: Vec<u8> = sqlx::query_scalar("SELECT hash FROM audit_log WHERE seq = 1")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        sqlx::query("DELETE FROM audit_log WHERE seq >= 2 OR seq IS NULL")
            .execute(&mut *conn)
            .await
            .unwrap();
        let report = verify(&pool).await;
        assert!(report.valid, "{report:?}");
        assert_eq!((report.entries, report.head_hash), (1, audit_chain::hex(&first)));
    }

    #[sqlx::test(migrations = false)]
    async fn a_changed_row_from_before_the_chain_breaks_the_anchor(pool: PgPool) {
        let before = Migrator {
            migrations: db::MIGRATOR.iter().filter(|m| m.version < CHAIN_MIGRATION).cloned().collect(),
            ..Migrator::DEFAULT
        };
        before.run(&pool).await.unwrap();
        // More rows than the verifier reads at once, on both sides.
        sqlx::query(
            "INSERT INTO audit_log (actor_kind, actor_id, action, details)
             SELECT 'user', 'alice', 'site.update', jsonb_build_object('n', g)
             FROM generate_series(1, 5003) g",
        )
        .execute(&pool)
        .await
        .unwrap();
        db::MIGRATOR.run(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO audit_log (actor_kind, actor_id, action)
             SELECT 'system', 'server', 'bulk.' || g FROM generate_series(1, 5002) g",
        )
        .execute(&pool)
        .await
        .unwrap();
        let report = verify(&pool).await;
        assert!(report.valid, "{report:?}");
        assert_eq!((report.entries, report.anchored), (5002, 5003));

        let mut conn = behind_the_triggers(&pool).await;
        sqlx::query("UPDATE audit_log SET actor_id = 'mallory' WHERE id = 4321")
            .execute(&mut *conn)
            .await
            .unwrap();
        let report = verify(&pool).await;
        assert_eq!(found(&report), (Some(ChainBreak::Anchor), None));
        assert!(report.summary().contains("the 5003 entries from before the chain no longer match"), "{}", report.summary());
    }
}
