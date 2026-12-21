//! Scheduled availability reports (ADR-0155): who manages schedules, the
//! sender emailing the latest period once with the PDF and the CSV of one
//! customer only, claims between central servers, failures told on the
//! schedule, and "Send now". Against PostgreSQL and an SMTP receiver on
//! loopback. Ignored without `DATABASE_URL`.

use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use base64::Engine;
use jiff::{tz::TimeZone, SignedDuration};
use monitorflow_common::time::Timestamp;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::Role;
use monitorflow_server::availability::schedule::{latest, Frequency};
use monitorflow_server::availability::sender;
use serde_json::{json, Value};
use sqlx::PgPool;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use uuid::Uuid;

#[macro_use]
mod shared;
mod api_support;

use api_support::{login, send};

const SCHEDULES: &str = "/api/report-schedules";
fn paris() -> TimeZone {
    monitorflow_common::time::time_zone("Europe/Paris").unwrap()
}

async fn smtp_server() -> (u16, Arc<Mutex<Vec<String>>>) {
    let mails = Arc::new(Mutex::new(Vec::new()));
    let store = mails.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let store = store.clone();
            tokio::spawn(async move {
                let (read, mut write) = socket.into_split();
                let mut lines = BufReader::new(read).lines();
                write.write_all(b"220 test ESMTP\r\n").await.unwrap();
                let mut data: Option<String> = None;
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Some(body) = data.as_mut() {
                        if line == "." {
                            store.lock().unwrap().push(data.take().unwrap());
                            write.write_all(b"250 queued\r\n").await.unwrap();
                        } else {
                            body.push_str(&line);
                            body.push('\n');
                        }
                        continue;
                    }
                    let verb = line.get(..4).unwrap_or_default().to_ascii_uppercase();
                    let answer: &[u8] = match verb.as_str() {
                        "EHLO" | "HELO" => b"250 test\r\n",
                        "DATA" => {
                            data = Some(String::new());
                            b"354 go ahead\r\n"
                        }
                        "QUIT" => {
                            write.write_all(b"221 bye\r\n").await.unwrap();
                            break;
                        }
                        _ => b"250 ok\r\n",
                    };
                    write.write_all(answer).await.unwrap();
                }
            });
        }
    });
    (port, mails)
}

/// A customer with a site, a server offline for `minutes` an hour into the
/// latest month, and an email channel to `port` covering it.
async fn customer(pool: &PgPool, name: &str, minutes: i64, port: u16) -> (Uuid, Uuid) {
    let customer: Uuid =
        sqlx::query_scalar("INSERT INTO customers (name) VALUES ($1) RETURNING id")
            .bind(name)
            .fetch_one(pool)
            .await
            .unwrap();
    let site: Uuid =
        sqlx::query_scalar("INSERT INTO sites (name, customer_id) VALUES ($1, $2) RETURNING id")
            .bind(format!("{name}-site"))
            .bind(customer)
            .fetch_one(pool)
            .await
            .unwrap();
    let server: Uuid = sqlx::query_scalar(
        "INSERT INTO servers (peer_id, site_id, hostname, os_family, created_at)
         VALUES ($1, $2, $1, 'debian', '2026-01-01T00:00:00Z') RETURNING id",
    )
    .bind(format!("{name}-web"))
    .bind(site)
    .fetch_one(pool)
    .await
    .unwrap();
    let start =
        latest(Frequency::Monthly, &paris(), Timestamp::now()).0 + SignedDuration::from_hours(1);
    let incident: Uuid = sqlx::query_scalar(
        "INSERT INTO incidents (server_id, metric, instance, severity, state, opened_at,
                                resolved_at, last_value, last_value_at, peak_value, threshold)
         VALUES ($1, 'offline', '', 'critical', 'resolved', $2, $3, 0, $2, 0, '{}') RETURNING id",
    )
    .bind(server)
    .bind(start)
    .bind(start + SignedDuration::from_mins(minutes))
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO incident_events (incident_id, occurred_at, kind, severity)
         VALUES ($1, $2, 'opened', 'critical'), ($1, $3, 'resolved', NULL)",
    )
    .bind(incident)
    .bind(start)
    .bind(start + SignedDuration::from_mins(minutes))
    .execute(pool)
    .await
    .unwrap();
    let channel: Uuid = sqlx::query_scalar(
        "INSERT INTO notification_channels (kind, settings, customer_id)
         VALUES ('email', $1, $2) RETURNING id",
    )
    .bind(
        json!({"host": "127.0.0.1", "port": port, "from": "reports@example.com",
                 "to": [format!("ops@{name}.example")]}),
    )
    .bind(customer)
    .fetch_one(pool)
    .await
    .unwrap();
    (customer, channel)
}

/// The decoded attachment `name` of `mail`, in base64, quoted-printable
/// or as it is.
fn attachment(mail: &str, name: &str) -> Option<Vec<u8>> {
    // Long names are split as RFC 2231 says: `filename*0="..."`.
    let at = mail.find(&format!("=\"{name}\""))?;
    let rest = &mail[at..];
    let start = rest.find("\n\n")? + 2;
    let headers = &rest[..start];
    let end = rest[start..].find("\n--").map_or(rest.len(), |e| start + e);
    let text = &rest[start..end];
    if headers.contains("base64") {
        let text: String = text.split_whitespace().collect();
        return base64::engine::general_purpose::STANDARD.decode(text).ok();
    }
    if headers.contains("quoted-printable") {
        let joined = text.replace("=\n", "");
        let bytes = joined.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'=' && i + 2 < bytes.len() {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        return Some(out);
    }
    Some(text.as_bytes().to_vec())
}

fn schedule(customer: Uuid, channel: Uuid) -> Value {
    json!({"customer_id": customer, "time_zone": "Europe/Paris", "channel_id": channel})
}

db_tests! {
    #[sqlx::test]
    async fn the_latest_month_is_mailed_once_with_its_files(pool: PgPool) {
        let (port, mails) = smtp_server().await;
        let (acme, channel) = customer(&pool, "acme", 30, port).await;
        let (globex, globex_channel) = customer(&pool, "globex", 90, port).await;
        let admin = login(&pool, "ada", Role::Administrator, GrantScope::Customer(acme)).await;
        let (status, view) =
            send(&pool, "POST", SCHEDULES, &admin, Some(schedule(acme, channel))).await;
        assert_eq!(status, StatusCode::CREATED, "{view}");
        assert_eq!(view["frequency"], "monthly");
        assert_eq!(view["channel_recipients"], json!(["ops@acme.example"]));
        // Made now, it starts with the next month: nothing is due.
        assert_eq!(sender::pass(&pool, Timestamp::now()).await.unwrap(), 0);
        // As if made a month ago: the latest month is due.
        sqlx::query("UPDATE report_schedules SET last_period_end = '2020-01-01T00:00:00Z'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(sender::pass(&pool, Timestamp::now()).await.unwrap(), 1);
        assert_eq!(sender::pass(&pool, Timestamp::now()).await.unwrap(), 0);
        let mail = mails.lock().unwrap().pop().unwrap();
        assert!(mail.contains("Subject: Availability report, acme, "), "{mail}");
        assert!(mail.contains("ops@acme.example"));
        let (from, to) = latest(Frequency::Monthly, &paris(), Timestamp::now());
        let day = |at: Timestamp| at.in_zone(&paris()).strftime("%Y-%m-%d").to_string();
        let stem = format!("availability-acme-{}-{}", day(from), day(to));
        let csv = String::from_utf8(attachment(&mail, &format!("{stem}.csv")).unwrap()).unwrap();
        assert!(csv.contains("server,acme-web,"), "{csv}");
        assert!(csv.contains(",1800,"), "{csv}");
        assert!(!csv.contains("globex"));
        let pdf = attachment(&mail, &format!("{stem}.pdf")).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        assert!(!pdf.windows(6).any(|w| w == b"globex"));
        let audit: Value = sqlx::query_scalar(
            "SELECT details FROM audit_log WHERE action = 'report.sent'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(audit["recipients"], json!(["ops@acme.example"]));
        assert_eq!(audit["manual"], false);

        // Acme's administrator never sees globex's schedule nor uses its
        // channel.
        let root = login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        let (status, _) =
            send(&pool, "POST", SCHEDULES, &root, Some(schedule(globex, globex_channel))).await;
        assert_eq!(status, StatusCode::CREATED);
        let (_, list) = send(&pool, "GET", SCHEDULES, &admin, None).await;
        assert_eq!(list["schedules"].as_array().unwrap().len(), 1);
        let (status, _) =
            send(&pool, "POST", SCHEDULES, &admin, Some(schedule(acme, globex_channel))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let operator = login(&pool, "olga", Role::Operator, GrantScope::Customer(acme)).await;
        let (status, _) = send(&pool, "GET", SCHEDULES, &operator, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[sqlx::test]
    async fn a_channel_that_moved_to_another_customer_gets_no_report(pool: PgPool) {
        let (port, mails) = smtp_server().await;
        let (acme, channel) = customer(&pool, "acme", 30, port).await;
        let (globex, _) = customer(&pool, "globex", 90, port).await;
        let root = login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        let (status, _) =
            send(&pool, "POST", SCHEDULES, &root, Some(schedule(acme, channel))).await;
        assert_eq!(status, StatusCode::CREATED);
        // Acme's channel now covers globex, whose administrators manage it.
        sqlx::query("UPDATE notification_channels SET customer_id = $1 WHERE id = $2")
            .bind(globex)
            .bind(channel)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE report_schedules SET last_period_end = '2020-01-01T00:00:00Z'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(sender::pass(&pool, Timestamp::now()).await.unwrap(), 0);
        assert!(mails.lock().unwrap().is_empty(), "acme's report went to globex's channel");
        let (_, list) = send(&pool, "GET", SCHEDULES, &root, None).await;
        let error = list["schedules"][0]["last_error"].as_str().unwrap();
        assert!(error.contains("no longer covers this customer"), "{error}");
    }

    #[sqlx::test]
    async fn a_period_sent_since_the_list_was_read_is_not_claimed(pool: PgPool) {
        let (port, mails) = smtp_server().await;
        let (acme, channel) = customer(&pool, "acme", 30, port).await;
        let root = login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        send(&pool, "POST", SCHEDULES, &root, Some(schedule(acme, channel))).await;
        sqlx::query("UPDATE report_schedules SET last_period_end = '2020-01-01T00:00:00Z'")
            .execute(&pool)
            .await
            .unwrap();
        // Read before another server sent it: the claim must not take it.
        let read: Vec<sender::Stored> = sqlx::query_as(sender::SELECT).fetch_all(&pool).await.unwrap();
        assert_eq!(sender::pass(&pool, Timestamp::now()).await.unwrap(), 1);
        assert!(!sender::claim(&pool, &read[0], Timestamp::now()).await.unwrap());
        assert_eq!(mails.lock().unwrap().len(), 1);
    }

    #[sqlx::test]
    async fn claims_failures_and_send_now(pool: PgPool) {
        let (port, mails) = smtp_server().await;
        let (acme, channel) = customer(&pool, "acme", 30, port).await;
        let admin = login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        let mut body = schedule(acme, channel);
        body["recipients"] = json!(["boss@acme.example"]);
        body["pdf"] = json!(false);
        let (_, view) = send(&pool, "POST", SCHEDULES, &admin, Some(body)).await;
        let id = view["id"].as_str().unwrap().to_owned();
        sqlx::query("UPDATE report_schedules SET last_period_end = NULL,
                     claimed_until = now() + interval '5 minutes'")
            .execute(&pool)
            .await
            .unwrap();
        // Held by another central server.
        assert_eq!(sender::pass(&pool, Timestamp::now()).await.unwrap(), 0);
        // An SMTP server that is gone: the error is on the schedule.
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gone = closed.local_addr().unwrap().port();
        drop(closed);
        sqlx::query("UPDATE notification_channels SET settings = jsonb_set(settings, '{port}', $1)")
            .bind(json!(gone))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE report_schedules SET claimed_until = NULL")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(sender::pass(&pool, Timestamp::now()).await.unwrap(), 0);
        let (_, list) = send(&pool, "GET", SCHEDULES, &admin, None).await;
        assert!(list["schedules"][0]["last_error"].as_str().unwrap().contains("127.0.0.1"));
        // Not tried again within 15 minutes.
        let retry: Option<Timestamp> = sqlx::query_scalar("SELECT retry_at FROM report_schedules")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(retry.unwrap() > Timestamp::now() + SignedDuration::from_mins(14));
        // Fixed, and sent now by hand: to its own recipients, CSV only.
        sqlx::query("UPDATE notification_channels SET settings = jsonb_set(settings, '{port}', $1)")
            .bind(json!(port))
            .execute(&pool)
            .await
            .unwrap();
        let uri = format!("{SCHEDULES}/{id}/send");
        let (status, sent) = send(&pool, "POST", &uri, &admin, None).await;
        assert_eq!(status, StatusCode::OK, "{sent}");
        assert_eq!(sent["ok"], true, "{sent}");
        assert_eq!(sent["recipients"], json!(["boss@acme.example"]));
        let mail = mails.lock().unwrap().pop().unwrap();
        assert!(mail.contains("boss@acme.example") && !mail.contains("ops@acme.example"));
        assert!(mail.contains(".csv\"") && !mail.contains(".pdf\""), "{mail}");
        // A send by hand leaves the schedule's own sending as planned.
        let end: Option<Timestamp> =
            sqlx::query_scalar("SELECT last_period_end FROM report_schedules")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(end, None);
        let (status, _) = send(&pool, "DELETE", &format!("{SCHEDULES}/{id}"), &admin, None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }

    #[sqlx::test]
    async fn a_schedule_of_a_tag_reports_its_servers_at_each_sending(pool: PgPool) {
        let (port, mails) = smtp_server().await;
        let (acme, channel) = customer(&pool, "acme", 30, port).await;
        let (globex, _) = customer(&pool, "globex", 90, port).await;
        let tag = |customer: Uuid, name: &'static str| {
            sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO tags (customer_id, name) VALUES ($1, $2) RETURNING id",
            )
            .bind(customer)
            .bind(name)
            .fetch_one(&pool)
        };
        let databases = tag(acme, "databases").await.unwrap();
        let theirs = tag(globex, "databases").await.unwrap();
        let admin = login(&pool, "ada", Role::Administrator, GrantScope::Customer(acme)).await;
        let mut body = schedule(acme, channel);
        body["tag_id"] = json!(databases);
        let (status, view) = send(&pool, "POST", SCHEDULES, &admin, Some(body.clone())).await;
        assert_eq!(status, StatusCode::CREATED, "{view}");
        assert_eq!(view["tag_name"], "databases");
        let id = view["id"].as_str().unwrap().to_owned();

        // No server has the tag yet: the report has none.
        let uri = format!("{SCHEDULES}/{id}/send");
        let (_, sent) = send(&pool, "POST", &uri, &admin, None).await;
        assert_eq!(sent["ok"], true, "{sent}");
        let mail = mails.lock().unwrap().pop().unwrap();
        assert!(mail.contains("Subject: Availability report, acme, databases, "), "{mail}");
        let (from, to) = latest(Frequency::Monthly, &paris(), Timestamp::now());
        let day = |at: Timestamp| at.in_zone(&paris()).strftime("%Y-%m-%d").to_string();
        let stem = format!("availability-acme-databases-{}-{}", day(from), day(to));
        let csv = String::from_utf8(attachment(&mail, &format!("{stem}.csv")).unwrap()).unwrap();
        assert!(!csv.contains("server,acme-web,"), "{csv}");
        // It follows the tag: once the server has it, the next report shows it.
        sqlx::query(
            "INSERT INTO server_tags (server_id, tag_id, by_hand)
             SELECT id, $1, true FROM servers WHERE hostname = 'acme-web'",
        )
        .bind(databases)
        .execute(&pool)
        .await
        .unwrap();
        send(&pool, "POST", &uri, &admin, None).await;
        let mail = mails.lock().unwrap().pop().unwrap();
        let csv = String::from_utf8(attachment(&mail, &format!("{stem}.csv")).unwrap()).unwrap();
        assert!(csv.contains("server,acme-web,"), "{csv}");

        // The tag stays while the schedule names it; another customer's
        // tag is refused.
        let root = login(&pool, "root", Role::Administrator, GrantScope::Global).await;
        let tag_uri = format!("/api/tags/{databases}");
        let (status, error) = send(&pool, "DELETE", &tag_uri, &root, None).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(error["error"].as_str().unwrap().contains("monthly report schedule"), "{error}");
        body["tag_id"] = json!(theirs);
        let (status, _) = send(&pool, "PUT", &format!("{SCHEDULES}/{id}"), &root, Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
