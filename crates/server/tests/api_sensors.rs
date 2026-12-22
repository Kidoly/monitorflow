//! Sensor configuration endpoints against a real PostgreSQL: site scoping,
//! validation, audit rows and revisions. Ignored without `DATABASE_URL`.

use api_support::{login, send};
use axum::http::StatusCode;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::Role;
use monitorflow_server::probes::ProbeStore;
use monitorflow_server::sensor_config::SensorConfigStore;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

#[macro_use]
mod shared;
mod api_support;

struct Fleet {
    paris: Uuid,
    lyon: Uuid,
    paris_server: Uuid,
    lyon_server: Uuid,
}

async fn fleet(pool: &PgPool) -> Fleet {
    let mut ids = Vec::new();
    for name in ["paris", "lyon"] {
        let site: Uuid = sqlx::query_scalar("INSERT INTO sites (name) VALUES ($1) RETURNING id")
            .bind(name)
            .fetch_one(pool)
            .await
            .unwrap();
        let server: Uuid = sqlx::query_scalar(
            "INSERT INTO servers (peer_id, site_id, hostname, os_family)
             VALUES ($1, $2, $1, 'debian') RETURNING id",
        )
        .bind(format!("agent-{name}"))
        .bind(site)
        .fetch_one(pool)
        .await
        .unwrap();
        ids.push((site, server));
    }
    Fleet {
        paris: ids[0].0,
        paris_server: ids[0].1,
        lyon: ids[1].0,
        lyon_server: ids[1].1,
    }
}

async fn audit(pool: &PgPool) -> Vec<(String, Option<String>, Value)> {
    sqlx::query_as(
        "SELECT action, target_id, details FROM audit_log
         WHERE action LIKE 'sensor_config.%' ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn revision(pool: &PgPool, server: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT si.sensor_revision + s.sensor_revision
         FROM servers s JOIN sites si ON si.id = s.site_id WHERE s.id = $1",
    )
    .bind(server)
    .fetch_one(pool)
    .await
    .unwrap()
}

db_tests! {
    #[sqlx::test]
    async fn viewers_read_their_sites_only(pool: PgPool) {
        let f = fleet(&pool).await;
        let viewer = login(&pool, "paris-viewer", Role::Viewer, GrantScope::Site(f.paris)).await;

        let (status, body) =
            send(&pool, "GET", &format!("/api/servers/{}/sensors", f.paris_server), &viewer, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["site_id"], json!(f.paris));
        assert_eq!(body["revision"], 0);
        assert_eq!(body["applied_revision"], Value::Null);
        assert_eq!(body["in_sync"], false);
        let sensors: Vec<_> = body["sensors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| (s["name"].as_str().unwrap(), s["origin"].as_str().unwrap()))
            .collect();
        assert_eq!(sensors, [("cpu", "default"), ("disk", "default"), ("diskio", "default"), ("memory", "default"), ("net", "default")]);

        // Lyon's resources do not exist for a Paris viewer.
        for uri in [
            format!("/api/servers/{}/sensors", f.lyon_server),
            format!("/api/servers/{}/sensor_configs", f.lyon_server),
            format!("/api/sites/{}/sensor_configs", f.lyon),
            format!("/api/servers/{}/sensors", Uuid::new_v4()),
            "/api/servers/not-a-uuid/sensors".to_owned(),
        ] {
            let (status, body) = send(&pool, "GET", &uri, &viewer, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_eq!(body, json!({ "error": "not found", "code": "not_found" }));
        }

        // Reading is allowed, changing is not.
        let (status, body) =
            send(&pool, "GET", &format!("/api/sites/{}/sensor_configs", f.paris), &viewer, None).await;
        assert_eq!((status, body), (StatusCode::OK, json!({ "entries": [] })));
        let row = json!({ "kind": "cpu", "interval_ms": 5_000 });
        let (status, _) = send(&pool, "POST", &format!("/api/sites/{}/sensor_configs", f.paris), &viewer, Some(row.clone()))
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = send(&pool, "POST", &format!("/api/sites/{}/sensor_configs", f.lyon), &viewer, Some(row))
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(audit(&pool).await.is_empty());
    }

    #[sqlx::test]
    async fn operators_change_rows_with_audit_and_revision_bumps(pool: PgPool) {
        let f = fleet(&pool).await;
        let operator = login(&pool, "paris-op", Role::Operator, GrantScope::Site(f.paris)).await;
        let rev0 = revision(&pool, f.paris_server).await;

        // A site row, then a server override of it.
        let (status, site_row) = send(&pool, "POST", &format!("/api/sites/{}/sensor_configs", f.paris), &operator, Some(json!({ "kind": "cpu", "interval_ms": 30_000, "params": { "per_core": false } })))
        .await;
        assert_eq!(status, StatusCode::CREATED, "{site_row}");
        assert_eq!(site_row["site_id"], json!(f.paris));
        assert_eq!(site_row["server_id"], Value::Null);
        assert_eq!(site_row["name"], "cpu");
        assert_eq!(site_row["params"], json!({ "per_core": false }));
        let rev1 = revision(&pool, f.paris_server).await;
        assert!(rev1 > rev0);

        let (status, server_row) = send(&pool, "POST", &format!("/api/servers/{}/sensor_configs", f.paris_server), &operator, Some(json!({ "kind": "disk", "instance": "/data", "name": "disk_data", "interval_ms": 10_000,
                         "timeout_ms": 2_000, "params": { "mounts_exclude": "/boot" } })))
        .await;
        assert_eq!(status, StatusCode::CREATED, "{server_row}");
        assert!(revision(&pool, f.paris_server).await > rev1);
        // Lyon's server is untouched.
        assert_eq!(revision(&pool, f.lyon_server).await, 0);

        // The agent acknowledged an older revision: drift.
        sqlx::query("UPDATE servers SET sensor_revision_applied = $2, sensor_applied_at = now() WHERE id = $1")
            .bind(f.paris_server)
            .bind(rev1)
            .execute(&pool)
            .await
            .unwrap();
        let (_, body) =
            send(&pool, "GET", &format!("/api/servers/{}/sensors", f.paris_server), &operator, None).await;
        assert_eq!(body["revision"], revision(&pool, f.paris_server).await);
        assert_eq!(body["applied_revision"], rev1);
        assert_eq!(body["in_sync"], false);
        let sensors: Vec<_> = body["sensors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| (s["name"].as_str().unwrap(), s["origin"].as_str().unwrap(), s["entry_id"].clone()))
            .collect();
        assert_eq!(
            sensors,
            [
                ("cpu", "site", site_row["id"].clone()),
                ("disk", "default", Value::Null),
                ("disk_data", "server", server_row["id"].clone()),
                ("diskio", "default", Value::Null),
                ("memory", "default", Value::Null),
                ("net", "default", Value::Null),
            ]
        );
        assert_eq!(body["sensors"][0]["params"], json!({ "per_core": "false" }));

        let (status, list) =
            send(&pool, "GET", &format!("/api/servers/{}/sensor_configs", f.paris_server), &operator, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list["entries"].as_array().unwrap().len(), 1);

        // Same name and instance twice for one owner.
        let (status, body) = send(&pool, "POST", &format!("/api/sites/{}/sensor_configs", f.paris), &operator, Some(json!({ "kind": "cpu", "interval_ms": 10_000 })))
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["error"], "sensor `cpu` instance `` is already configured here");

        // Update, then delete.
        let rev2 = revision(&pool, f.paris_server).await;
        let uri = format!("/api/sensor_configs/{}", site_row["id"].as_str().unwrap());
        let (status, updated) = send(&pool, "PUT", &uri, &operator, Some(json!({ "kind": "cpu", "interval_ms": 15_000, "enabled": false })))
        .await;
        assert_eq!(status, StatusCode::OK, "{updated}");
        assert_eq!(updated["interval_ms"], 15_000);
        assert_eq!(updated["enabled"], false);
        assert_eq!(updated["params"], json!({}));
        assert!(revision(&pool, f.paris_server).await > rev2);
        let (status, _) = send(&pool, "DELETE", &uri, &operator, None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = send(&pool, "DELETE", &uri, &operator, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let rows = audit(&pool).await;
        let actions: Vec<_> = rows.iter().map(|r| r.0.as_str()).collect();
        assert_eq!(
            actions,
            ["sensor_config.create", "sensor_config.create", "sensor_config.update", "sensor_config.delete"]
        );
        assert_eq!(rows[0].1.as_deref(), site_row["id"].as_str());
        assert_eq!(rows[0].2["param_names"], json!(["per_core"]));
        assert_eq!(rows[0].2["interval_ms"], 30_000);
        // Parameter values are not recorded.
        assert!(!rows[1].2.to_string().contains("/boot"), "{}", rows[1].2);
        assert_eq!(rows[2].2["before"]["interval_ms"], 30_000);
        assert_eq!(rows[2].2["after"]["enabled"], false);
        assert_eq!(rows[3].2["name"], "cpu");
    }

    #[sqlx::test]
    async fn other_sites_rows_cannot_be_changed(pool: PgPool) {
        let f = fleet(&pool).await;
        let lyon_row: Uuid = sqlx::query_scalar(
            "INSERT INTO sensor_configs (server_id, kind, name, interval_ms)
             VALUES ($1, 'cpu', 'cpu', 5000) RETURNING id",
        )
        .bind(f.lyon_server)
        .fetch_one(&pool)
        .await
        .unwrap();
        let rev = revision(&pool, f.lyon_server).await;
        let operator = login(&pool, "paris-op", Role::Operator, GrantScope::Site(f.paris)).await;
        let uri = format!("/api/sensor_configs/{lyon_row}");
        let (status, _) =
            send(&pool, "PUT", &uri, &operator, Some(json!({ "kind": "cpu", "interval_ms": 1_000 }))).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = send(&pool, "DELETE", &uri, &operator, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // A global viewer sees it but may not change it.
        let viewer = login(&pool, "viewer", Role::Viewer, GrantScope::Global).await;
        let (status, _) = send(&pool, "DELETE", &uri, &viewer, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // A global administrator may.
        let admin = login(&pool, "admin", Role::Administrator, GrantScope::Global).await;
        let (status, _) =
            send(&pool, "PUT", &uri, &admin, Some(json!({ "kind": "cpu", "interval_ms": 10_000 }))).await;
        assert_eq!(status, StatusCode::OK);
        assert!(revision(&pool, f.lyon_server).await > rev);
        assert_eq!(revision(&pool, f.paris_server).await, 0);
    }

    #[sqlx::test]
    async fn invalid_rows_are_refused_with_a_reason(pool: PgPool) {
        let f = fleet(&pool).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Global).await;
        let uri = format!("/api/sites/{}/sensor_configs", f.paris);
        let cases = [
            (json!({ "kind": "gpu", "interval_ms": 1_000 }), "unknown sensor kind `gpu`"),
            (json!({ "kind": "cpu", "interval_ms": 10 }), "interval"),
            (json!({ "kind": "cpu", "interval_ms": 5_000 }), "interval must be between 10 s and 24 h"),
            (json!({ "kind": "cpu", "interval_ms": 1_000, "params": { "per_cores": true } }), "unknown parameter `per_cores`"),
            (json!({ "kind": "cpu" }), "missing field `interval_ms`"),
            (json!({ "kind": "cpu", "interval_ms": 1_000, "owner": "x" }), "unknown field `owner`"),
        ];
        for (body, expected) in cases {
            let (status, response) = send(&pool, "POST", &uri, &operator, Some(body.clone())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            let message = response["error"].as_str().unwrap();
            assert!(message.contains(expected), "{body}: {message}");
        }
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sensor_configs")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
        assert_eq!(revision(&pool, f.paris_server).await, 0);
        assert!(audit(&pool).await.is_empty());
    }

    #[sqlx::test]
    async fn site_view_overlays_site_rows_on_defaults(pool: PgPool) {
        let f = fleet(&pool).await;
        let operator = login(&pool, "paris-op", Role::Operator, GrantScope::Site(f.paris)).await;
        for (owner, row) in [
            (format!("/api/sites/{}/sensor_configs", f.paris),
             json!({ "kind": "port", "name": "port_443", "interval_ms": 60_000, "params": { "port": 443 } })),
            (format!("/api/sites/{}/sensor_configs", f.paris),
             json!({ "kind": "disk", "interval_ms": 60_000, "enabled": false })),
            // A server row does not show in the site's view.
            (format!("/api/servers/{}/sensor_configs", f.paris_server),
             json!({ "kind": "systemd", "name": "service_nginx", "interval_ms": 60_000, "params": { "units": "nginx" } })),
        ] {
            let (status, body) = send(&pool, "POST", &owner, &operator, Some(row)).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
        let (status, body) =
            send(&pool, "GET", &format!("/api/sites/{}/sensors", f.paris), &operator, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["site_id"], json!(f.paris));
        let sensors: Vec<_> = body["sensors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| (s["name"].as_str().unwrap(), s["origin"].as_str().unwrap()))
            .collect();
        assert_eq!(sensors, [("cpu", "default"), ("diskio", "default"), ("memory", "default"), ("net", "default"), ("port_443", "site")]);
        assert_eq!(body["sensors"][4]["params"], json!({ "port": "443" }));

        for uri in [
            format!("/api/sites/{}/sensors", f.lyon),
            format!("/api/sites/{}/sensors", Uuid::new_v4()),
            "/api/sites/not-a-uuid/sensors".to_owned(),
        ] {
            let (status, _) = send(&pool, "GET", &uri, &operator, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        }
    }

    #[sqlx::test]
    async fn operators_set_how_often_their_sites_builtin_checks_run(pool: PgPool) {
        let f = fleet(&pool).await;
        let operator = login(&pool, "paris-op", Role::Operator, GrantScope::Site(f.paris)).await;
        let viewer = login(&pool, "paris-viewer", Role::Viewer, GrantScope::Site(f.paris)).await;
        let uri = format!("/api/sites/{}/check-interval", f.paris);
        let intervals = |body: &Value| -> Vec<(String, u64)> {
            body["sensors"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| (s["name"].as_str().unwrap().to_owned(), s["interval_ms"].as_u64().unwrap()))
                .collect()
        };

        // The built-in interval until the site sets one.
        let (_, body) = send(&pool, "GET", &format!("/api/sites/{}/sensors", f.paris), &viewer, None).await;
        assert_eq!((body["check_interval_ms"].clone(), body["check_interval_origin"].clone()), (json!(60_000), json!("default")));

        // A custom check keeps its own interval.
        let (status, _) = send(&pool, "POST", &format!("/api/sites/{}/sensor_configs", f.paris), &operator, Some(json!({ "kind": "port", "name": "port_443", "interval_ms": 30_000, "params": { "port": 443 } })))
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let rev = revision(&pool, f.paris_server).await;
        let (status, body) = send(&pool, "PUT", &uri, &operator, Some(json!({ "interval_ms": 3_600_000 }))).await;
        assert_eq!((status, body), (StatusCode::OK, json!({ "interval_ms": 3_600_000 })));
        assert!(revision(&pool, f.paris_server).await > rev);
        assert_eq!(revision(&pool, f.lyon_server).await, 0);

        let (_, body) = send(&pool, "GET", &format!("/api/servers/{}/sensors", f.paris_server), &viewer, None).await;
        assert_eq!((body["check_interval_ms"].clone(), body["check_interval_origin"].clone()), (json!(3_600_000), json!("site")));
        let hourly = |name: &str| (name.to_owned(), 3_600_000);
        assert_eq!(
            intervals(&body),
            [hourly("cpu"), hourly("disk"), hourly("diskio"), hourly("memory"), hourly("net"), ("port_443".to_owned(), 30_000)]
        );
        let (_, body) = send(&pool, "GET", &format!("/api/sites/{}/sensors", f.paris), &viewer, None).await;
        assert_eq!(body["check_interval_ms"], 3_600_000);
        let (_, body) = send(&pool, "GET", &format!("/api/servers/{}/sensors", f.lyon_server), &viewer, None).await;
        assert_eq!(body, json!({ "error": "not found", "code": "not_found" }));

        // Out of bounds, unknown fields.
        for (bad, expected) in [
            (json!({ "interval_ms": 5_000 }), "interval must be between 10 s and 24 h"),
            (json!({ "interval_ms": 86_400_001u64 }), "interval must be between 10 s and 24 h"),
            (json!({ "interval_ms": 60_000, "site_id": "x" }), "unknown field `site_id`"),
        ] {
            let (status, body) = send(&pool, "PUT", &uri, &operator, Some(bad.clone())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
            assert!(body["error"].as_str().unwrap().contains(expected), "{body}");
        }

        // Viewers may not; another site's operator does not see it.
        let (status, _) = send(&pool, "PUT", &uri, &viewer, Some(json!({ "interval_ms": 30_000 }))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let lyon_op = login(&pool, "lyon-op", Role::Operator, GrantScope::Site(f.lyon)).await;
        for uri in [uri.clone(), format!("/api/sites/{}/check-interval", Uuid::new_v4()), "/api/sites/x/check-interval".into()] {
            let (status, _) = send(&pool, "PUT", &uri, &lyon_op, Some(json!({ "interval_ms": 30_000 }))).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        }

        // Back to the built-in interval.
        let (status, body) = send(&pool, "PUT", &uri, &operator, Some(json!({ "interval_ms": null }))).await;
        assert_eq!((status, body), (StatusCode::OK, json!({ "interval_ms": null })));
        let (_, body) = send(&pool, "GET", &format!("/api/sites/{}/sensors", f.paris), &viewer, None).await;
        assert_eq!(body["check_interval_origin"], "default");

        // Audited with the value before and after.
        let rows: Vec<(String, Option<String>, Value)> = sqlx::query_as(
            "SELECT action, target_id, details FROM audit_log WHERE action = 'site.check_interval' ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let site = f.paris.to_string();
        assert_eq!(
            rows,
            [
                ("site.check_interval".to_owned(), Some(site.clone()), json!({ "before": null, "after": 3_600_000 })),
                ("site.check_interval".to_owned(), Some(site), json!({ "before": 3_600_000, "after": null })),
            ]
        );
    }

    #[sqlx::test]
    async fn recommendations_follow_the_report_and_the_checks(pool: PgPool) {
        let f = fleet(&pool).await;
        let uri = format!("/api/servers/{}/recommendations", f.paris_server);
        let viewer = login(&pool, "paris-viewer", Role::Viewer, GrantScope::Site(f.paris)).await;
        let operator = login(&pool, "paris-op", Role::Operator, GrantScope::Site(f.paris)).await;

        // No report yet.
        let (status, body) = send(&pool, "GET", &uri, &viewer, None).await;
        assert_eq!((status, body), (StatusCode::OK, json!({ "reported_at": null, "recommendations": [] })));

        sqlx::query(
            "INSERT INTO server_discovery (server_id, report, reported_at)
             VALUES ($1, $2, now())",
        )
        .bind(f.paris_server)
        .bind(json!({
            "services": ["postgresql@16-main.service"],
            "ports": [{ "port": 5432, "loopback_only": false, "local": true }],
            "mounts": [],
        }))
        .execute(&pool)
        .await
        .unwrap();
        let (status, body) = send(&pool, "GET", &uri, &viewer, None).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body["reported_at"].is_string());
        let recommendation = &body["recommendations"][0];
        assert_eq!(body["recommendations"].as_array().unwrap().len(), 1);
        assert_eq!(recommendation["key"], "postgresql");
        assert_eq!(recommendation["title"], "PostgreSQL is running");
        assert_eq!(recommendation["evidence"], json!(["postgresql@16-main.service is running", "port 5432 is listening"]));
        assert_eq!(
            recommendation["checks"][0],
            json!({
                "kind": "systemd",
                "params": { "units": "postgresql@16-main.service" },
                "interval_ms": null,
                "alerts": [{ "metric": "active", "comparison": "<", "warning": null, "critical": 1.0, "duration_s": 60 }],
                "asks": [],
            })
        );
        // Its own check instead of the port's, with the password to give.
        let check = &recommendation["checks"][1];
        assert_eq!(check["kind"], "postgresql");
        assert_eq!(check["params"], json!({ "host": "127.0.0.1", "port": "5432", "user": "monitorflow" }));
        assert_eq!(check["asks"], json!(["password"]));
        assert_eq!(check["alerts"][0]["metric"], "up");
        assert!(recommendation["note"]["en"].as_str().unwrap().contains("pg_monitor"));
        assert_eq!(recommendation["dismissed_at"], Value::Null);
        // The rules of a server's system only: none of these on Windows.
        let set_family = |family: &'static str| {
            sqlx::query("UPDATE servers SET os_family = $1 WHERE id = $2")
                .bind(family)
                .bind(f.paris_server)
                .execute(&pool)
        };
        set_family("windows").await.unwrap();
        let (_, body) = send(&pool, "GET", &uri, &viewer, None).await;
        assert_eq!(body["recommendations"], json!([]));
        set_family("debian").await.unwrap();

        // Lyon's people do not see it; viewers cannot dismiss.
        let lyon = login(&pool, "lyon-op", Role::Operator, GrantScope::Site(f.lyon)).await;
        let (status, _) = send(&pool, "GET", &uri, &lyon, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let key = json!({ "key": "postgresql" });
        let (status, _) = send(&pool, "POST", &format!("{uri}/dismiss"), &viewer, Some(key.clone())).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // Only a current recommendation is dismissed.
        let (status, _) = send(&pool, "POST", &format!("{uri}/dismiss"), &operator, Some(json!({ "key": "redis" }))).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = send(&pool, "POST", &format!("{uri}/dismiss"), &operator, Some(key.clone())).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, body) = send(&pool, "GET", &uri, &viewer, None).await;
        assert_eq!(body["recommendations"][0]["dismissed_by"], "paris-op");
        let (status, _) = send(&pool, "POST", &format!("{uri}/restore"), &operator, Some(key.clone())).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = send(&pool, "POST", &format!("{uri}/restore"), &operator, Some(key)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let actions: Vec<(String, Option<String>, Value)> = sqlx::query_as(
            "SELECT action, target_id, details FROM audit_log
             WHERE action LIKE 'check_recommendation.%' ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let server = Some(f.paris_server.to_string());
        assert_eq!(
            actions,
            [
                ("check_recommendation.dismiss".to_owned(), server.clone(), json!({ "key": "postgresql" })),
                ("check_recommendation.restore".to_owned(), server, json!({ "key": "postgresql" })),
            ]
        );

        // The site checks PostgreSQL and the server the service: nothing left.
        for (owner, row) in [
            (
                format!("/api/sites/{}/sensor_configs", f.paris),
                json!({ "kind": "postgresql", "interval_ms": 60_000, "params": { "host": "localhost" } }),
            ),
            (
                format!("/api/servers/{}/sensor_configs", f.paris_server),
                json!({ "kind": "systemd", "name": "service_pg", "interval_ms": 60_000, "params": { "units": "postgresql@16-main.service" } }),
            ),
        ] {
            let (status, body) = send(&pool, "POST", &owner, &operator, Some(row)).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
        let (_, body) = send(&pool, "GET", &uri, &viewer, None).await;
        assert_eq!(body["recommendations"], json!([]));
    }

    #[sqlx::test]
    async fn windows_servers_get_recommendations_from_their_services(pool: PgPool) {
        let f = fleet(&pool).await;
        let uri = format!("/api/servers/{}/recommendations", f.paris_server);
        let operator = login(&pool, "paris-op", Role::Operator, GrantScope::Site(f.paris)).await;
        sqlx::query("UPDATE servers SET os_family = 'windows' WHERE id = $1")
            .bind(f.paris_server)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO server_discovery (server_id, report, reported_at)
             VALUES ($1, $2, now())",
        )
        .bind(f.paris_server)
        .bind(json!({
            "services": [],
            "ports": [{ "port": 80, "loopback_only": false, "local": true }],
            "mounts": [{ "path": "C:\\", "fs_type": "ntfs", "source_host": "" }],
            "windows_services": [{ "name": "W3SVC", "display_name": "World Wide Web Publishing Service" }],
        }))
        .execute(&pool)
        .await
        .unwrap();
        let (status, body) = send(&pool, "GET", &uri, &operator, None).await;
        assert_eq!(status, StatusCode::OK);
        let recommendations = body["recommendations"].as_array().unwrap();
        assert_eq!(recommendations.len(), 1, "{body}");
        let iis = &recommendations[0];
        assert_eq!((&iis["key"], &iis["title"]), (&json!("iis"), &json!("IIS is running")));
        let kinds: Vec<&str> = iis["checks"].as_array().unwrap().iter().map(|c| c["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["windows_service", "port", "http"]);
        assert_eq!(iis["checks"][0]["params"], json!({ "services": "W3SVC" }));

        // A check of the service, named in another case, covers it.
        let (status, body) = send(
            &pool,
            "POST",
            &format!("/api/servers/{}/sensor_configs", f.paris_server),
            &operator,
            Some(json!({ "kind": "windows_service", "name": "service_w3svc", "interval_ms": 60_000, "params": { "services": "w3svc" } })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let (_, body) = send(&pool, "GET", &uri, &operator, None).await;
        let kinds: Vec<&str> =
            body["recommendations"][0]["checks"].as_array().unwrap().iter().map(|c| c["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["port", "http"]);
    }

    #[sqlx::test]
    async fn a_proxmox_node_is_offered_its_check_until_it_has_one(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let f = fleet(&pool).await;
        let uri = format!("/api/servers/{}/recommendations", f.paris_server);
        let operator = login(&pool, "paris-op", Role::Operator, GrantScope::Site(f.paris)).await;
        sqlx::query(
            "INSERT INTO server_discovery (server_id, report, reported_at)
             VALUES ($1, $2, now())",
        )
        .bind(f.paris_server)
        .bind(json!({
            "services": ["pveproxy.service"],
            "ports": [{ "port": 8006, "loopback_only": false, "local": true }],
            "mounts": [],
        }))
        .execute(&pool)
        .await
        .unwrap();
        let kinds = |body: &Value| -> Vec<String> {
            body["recommendations"][0]["checks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["kind"].as_str().unwrap().to_owned())
                .collect()
        };

        // The check comes prefilled but without a token, with the note
        // that says how to make one, in both languages.
        let (status, body) = send(&pool, "GET", &uri, &operator, None).await;
        assert_eq!(status, StatusCode::OK);
        let recommendation = &body["recommendations"][0];
        assert_eq!(recommendation["key"], "proxmox");
        assert_eq!(kinds(&body), ["systemd", "port", "proxmox"]);
        assert_eq!(
            recommendation["checks"][2]["params"],
            json!({ "host": "127.0.0.1", "port": "8006", "token_id": "monitorflow@pve!monitorflow" })
        );
        assert!(recommendation["note"]["en"].as_str().unwrap().contains("pveum"));
        assert!(recommendation["note"]["fr"].as_str().unwrap().contains("pveum"));

        // Without its token, no Proxmox check is made: neither added by
        // hand nor by accepting the recommendation as proposed.
        let secret = "3f2a7c1e-5b4d-4e8a-9c6f-0123456789ab";
        let configs = format!("/api/servers/{}/sensor_configs", f.paris_server);
        let (status, body) = send(&pool, "POST", &configs, &operator, Some(json!({ "kind": "proxmox", "interval_ms": 60_000, "params": {} }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body["error"].as_str().unwrap().contains("needs `token`"), "{body}");
        let accept = format!("{uri}/accept");
        let (status, body) = send(&pool, "POST", &accept, &operator, Some(json!({ "accept": [{ "key": "proxmox" }] }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (_, body) = send(&pool, "GET", &uri, &operator, None).await;
        assert_eq!(kinds(&body), ["systemd", "port", "proxmox"], "nothing was added");

        // Accepted with the token pasted, its secret sealed; the
        // recommendation is gone.
        let proposed = body["recommendations"][0]["checks"][2].clone();
        let mut params = proposed["params"].clone();
        params["token"] = json!(secret);
        let (status, body) = send(
            &pool,
            "POST",
            &accept,
            &operator,
            Some(json!({ "accept": [{ "key": "proxmox", "changes": [{ "check": proposed, "params": params }] }] })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert!(!body.to_string().contains(secret), "{body}");
        let (_, body) = send(&pool, "GET", &configs, &operator, None).await;
        let row = body["entries"].as_array().unwrap().iter().find(|e| e["kind"] == "proxmox").unwrap().clone();
        assert_eq!(row["secret_set"], true);
        assert!(row["params"].get("token").is_none(), "{row}");
        let (_, body) = send(&pool, "GET", &uri, &operator, None).await;
        assert_eq!(body["recommendations"], json!([]));
        let audit: Vec<(Value,)> = sqlx::query_as("SELECT details FROM audit_log").fetch_all(&pool).await.unwrap();
        assert!(audit.iter().all(|(d,)| !d.to_string().contains(secret)));

        // A Proxmox check the server has, here left to its defaults,
        // covers the proposal on its own.
        sqlx::query("DELETE FROM sensor_configs WHERE server_id = $1 AND kind <> 'proxmox'")
            .bind(f.paris_server)
            .execute(&pool)
            .await
            .unwrap();
        let (_, body) = send(&pool, "GET", &uri, &operator, None).await;
        assert_eq!(kinds(&body), ["systemd", "port"]);
    }

    #[sqlx::test]
    async fn usage_counts_servers_over_the_sites_read(pool: PgPool) {
        let f = fleet(&pool).await;
        // A second Paris server, and a removed one that counts for nothing.
        for (peer, revoked) in [("agent-paris-2", false), ("agent-paris-old", true)] {
            sqlx::query(
                "INSERT INTO servers (peer_id, site_id, hostname, os_family, revoked_at)
                 VALUES ($1, $2, $1, 'debian', CASE WHEN $3 THEN now() END)",
            )
            .bind(peer)
            .bind(f.paris)
            .bind(revoked)
            .execute(&pool)
            .await
            .unwrap();
        }
        let insert = |site: Option<Uuid>, server: Option<Uuid>, name: &str, enabled: bool| {
            let pool = pool.clone();
            let name = name.to_owned();
            async move {
                sqlx::query(
                    "INSERT INTO sensor_configs (site_id, server_id, kind, name, interval_ms, params, enabled)
                     VALUES ($1, $2, 'port', $3, 60000, '{\"port\": 22}', $4)",
                )
                .bind(site)
                .bind(server)
                .bind(name)
                .bind(enabled)
                .execute(&pool)
                .await
                .unwrap();
            }
        };
        insert(Some(f.paris), None, "port_22", true).await;
        insert(None, Some(f.paris_server), "port_5432", true).await;
        insert(None, Some(f.paris_server), "port_8080", false).await;
        insert(None, Some(f.lyon_server), "port_5432", true).await;
        insert(Some(f.lyon), None, "port_443", true).await;

        let usage = |cookie: String| {
            let pool = pool.clone();
            async move {
                let (status, body) = send(&pool, "GET", "/api/checks/usage", &cookie, None).await;
                assert_eq!(status, StatusCode::OK);
                body["checks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| (c["name"].as_str().unwrap().to_owned(), c["servers"].as_i64().unwrap()))
                    .collect::<Vec<_>>()
            }
        };
        let paris = login(&pool, "paris-viewer", Role::Viewer, GrantScope::Site(f.paris)).await;
        assert_eq!(usage(paris).await, [("port_22".to_owned(), 2), ("port_5432".to_owned(), 1)]);
        let admin = login(&pool, "admin", Role::Administrator, GrantScope::Global).await;
        assert_eq!(
            usage(admin).await,
            [("port_22".to_owned(), 2), ("port_5432".to_owned(), 2), ("port_443".to_owned(), 1)]
        );
    }

    #[sqlx::test]
    async fn website_checks_keep_their_password_sealed(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let f = fleet(&pool).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(f.paris)).await;
        let uri = format!("/api/servers/{}/sensor_configs", f.paris_server);
        let row = |params: Value| {
            json!({"kind": "http", "instance": "shop", "interval_ms": 60_000, "params": params})
        };

        // Never in clear on the network, never over a plain URL.
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(row(json!({
            "url": "http://shop.test/", "username": "monitor", "password": "s3cret"
        })))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"].as_str().unwrap().contains("https"), "{body}");

        let (status, body) = send(&pool, "POST", &uri, &operator, Some(row(json!({
            "url": "https://shop.test/", "username": "monitor", "password": "s3cret",
            "contains": "Add to cart"
        })))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["secret_set"], true);
        assert!(body["params"].get("password").is_none(), "{body}");
        assert!(!body.to_string().contains("s3cret"));
        let id = body["id"].as_str().unwrap().to_owned();
        let stored: String = sqlx::query_scalar("SELECT secret FROM sensor_configs WHERE id = $1::uuid")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(stored.starts_with("mfs1:") && !stored.contains("s3cret"), "{stored}");

        // The agent gets it in clear, over its mTLS stream.
        let store = SensorConfigStore::new(pool.clone());
        let config = store.load("agent-paris").await.unwrap().unwrap();
        let check = config.sensors.iter().find(|s| s.kind == "http").unwrap();
        assert_eq!(check.params["password"], "s3cret");
        assert_eq!(check.params["username"], "monitor");

        // An update without it keeps it; "" removes it.
        let (status, body) = send(&pool, "PUT", &format!("/api/sensor_configs/{id}"), &operator, Some(row(json!({"url": "https://shop.test/", "username": "monitor"})))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["secret_set"], true);
        let config = store.load("agent-paris").await.unwrap().unwrap();
        let check = config.sensors.iter().find(|s| s.kind == "http").unwrap();
        assert_eq!(check.params["password"], "s3cret");
        // A kept password still needs https.
        let (status, _) = send(&pool, "PUT", &format!("/api/sensor_configs/{id}"), &operator, Some(row(json!({"url": "http://shop.test/", "username": "monitor"})))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        // Nor does it follow the check to another host or port.
        for url in ["https://other.test/", "https://shop.test:8443/"] {
            let (status, body) = send(&pool, "PUT", &format!("/api/sensor_configs/{id}"), &operator, Some(row(json!({"url": url, "username": "monitor"})))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert!(body["error"].as_str().unwrap().contains("password"), "{body}");
        }
        let (status, body) = send(&pool, "PUT", &format!("/api/sensor_configs/{id}"), &operator, Some(row(json!({"url": "https://shop.test/cart", "username": "monitor"})))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["secret_set"], true);
        let (status, body) = send(&pool, "PUT", &format!("/api/sensor_configs/{id}"), &operator, Some(row(json!({"url": "https://shop.test/", "password": ""})))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["secret_set"], false);

        // Lists, the effective view and the audit log never show it.
        let (_, list) = send(&pool, "GET", &uri, &operator, None).await;
        let (_, effective) = send(&pool, "GET", &format!("/api/servers/{}/sensors", f.paris_server), &operator, None).await;
        for text in [list.to_string(), effective.to_string()] {
            assert!(!text.contains("s3cret"), "{text}");
        }
        for (_, _, details) in audit(&pool).await {
            assert!(!details.to_string().contains("s3cret"), "{details}");
        }
    }

    #[sqlx::test]
    async fn website_checks_run_by_a_probe_get_their_password_there(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let f = fleet(&pool).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(f.paris)).await;
        let (status, body) = send(&pool, "POST", &format!("/api/servers/{}/sensor_configs", f.paris_server), &operator, Some(json!({"kind": "http", "instance": "shop", "interval_ms": 60_000,
                        "params": {"url": "https://shop.test/", "password": "t0ken"},
                        "probe": "central"}))).await;
        // Who runs it is the row's probe (ADR-0148).
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["probe"], "central");

        let config = SensorConfigStore::new(pool.clone()).load("agent-paris").await.unwrap().unwrap();
        assert!(config.sensors.iter().all(|s| s.kind != "http"), "{:?}", config.sensors);
        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        let check = &sets["central"].checks[0];
        assert_eq!(check.kind, "http");
        assert_eq!(check.config.params["password"], "t0ken");
        assert!(!check.config.params.contains_key("host"));

        // Without checks there is nothing to read; with one, the metrics
        // database answers (none here).
        let (status, body) = send(&pool, "GET", &format!("/api/servers/{}/website-checks", f.lyon_server), &operator, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        let (status, _) = send(&pool, "GET", &format!("/api/servers/{}/website-checks", f.paris_server), &operator, None).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
    }

    #[sqlx::test]
    async fn kubernetes_checks_seal_their_token_and_ca(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let f = fleet(&pool).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(f.paris)).await;
        let (status, device) = send(&pool, "POST", "/api/devices", &operator, Some(json!({
            "site_id": f.paris, "name": "k8s-prod", "address": "192.0.2.60"
        }))).await;
        assert_eq!(status, StatusCode::CREATED, "{device}");
        let device = device["id"].as_str().unwrap().to_owned();
        let uri = format!("/api/servers/{device}/sensor_configs");
        let mut params = rcgen::CertificateParams::default();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca = params.self_signed(&rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap()).unwrap().pem();
        let token = "eyJhbGciOiJSUzI1NiJ9.k8s-s3cret-token.sig";

        // Run by a probe only, never by an agent.
        let (status, body) = send(&pool, "POST", &format!("/api/servers/{}/sensor_configs", f.paris_server), &operator, Some(json!({"kind": "kubernetes", "interval_ms": 60_000, "params": {"host": "192.0.2.61", "token": token}}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"].as_str().unwrap().contains("set `probe`"), "{body}");
        // A CA that is not one is refused.
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "kubernetes", "interval_ms": 60_000, "probe": "central",
            "params": {"token": token, "ca_certificate": "not a certificate"}
        }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "kubernetes", "interval_ms": 60_000, "probe": "central", "default_alerts": true,
            "params": {"token": token, "ca_certificate": ca, "namespaces": "^shop"}
        }))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["secret_set"], true);
        let text = body.to_string();
        assert!(!text.contains("k8s-s3cret") && !text.contains("BEGIN CERTIFICATE"), "{body}");
        assert_eq!(body["params"], json!({"namespaces": "^shop"}));
        let id = body["id"].as_str().unwrap().to_owned();
        let alerts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM thresholds WHERE server_id = $1::uuid AND metric LIKE 'monitorflow_kubernetes_%'")
            .bind(&device).fetch_one(&pool).await.unwrap();
        assert_eq!(alerts, monitorflow_apps::templates::KUBERNETES_TEMPLATE.alerts.len() as i64);

        // The probe gets both, at the device's address.
        let probe_params = || async {
            let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
            sets["central"].checks.iter().find(|c| c.kind == "kubernetes").unwrap().config.params.clone()
        };
        let sent = probe_params().await;
        assert_eq!(sent["token"], token);
        assert_eq!(sent["ca_certificate"], ca);
        assert_eq!(sent["host"], "192.0.2.60");

        // An update without the token keeps both; the CA alone is refused;
        // a new token without a CA replaces both.
        let row = |params: Value| json!({"kind": "kubernetes", "interval_ms": 120_000, "probe": "central", "params": params});
        let put = format!("/api/sensor_configs/{id}");
        let (status, body) = send(&pool, "PUT", &put, &operator, Some(row(json!({})))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(probe_params().await["ca_certificate"], ca);
        let (status, body) = send(&pool, "PUT", &put, &operator, Some(row(json!({"ca_certificate": ca})))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"].as_str().unwrap().contains("`token` must be given with `ca_certificate`"), "{body}");
        let (status, body) = send(&pool, "PUT", &put, &operator, Some(row(json!({"host": "192.0.2.99"})))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"].as_str().unwrap().contains("`token`"), "{body}");
        let (status, body) = send(&pool, "PUT", &put, &operator, Some(row(json!({"token": "new-token-value"})))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let sent = probe_params().await;
        assert_eq!(sent["token"], "new-token-value");
        assert!(!sent.contains_key("ca_certificate"));

        for (_, _, details) in audit(&pool).await {
            let text = details.to_string();
            assert!(!text.contains("k8s-s3cret") && !text.contains("new-token-value") && !text.contains("BEGIN"), "{text}");
        }
    }

    #[sqlx::test]
    async fn proxmox_checks_seal_their_token(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let f = fleet(&pool).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(f.paris)).await;
        let uri = format!("/api/servers/{}/sensor_configs", f.paris_server);
        let secret = "3f2a7c1e-5b4d-4e8a-9c6f-0123456789ab";
        let print = "AB:".repeat(31) + "AB";

        // A token ID that is not one is refused as the agent would.
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "proxmox", "interval_ms": 60_000, "params": {"token_id": "monitorflow", "token": secret}
        }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"].as_str().unwrap().contains("user@realm!tokenid"), "{body}");

        // On the node's own agent by default, with its alerts.
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "proxmox", "interval_ms": 60_000, "default_alerts": true,
            "params": {"token": secret, "fingerprint": print}
        }))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["secret_set"], true);
        assert!(!body.to_string().contains(secret), "{body}");
        assert_eq!(body["params"], json!({"fingerprint": print}));
        let id = body["id"].as_str().unwrap().to_owned();
        let alerts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM thresholds WHERE server_id = $1 AND metric LIKE 'monitorflow_proxmox_%'")
            .bind(f.paris_server).fetch_one(&pool).await.unwrap();
        assert_eq!(alerts, monitorflow_apps::templates::PROXMOX_TEMPLATE.alerts.len() as i64);
        let sent = || async {
            let config = SensorConfigStore::new(pool.clone()).load("agent-paris").await.unwrap().unwrap();
            config.sensors.iter().find(|s| s.kind == "proxmox").unwrap().params.clone()
        };
        assert_eq!(sent().await["token"], secret);

        // An update without the token keeps it, but not for another node.
        let put = format!("/api/sensor_configs/{id}");
        let row = |params: Value| json!({"kind": "proxmox", "interval_ms": 120_000, "params": params});
        let (status, body) = send(&pool, "PUT", &put, &operator, Some(row(json!({"fingerprint": print})))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(sent().await["token"], secret);
        let (status, body) = send(&pool, "PUT", &put, &operator, Some(row(json!({"host": "192.0.2.12"})))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"].as_str().unwrap().contains("`token`"), "{body}");

        // From a probe, at a device's address.
        let (status, device) = send(&pool, "POST", "/api/devices", &operator, Some(json!({
            "site_id": f.paris, "name": "pve-cluster", "address": "192.0.2.11"
        }))).await;
        assert_eq!(status, StatusCode::CREATED, "{device}");
        let device = device["id"].as_str().unwrap().to_owned();
        let (status, body) = send(&pool, "POST", &format!("/api/servers/{device}/sensor_configs"), &operator, Some(json!({
            "kind": "proxmox", "interval_ms": 60_000, "probe": "central", "params": {"token": secret}
        }))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        let check = sets["central"].checks.iter().find(|c| c.kind == "proxmox").unwrap();
        assert_eq!(check.config.params["token"], secret);
        assert_eq!(check.config.params["host"], "192.0.2.11");

        for (_, _, details) in audit(&pool).await {
            assert!(!details.to_string().contains(secret), "{details}");
        }
    }

    #[sqlx::test]
    async fn application_checks_keep_their_password_and_bring_their_alerts(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let f = fleet(&pool).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(f.paris)).await;
        let uri = format!("/api/servers/{}/sensor_configs", f.paris_server);

        // The templates, for anyone signed in.
        let (status, body) = send(&pool, "GET", "/api/check-templates", &operator, None).await;
        assert_eq!(status, StatusCode::OK);
        let kinds: Vec<&str> = body["templates"].as_array().unwrap().iter()
            .map(|t| t["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["postgresql", "mysql", "mssql", "redis", "jmx", "docker", "kubernetes", "proxmox", "restic", "borg", "pbs", "windows_backup", "veeam", "veeam_agent"]);

        // Bad parameters are refused as the agent would.
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "postgresql", "interval_ms": 60_000, "params": {"tls": "maybe"}
        }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "postgresql", "interval_ms": 60_000, "default_alerts": true,
            "params": {"user": "monitorflow", "password": "pg-s3cret"}
        }))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["name"], "postgresql");
        assert_eq!(body["secret_set"], true);
        assert!(!body.to_string().contains("pg-s3cret"), "{body}");
        let id = body["id"].as_str().unwrap().to_owned();

        // Its template's alerts, as thresholds of the server.
        let metrics: Vec<String> = sqlx::query_scalar(
            "SELECT metric FROM thresholds WHERE server_id = $1 ORDER BY metric")
            .bind(f.paris_server).fetch_all(&pool).await.unwrap();
        assert!(metrics.contains(&"monitorflow_postgresql_up".to_owned()), "{metrics:?}");
        assert!(metrics.contains(&"monitorflow_postgresql_connections_ratio".to_owned()));
        let up: (Option<f64>, i32) = sqlx::query_as(
            "SELECT critical, duration_s FROM thresholds WHERE server_id = $1 AND metric = 'monitorflow_postgresql_up'")
            .bind(f.paris_server).fetch_one(&pool).await.unwrap();
        assert_eq!(up, (Some(1.0), 120));

        // The agent gets the password over its stream.
        let store = SensorConfigStore::new(pool.clone());
        let config = store.load("agent-paris").await.unwrap().unwrap();
        let check = config.sensors.iter().find(|s| s.kind == "postgresql").unwrap();
        assert_eq!(check.params["password"], "pg-s3cret");

        // Kept on an update at the same address, not to another one.
        let row = |params: Value| json!({"kind": "postgresql", "interval_ms": 120_000, "params": params});
        let (status, body) = send(&pool, "PUT", &format!("/api/sensor_configs/{id}"), &operator, Some(row(json!({"user": "monitorflow"})))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["secret_set"], true);
        for params in [json!({"host": "10.0.0.9"}), json!({"port": 6432})] {
            let (status, body) = send(&pool, "PUT", &format!("/api/sensor_configs/{id}"), &operator, Some(row(params))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert!(body["error"].as_str().unwrap().contains("password"), "{body}");
        }

        // Docker runs on the agent only; Redis from a probe names its host.
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "docker", "interval_ms": 60_000, "probe": "central"
        }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "redis", "interval_ms": 60_000, "probe": "central",
            "params": {"host": "10.0.0.12", "password": "r3dis-pw"}
        }))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        let redis = sets["central"].checks.iter().find(|c| c.kind == "redis").unwrap();
        assert_eq!(redis.config.params["password"], "r3dis-pw");
        assert_eq!(redis.config.params["host"], "10.0.0.12");
        // Without default_alerts, none are added.
        let redis_alerts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM thresholds WHERE metric LIKE 'monitorflow_redis_%'")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(redis_alerts, 0);

        // SQL Server from the central server, with its alerts.
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "mssql", "interval_ms": 60_000, "probe": "central", "default_alerts": true,
            "params": {"host": "10.0.0.13", "password": "mssql-pw"}
        }))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["secret_set"], true);
        assert!(!body.to_string().contains("mssql-pw"), "{body}");
        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        let mssql = sets["central"].checks.iter().find(|c| c.kind == "mssql").unwrap();
        assert_eq!(mssql.config.params["password"], "mssql-pw");
        let ple: (Option<f64>, i32) = sqlx::query_as(
            "SELECT warning, duration_s FROM thresholds WHERE server_id = $1
             AND metric = 'monitorflow_mssql_page_life_expectancy_seconds'")
            .bind(f.paris_server).fetch_one(&pool).await.unwrap();
        assert_eq!(ple, (Some(300.0), 900));

        // A Windows sign-in runs on the Windows agent, never from a probe;
        // a named instance's port comes from SQL Server Browser.
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "mssql", "name": "mssql_sales", "interval_ms": 60_000, "probe": "central",
            "params": {"host": "192.0.2.13", "instance": "SALES", "auth": "windows"}
        }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"].as_str().unwrap().contains("Windows agent"), "{body}");
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "mssql", "name": "mssql_sales", "interval_ms": 60_000,
            "params": {"instance": "SALES", "auth": "windows", "tls": "strict"}
        }))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["params"]["instance"], "SALES");
        assert_eq!(body["secret_set"], false);
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "mssql", "name": "mssql_bad", "interval_ms": 60_000,
            "params": {"auth": "windows", "user": "EXAMPLE\\svc"}
        }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"].as_str().unwrap().contains("needs its password"), "{body}");

        for (_, _, details) in audit(&pool).await {
            let text = details.to_string();
            assert!(!text.contains("pg-s3cret") && !text.contains("r3dis-pw"), "{text}");
            assert!(!text.contains("mssql-pw"), "{text}");
        }
    }

    #[sqlx::test]
    async fn jmx_checks_send_their_password_over_https_only(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let f = fleet(&pool).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(f.paris)).await;
        let uri = format!("/api/servers/{}/sensor_configs", f.paris_server);

        // From a probe over plain HTTP, the password would cross the
        // network in clear.
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "jmx", "interval_ms": 60_000, "probe": "central",
            "params": {"host": "10.0.0.20", "user": "monitorflow", "password": "jmx-s3cret"}
        }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"].as_str().unwrap().contains("HTTPS"), "{body}");

        // Over HTTPS from the central server, sealed and sent to it alone.
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "jmx", "interval_ms": 60_000, "probe": "central", "default_alerts": true,
            "params": {"host": "10.0.0.20", "tls": "verify", "groups": "kafka",
                "user": "monitorflow", "password": "jmx-s3cret"}
        }))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["secret_set"], true);
        assert!(!body.to_string().contains("jmx-s3cret"), "{body}");
        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        let jmx = sets["central"].checks.iter().find(|c| c.kind == "jmx").unwrap();
        assert_eq!(jmx.config.params["password"], "jmx-s3cret");
        let metrics: Vec<String> = sqlx::query_scalar(
            "SELECT metric FROM thresholds WHERE server_id = $1 ORDER BY metric")
            .bind(f.paris_server).fetch_all(&pool).await.unwrap();
        for metric in ["monitorflow_jmx_up", "monitorflow_jmx_heap_usage_ratio",
            "monitorflow_jmx_gc_time_ratio", "monitorflow_jmx_kafka_under_min_isr"] {
            assert!(metrics.contains(&metric.to_owned()), "{metrics:?}");
        }

        // On the agent, to the loopback over HTTP.
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "jmx", "name": "tomcat", "interval_ms": 60_000,
            "params": {"port": 8778, "groups": "tomcat", "user": "monitorflow", "password": "jmx-s3cret"}
        }))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "jmx", "name": "jvm2", "interval_ms": 60_000, "params": {"groups": "jetty"}
        }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        for (_, _, details) in audit(&pool).await {
            assert!(!details.to_string().contains("jmx-s3cret"), "{details}");
        }
    }

    #[sqlx::test]
    async fn restic_checks_seal_both_secrets_and_watch_each_job(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let f = fleet(&pool).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(f.paris)).await;
        let uri = format!("/api/servers/{}/sensor_configs", f.paris_server);
        let repository = "s3:s3.example.com/backups";

        // A repository is read by the server's own agent.
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "restic", "interval_ms": 600_000, "probe": "central",
            "params": {"repository": repository, "password": "rest1c-pw"}
        }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        let (status, body) = send(&pool, "POST", &uri, &operator, Some(json!({
            "kind": "restic", "interval_ms": 600_000, "timeout_ms": 120_000,
            "default_alerts": true,
            "params": {"repository": repository, "password": "rest1c-pw",
                "storage_user": "AKIAEXAMPLE", "storage_key": "s3-s3cret"}
        }))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["secret_set"], true);
        let text = body.to_string();
        assert!(!text.contains("rest1c-pw") && !text.contains("s3-s3cret"), "{text}");
        let id = body["id"].as_str().unwrap().to_owned();

        // Failures, a last success too old, and a job gone silent.
        let rules: Vec<(String, String, Option<f64>, Option<f64>)> = sqlx::query_as(
            "SELECT metric, kind, warning, critical FROM thresholds
             WHERE server_id = $1 ORDER BY metric, kind DESC")
            .bind(f.paris_server).fetch_all(&pool).await.unwrap();
        let day = 86_400.0;
        assert_eq!(rules, [
            ("monitorflow_restic_job_status".into(), "value".into(), Some(1.0), Some(2.0)),
            ("monitorflow_restic_job_status".into(), "nodata".into(), Some(day), None),
            ("monitorflow_restic_job_success_age_seconds".into(), "value".into(),
                Some(26.0 * 3600.0), Some(50.0 * 3600.0)),
            ("monitorflow_restic_up".into(), "value".into(), None, Some(1.0)),
        ]);

        // The agent gets both secrets over its stream.
        let store = SensorConfigStore::new(pool.clone());
        let config = store.load("agent-paris").await.unwrap().unwrap();
        let check = config.sensors.iter().find(|s| s.kind == "restic").unwrap();
        assert_eq!(check.params["password"], "rest1c-pw");
        assert_eq!(check.params["storage_key"], "s3-s3cret");

        // Kept for the same repository, given again for another one, and
        // never a storage key without the password.
        let row = |params: Value| json!({"kind": "restic", "interval_ms": 600_000, "params": params});
        let put = format!("/api/sensor_configs/{id}");
        let same = row(json!({"repository": repository, "storage_user": "AKIAEXAMPLE", "group_by": "host"}));
        let (status, body) = send(&pool, "PUT", &put, &operator, Some(same)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let config = store.load("agent-paris").await.unwrap().unwrap();
        let check = config.sensors.iter().find(|s| s.kind == "restic").unwrap();
        assert_eq!(check.params["storage_key"], "s3-s3cret");
        let moved = row(json!({"repository": "s3:s3.example.com/other"}));
        let (status, body) = send(&pool, "PUT", &put, &operator, Some(moved)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"].as_str().unwrap().contains("password"), "{body}");
        let key_alone = row(json!({"repository": repository, "storage_key": "other"}));
        let (status, body) = send(&pool, "PUT", &put, &operator, Some(key_alone)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        let created = audit(&pool).await.into_iter()
            .find(|(action, _, _)| action == "sensor_config.create").unwrap().2;
        assert!(created["alerts_added"].to_string().contains("monitorflow_restic_job_status (nodata)"),
            "{created}");
        for (_, _, details) in audit(&pool).await {
            let text = details.to_string();
            assert!(!text.contains("rest1c-pw") && !text.contains("s3-s3cret"), "{text}");
        }
    }

    #[sqlx::test]
    async fn borg_checks_seal_the_passphrase_for_their_repository(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let f = fleet(&pool).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(f.paris)).await;
        let uri = format!("/api/servers/{}/sensor_configs", f.paris_server);
        let repository = "ssh://backup@nas.lan/./web-1";
        let row = |params: Value| json!({"kind": "borg", "interval_ms": 600_000, "params": params});

        let mut probed = row(json!({"repository": repository, "password": "b0rg-pass"}));
        probed["probe"] = json!("central");
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(probed)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        let mut created = row(json!({"repository": repository, "password": "b0rg-pass", "glob": "web-1-*"}));
        created["default_alerts"] = json!(true);
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(created)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["secret_set"], true);
        assert!(!body.to_string().contains("b0rg-pass"), "{body}");
        let id = body["id"].as_str().unwrap().to_owned();
        let store = SensorConfigStore::new(pool.clone());
        let config = store.load("agent-paris").await.unwrap().unwrap();
        let check = config.sensors.iter().find(|s| s.kind == "borg").unwrap();
        assert_eq!(check.params["password"], "b0rg-pass");

        // Kept for the same repository, given again for another one.
        let put = format!("/api/sensor_configs/{id}");
        let same = row(json!({"repository": repository, "glob": "web-2-*"}));
        let (status, body) = send(&pool, "PUT", &put, &operator, Some(same)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let config = store.load("agent-paris").await.unwrap().unwrap();
        let check = config.sensors.iter().find(|s| s.kind == "borg").unwrap();
        assert_eq!(check.params["password"], "b0rg-pass");
        let moved = row(json!({"repository": "ssh://backup@other.lan/./web-1"}));
        let (status, body) = send(&pool, "PUT", &put, &operator, Some(moved)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        // An unencrypted repository has no passphrase. A second check on
        // the server has a name of its own.
        let mut plain = row(json!({"repository": "/srv/borg"}));
        plain["name"] = json!("borg_local");
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(plain)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["secret_set"], false);

        for (_, _, details) in audit(&pool).await {
            assert!(!details.to_string().contains("b0rg-pass"), "{details}");
        }
    }

    #[sqlx::test]
    async fn windows_backup_checks_take_nothing_and_run_on_the_agent(pool: PgPool) {
        let f = fleet(&pool).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(f.paris)).await;
        let uri = format!("/api/servers/{}/sensor_configs", f.paris_server);
        let row = |params: Value| json!({"kind": "windows_backup", "interval_ms": 600_000, "params": params});

        let mut probed = row(json!({}));
        probed["probe"] = json!("central");
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(probed)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(row(json!({"host": "10.0.0.5"})))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        let mut created = row(json!({}));
        created["default_alerts"] = json!(true);
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(created)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["name"], "windows_backup");
        assert_eq!(body["secret_set"], false);
        let config = SensorConfigStore::new(pool.clone()).load("agent-paris").await.unwrap().unwrap();
        let check = config.sensors.iter().find(|s| s.kind == "windows_backup").unwrap();
        assert!(check.params.is_empty(), "{:?}", check.params);

        let created = audit(&pool).await.into_iter()
            .find(|(action, _, _)| action == "sensor_config.create").unwrap().2;
        let added = created["alerts_added"].to_string();
        assert!(added.contains("monitorflow_windows_backup_job_status (nodata)"), "{created}");
        assert!(added.contains("monitorflow_windows_backup_job_success_age_seconds"), "{created}");
    }

    #[sqlx::test]
    async fn pbs_checks_seal_their_token_and_run_from_a_probe(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let f = fleet(&pool).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(f.paris)).await;
        let (status, device) = send(&pool, "POST", "/api/devices", &operator, Some(json!({
            "site_id": f.paris, "name": "pbs-1", "address": "192.0.2.70"
        }))).await;
        assert_eq!(status, StatusCode::CREATED, "{device}");
        let device = device["id"].as_str().unwrap().to_owned();
        let uri = format!("/api/servers/{device}/sensor_configs");
        let token = "pbs-s3cret-token-0f4e";
        let row = |params: Value| json!({"kind": "pbs", "interval_ms": 600_000, "probe": "central", "params": params});

        // Never by an agent.
        let agent = json!({"kind": "pbs", "interval_ms": 600_000, "params": {"host": "192.0.2.71", "token": token}});
        let (status, body) = send(&pool, "POST", &format!("/api/servers/{}/sensor_configs", f.paris_server), &operator, Some(agent)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"].as_str().unwrap().contains("set `probe`"), "{body}");

        let mut created = row(json!({"token": token}));
        created["default_alerts"] = json!(true);
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(created)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["secret_set"], true);
        assert!(!body.to_string().contains("pbs-s3cret"), "{body}");
        let id = body["id"].as_str().unwrap().to_owned();
        let alerts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM thresholds WHERE server_id = $1::uuid AND metric LIKE 'monitorflow_pbs_%'")
            .bind(&device).fetch_one(&pool).await.unwrap();
        assert_eq!(alerts, monitorflow_apps::templates::PBS_TEMPLATE.alerts.len() as i64);

        // The probe gets the token, at the device's address.
        let probe_params = || async {
            let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
            sets["central"].checks.iter().find(|c| c.kind == "pbs").unwrap().config.params.clone()
        };
        let sent = probe_params().await;
        assert_eq!(sent["token"], token);
        assert_eq!(sent["host"], "192.0.2.70");

        // Kept for the same address, given again for another one.
        let put = format!("/api/sensor_configs/{id}");
        let (status, body) = send(&pool, "PUT", &put, &operator, Some(row(json!({"token_id": "monitorflow@pbs!probe"})))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(probe_params().await["token"], token);
        let (status, body) = send(&pool, "PUT", &put, &operator, Some(row(json!({"host": "192.0.2.99"})))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"].as_str().unwrap().contains("`token`"), "{body}");

        for (_, _, details) in audit(&pool).await {
            assert!(!details.to_string().contains("pbs-s3cret"), "{details}");
        }
    }

    #[sqlx::test]
    async fn veeam_agent_checks_take_nothing_and_run_on_the_agent(pool: PgPool) {
        let f = fleet(&pool).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(f.paris)).await;
        let uri = format!("/api/servers/{}/sensor_configs", f.paris_server);
        let row = |params: Value| json!({"kind": "veeam_agent", "interval_ms": 600_000, "params": params});

        let mut probed = row(json!({}));
        probed["probe"] = json!("central");
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(probed)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(row(json!({"host": "10.0.0.5"})))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

        let mut created = row(json!({}));
        created["default_alerts"] = json!(true);
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(created)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["name"], "veeam_agent");
        assert_eq!(body["secret_set"], false);
        let config = SensorConfigStore::new(pool.clone()).load("agent-paris").await.unwrap().unwrap();
        let check = config.sensors.iter().find(|s| s.kind == "veeam_agent").unwrap();
        assert!(check.params.is_empty(), "{:?}", check.params);

        let created = audit(&pool).await.into_iter()
            .find(|(action, _, _)| action == "sensor_config.create").unwrap().2;
        let added = created["alerts_added"].to_string();
        assert!(added.contains("monitorflow_veeam_agent_job_status (nodata)"), "{created}");
        assert!(added.contains("monitorflow_veeam_agent_job_success_age_seconds"), "{created}");
        assert!(added.contains("monitorflow_veeam_agent_up"), "{created}");
    }

    #[sqlx::test]
    async fn veeam_checks_seal_the_password_and_run_on_the_agent_or_a_probe(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let f = fleet(&pool).await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(f.paris)).await;
        let uri = format!("/api/servers/{}/sensor_configs", f.paris_server);
        let row = |params: Value| json!({"kind": "veeam", "interval_ms": 600_000, "params": params});

        // On the backup server's own agent, against 127.0.0.1.
        let mut created = row(json!({"user": "VBR01\\monitor", "password": "v33am-pw"}));
        created["default_alerts"] = json!(true);
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(created)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["secret_set"], true);
        assert!(!body.to_string().contains("v33am-pw"), "{body}");
        let config = SensorConfigStore::new(pool.clone()).load("agent-paris").await.unwrap().unwrap();
        let check = config.sensors.iter().find(|s| s.kind == "veeam").unwrap();
        assert_eq!(check.params["password"], "v33am-pw");
        let alerts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM thresholds WHERE server_id = $1::uuid AND metric LIKE 'monitorflow_veeam_%'")
            .bind(f.paris_server.to_string()).fetch_one(&pool).await.unwrap();
        assert_eq!(alerts, monitorflow_apps::templates::VEEAM_TEMPLATE.alerts.len() as i64);

        // Or from a probe, which needs the server's address.
        let mut probed = row(json!({"user": "monitor", "password": "v33am-pw"}));
        probed["probe"] = json!("central");
        probed["name"] = json!("veeam_dr");
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(probed.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        probed["params"]["host"] = json!("vbr-dr.example.lan");
        let (status, body) = send(&pool, "POST", &uri, &operator, Some(probed)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");

        for (_, _, details) in audit(&pool).await {
            assert!(!details.to_string().contains("v33am-pw"), "{details}");
        }
    }
}
