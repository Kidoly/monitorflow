//! The `time` types in PostgreSQL (ADR-0195): what is written is read back,
//! in the binary format of prepared queries and the text one of simple
//! queries, whatever the session's time zone.

use jiff::civil;
use monitorflow_common::time::{Date, Time, Timestamp};
use sqlx::{PgPool, Row};

fn at(text: &str) -> Timestamp {
    text.parse().unwrap()
}

#[sqlx::test(migrations = false)]
async fn values_round_trip(pool: PgPool) {
    let when = at("2026-11-02T09:00:00.123456Z");
    let day = Date::from(civil::date(2026, 11, 2));
    let time = Time::from(civil::time(9, 30, 0, 0));
    let row: (
        Timestamp,
        Date,
        Time,
        Option<Timestamp>,
        Vec<Timestamp>,
        Option<Date>,
    ) = sqlx::query_as(
        "SELECT $1::timestamptz, $2::date, $3::time, $4::timestamptz, $5::timestamptz[],
                    $6::date",
    )
    .bind(when)
    .bind(day)
    .bind(time)
    .bind(None::<Timestamp>)
    .bind(vec![when, Timestamp::UNIX_EPOCH])
    .bind(Some(day))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        row,
        (
            when,
            day,
            time,
            None,
            vec![when, Timestamp::UNIX_EPOCH],
            Some(day)
        )
    );
}

#[sqlx::test(migrations = false)]
async fn postgres_keeps_microseconds(pool: PgPool) {
    let back: Timestamp = sqlx::query_scalar("SELECT $1::timestamptz")
        .bind(at("2026-11-02T09:00:00.123456789Z"))
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(back.rfc3339(), "2026-11-02T09:00:00.123456Z");
    let before_2000: Timestamp = sqlx::query_scalar("SELECT $1::timestamptz")
        .bind(at("1969-07-20T20:17:40Z"))
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(before_2000, at("1969-07-20T20:17:40Z"));
}

#[sqlx::test(migrations = false)]
async fn what_postgres_writes_is_read_in_any_session_zone(pool: PgPool) {
    let mut conn = pool.acquire().await.unwrap();
    sqlx::query("SET TIME ZONE 'America/New_York'")
        .execute(&mut *conn)
        .await
        .unwrap();
    let sql = "SELECT '2026-11-02 10:00:00.5+01'::timestamptz AS at, '2026-11-02'::date AS day,
                      '09:30'::time AS time";
    // Prepared: the binary format.
    let row = sqlx::query(sql).fetch_one(&mut *conn).await.unwrap();
    let binary: (Timestamp, Date, Time) = (
        row.try_get("at").unwrap(),
        row.try_get("day").unwrap(),
        row.try_get("time").unwrap(),
    );
    // Simple: the text format, in the session's zone.
    let row = sqlx::raw_sql(sql).fetch_one(&mut *conn).await.unwrap();
    let text: (Timestamp, Date, Time) = (
        row.try_get("at").unwrap(),
        row.try_get("day").unwrap(),
        row.try_get("time").unwrap(),
    );
    let expected = (
        at("2026-11-02T09:00:00.5Z"),
        Date::from(civil::date(2026, 11, 2)),
        Time::from(civil::time(9, 30, 0, 0)),
    );
    assert_eq!(binary, expected);
    assert_eq!(text, expected);
}
