//! How the audit log's hash chain is written (ADR-0236), against a real
//! PostgreSQL: the anchor over rows from before it, rows chained whatever
//! the INSERT says, concurrent writers, and a writer with an old snapshot.
//! Ignored without `DATABASE_URL`.

use std::time::Duration;

use monitorflow_server::db;
use ring::digest::{Context, SHA256};
use sqlx::migrate::Migrator;
use sqlx::PgPool;

#[macro_use]
mod shared;

const CHAIN_MIGRATION: i64 = 20270113170000;

async fn write(pool: &PgPool, action: &str) {
    sqlx::query(
        "INSERT INTO audit_log (actor_kind, actor_id, action, target_kind, target_id, details)
         VALUES ('user', 'alice', $1, 'site', 'paris', '{\"name\": \"web-01\"}')",
    )
    .bind(action)
    .execute(pool)
    .await
    .unwrap();
}

/// The `seq` of the chained rows, and whether each follows the one before
/// it (the anchor for the first) and matches its own hash.
async fn chain(pool: &PgPool) -> (Vec<i64>, bool) {
    let rows: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT seq,
                prev_hash = coalesce(lag(hash) OVER (ORDER BY seq),
                                     (SELECT anchor_hash FROM audit_log_chain))
                AND hash = audit_log_hash(prev_hash, a)
         FROM audit_log a WHERE seq IS NOT NULL ORDER BY seq",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let holds = rows.iter().all(|(_, ok)| *ok);
    (rows.into_iter().map(|(seq, _)| seq).collect(), holds)
}

fn sha256(prev: &[u8], text: &str) -> Vec<u8> {
    let mut context = Context::new(&SHA256);
    context.update(prev);
    context.update(text.as_bytes());
    context.finish().as_ref().to_vec()
}

db_tests! {
    #[sqlx::test(migrations = false)]
    async fn rows_from_before_the_chain_are_its_anchor(pool: PgPool) {
        let before = Migrator {
            migrations: db::MIGRATOR.iter().filter(|m| m.version < CHAIN_MIGRATION).cloned().collect(),
            ..Migrator::DEFAULT
        };
        before.run(&pool).await.unwrap();
        for (action, target, details) in [
            ("site.create", Some("paris"), r#"{"name": "Paris", "city": "Île-de-France"}"#),
            ("user.grant", None, r#"{"role": "admin", "n": 1.50}"#),
            ("peer.renew", Some("web-01"), "{}"),
        ] {
            sqlx::query(
                "INSERT INTO audit_log (occurred_at, actor_kind, actor_id, action, target_kind, target_id, details)
                 VALUES ('2027-01-02 03:04:05.678901+01', 'user', 'alice', $1, $2, $2, $3::jsonb)",
            )
            .bind(action)
            .bind(target)
            .bind(details)
            .execute(&pool)
            .await
            .unwrap();
        }
        db::MIGRATOR.run(&pool).await.unwrap();

        // Format 1 of the canonical text, as ADR-0236 writes it, and the
        // anchor: those texts hashed one after the other from zeros.
        let canonical: Vec<String> = sqlx::query_scalar(
            "SELECT audit_log_canonical(seq, id, occurred_at, actor_kind, actor_id, action,
                                        target_kind, target_id, details)
             FROM audit_log ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            canonical[1],
            r#"[1, null, 2, "2027-01-02T02:04:05.678901Z", "user", "alice", "user.grant", null, null, {"n": 1.50, "role": "admin"}]"#
        );
        let anchor = canonical.iter().fold(vec![0; 32], |h, c| sha256(&h, c));
        let stored: (i64, Option<i64>, Vec<u8>) =
            sqlx::query_as("SELECT anchor_rows, anchor_last_id, anchor_hash FROM audit_log_chain")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(stored, (3, Some(3), anchor.clone()));

        // New rows chain from the anchor, whatever the INSERT says, one
        // after the other within a statement too; the old rows keep no hash.
        sqlx::query(
            "INSERT INTO audit_log (actor_kind, actor_id, action, seq, prev_hash, hash)
             VALUES ('system', 'server', 'forged', 7, $1, $1)",
        )
        .bind(vec![0_u8; 32])
        .execute(&pool)
        .await
        .unwrap();
        write(&pool, "site.update").await;
        sqlx::query(
            "INSERT INTO audit_log (actor_kind, actor_id, action)
             SELECT 'system', 'server', 'bulk.' || g FROM generate_series(1, 300) g",
        )
        .execute(&pool)
        .await
        .unwrap();
        let (seqs, holds) = chain(&pool).await;
        assert_eq!(seqs, (1..=302).collect::<Vec<i64>>());
        assert!(holds);
        let (old, first): (i64, Vec<u8>) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM audit_log WHERE seq IS NULL AND hash IS NULL),
                    (SELECT prev_hash FROM audit_log WHERE seq = 1)",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((old, first), (3, anchor));

        // The anchor never changes, even for the owner.
        for sql in ["UPDATE audit_log_chain SET anchor_rows = 0", "DELETE FROM audit_log_chain"] {
            let error = sqlx::query(sql).execute(&pool).await.unwrap_err();
            assert!(error.to_string().contains("never changes"), "{sql}: {error}");
        }
    }

    #[sqlx::test]
    async fn concurrent_writers_never_fork_the_chain(pool: PgPool) {
        let mut tasks = Vec::new();
        for i in 0..24 {
            let pool = pool.clone();
            tasks.push(tokio::spawn(async move {
                let mut tx = pool.begin().await.unwrap();
                sqlx::query("INSERT INTO audit_log (actor_kind, actor_id, action) VALUES ('system', 'server', $1)")
                    .bind(format!("test.{i}"))
                    .execute(&mut *tx)
                    .await
                    .unwrap();
                // Writers hold the chain until they end; some give up.
                tokio::time::sleep(Duration::from_millis(5)).await;
                if i % 4 == 3 {
                    tx.rollback().await.unwrap();
                } else {
                    tx.commit().await.unwrap();
                }
            }));
        }
        for task in tasks {
            task.await.unwrap();
        }
        let (seqs, holds) = chain(&pool).await;
        assert_eq!(seqs, (1..=18).collect::<Vec<i64>>());
        assert!(holds);

        // A writer whose snapshot predates the newest row cannot chain
        // after an older one: the second row with its number is refused.
        let mut stale = pool.begin().await.unwrap();
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *stale)
            .await
            .unwrap();
        sqlx::query("SELECT count(*) FROM audit_log").execute(&mut *stale).await.unwrap();
        write(&pool, "site.update").await;
        let result = sqlx::query("INSERT INTO audit_log (actor_kind, actor_id, action) VALUES ('system', 'server', 'stale')")
            .execute(&mut *stale)
            .await;
        assert!(result.is_err(), "{result:?}");
        stale.rollback().await.unwrap();
        let (seqs, holds) = chain(&pool).await;
        assert_eq!(seqs.len(), 19);
        assert!(holds);
    }
}
