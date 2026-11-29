//! Custom SNMP checks of devices through the API against a real PostgreSQL
//! (ADR-0157), and Test and Browse against the snmpsim of
//! `deploy/snmpx-test` when `MF_SNMPX_SIM` names it. Ignored without
//! `DATABASE_URL`.

use api_support::{login, send};
use axum::http::StatusCode;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::Role;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

#[macro_use]
mod shared;
mod api_support;

async fn site(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO sites (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// The snmpsim of `deploy/snmpx-test` as `(address, port)`, when set.
fn simulator() -> Option<(String, u16)> {
    let addr = std::env::var("MF_SNMPX_SIM").ok()?;
    let (host, port) = addr.rsplit_once(':')?;
    Some((host.to_owned(), port.parse().ok()?))
}

fn firewall_check() -> Value {
    json!({"name": "snmp_fw", "probe": "central", "channels": [
        {"oid": "1.3.6.1.4.1.12356.101.4.1.8.0", "name": "Sessions", "unit": "sessions",
         "limits": {"warning": 5000, "critical": 8000, "duration_s": 300}},
        {"oid": "1.3.6.1.2.1.2.2.1.10.1", "name": "Inbound", "type": "counter", "multiply": 8},
        {"oid": "1.3.6.1.4.1.12356.101.4.1.1.0", "name": "Firmware", "type": "text", "match": "matches", "expect": "^v7\\."},
        {"oid": "1.3.6.1.4.1.12356.101.13.2.1.1.15.1", "name": "HA state", "lookup": "builtin:ok_warning_failed"}
    ]})
}

async fn rules(pool: &PgPool, device: &str) -> Vec<(String, String, Option<f64>, Option<f64>)> {
    sqlx::query_as("SELECT metric, comparison, warning, critical FROM thresholds WHERE server_id = $1::uuid ORDER BY metric")
        .bind(device)
        .fetch_all(pool)
        .await
        .unwrap()
}

db_tests! {
    #[sqlx::test]
    async fn custom_checks_with_their_limits(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(paris)).await;
        let viewer = login(&pool, "viewer", Role::Viewer, GrantScope::Site(paris)).await;
        let (address, port) = simulator().unwrap_or(("192.0.2.60".into(), 161));
        let device = json!({"site_id": paris, "name": "fw-edge", "address": address, "probe": "central",
                            "snmp": {"version": "v2c", "community": "firewall", "port": port}});
        let (status, fw) = send(&pool, "POST", "/api/devices", &operator, Some(device)).await;
        assert_eq!(status, StatusCode::CREATED, "{fw}");
        let id = fw["id"].as_str().unwrap().to_owned();
        let uri = format!("/api/devices/{id}/snmp-checks");

        assert_eq!(send(&pool, "POST", &uri, &viewer, Some(firewall_check())).await.0, StatusCode::FORBIDDEN);
        let (status, check) = send(&pool, "POST", &uri, &operator, Some(firewall_check())).await;
        assert_eq!(status, StatusCode::CREATED, "{check}");
        assert_eq!(check["instance"], json!("central"));
        let keys: Vec<&str> = check["channels"].as_array().unwrap().iter().map(|c| c["key"].as_str().unwrap()).collect();
        assert_eq!(keys, ["sessions", "inbound", "firmware", "ha"]);
        assert_eq!(check["channels"][0]["limits"]["critical"], json!(8000.0));
        assert_eq!(check["channels"][3]["state_metric"], json!("monitorflow_snmp_fw_ha_state"));
        assert_eq!(rules(&pool, &id).await.into_iter().filter(|r| r.0.starts_with("monitorflow_snmp_fw")).collect::<Vec<_>>(), [
            ("monitorflow_snmp_fw_firmware_state".to_string(), ">=".to_string(), Some(1.0), Some(2.0)),
            ("monitorflow_snmp_fw_ha_state".into(), ">=".into(), Some(1.0), Some(2.0)),
            ("monitorflow_snmp_fw_sessions".into(), ">".into(), Some(5000.0), Some(8000.0)),
        ]);
        assert_eq!(send(&pool, "POST", &uri, &operator, Some(firewall_check())).await.0, StatusCode::CONFLICT);
        let mut bad = firewall_check();
        bad["name"] = json!("snmp_bad");
        bad["channels"][2]["limits"] = json!({"warning": 1});
        let (status, error) = send(&pool, "POST", &uri, &operator, Some(bad)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error["error"].as_str().unwrap().contains("is a text"), "{error}");
        // The generic routes see the same row, flat.
        let (_, rows) = send(&pool, "GET", &format!("/api/servers/{id}/sensor_configs"), &viewer, None).await;
        let row = rows["entries"].as_array().unwrap().iter().find(|r| r["name"] == json!("snmp_fw")).unwrap();
        assert_eq!(row["kind"], json!("snmp_custom"));
        assert_eq!(row["params"]["lookup4"], json!("builtin:ok_warning_failed"));

        // A change drops a channel and the sessions' limits.
        let mut changed = firewall_check();
        changed["channels"].as_array_mut().unwrap().remove(3);
        changed["channels"][0]["limits"] = Value::Null;
        let (status, after) = send(&pool, "PUT", &format!("{uri}/snmp_fw"), &operator, Some(changed)).await;
        assert_eq!(status, StatusCode::OK, "{after}");
        assert_eq!(after["channels"].as_array().unwrap().len(), 3);
        let left: Vec<String> = rules(&pool, &id).await.into_iter().map(|r| r.0).filter(|m| m.starts_with("monitorflow_snmp_fw")).collect();
        assert_eq!(left, ["monitorflow_snmp_fw_firmware_state"]);
        let (_, list) = send(&pool, "GET", &uri, &viewer, None).await;
        assert_eq!(list["checks"].as_array().unwrap().len(), 1);
        assert_eq!(send(&pool, "PUT", &format!("{uri}/snmp_nope"), &operator, Some(firewall_check())).await.0, StatusCode::NOT_FOUND);

        if simulator().is_some() {
            // Test and Browse against the simulator, from the central server.
            let (status, read) = send(&pool, "POST", &format!("/api/devices/{id}/snmp/read"), &operator, Some(json!({"oids": ["1.3.6.1.2.1.1.5.0", "1.3.6.1.4.1.12356.101.4.1.8.0"]}))).await;
            assert_eq!(status, StatusCode::OK, "{read}");
            assert_eq!(read["objects"][0]["name"], json!("sysName.0"));
            assert_eq!(read["objects"][0]["value"], json!("fw-edge"));
            assert_eq!(read["objects"][1]["name"], json!("fgSysSesCount"), "named by the library");
            assert_eq!(read["objects"][1]["type"], json!("Gauge32"));
            let (_, walked) = send(&pool, "POST", &format!("/api/devices/{id}/snmp/read"), &operator, Some(json!({"walk": "1.3.6.1.4.1", "max": 3}))).await;
            assert_eq!((walked["objects"].as_array().unwrap().len(), walked["cut"].as_bool()), (3, Some(true)));
            assert_eq!(send(&pool, "POST", &format!("/api/devices/{id}/snmp/read"), &viewer, Some(json!({"walk": "1.3.6.1"}))).await.0, StatusCode::FORBIDDEN);
            let (status, tested) = send(&pool, "POST", &format!("/api/devices/{id}/snmp/test"), &operator, Some(firewall_check())).await;
            assert_eq!(status, StatusCode::OK, "{tested}");
            let channels = &tested["rows"][0]["channels"];
            assert!(channels[0]["value"].as_f64().unwrap() >= 1000.0, "{tested}");
            assert!(channels[1]["note"].as_str().unwrap().contains("second reading"));
            assert_eq!((channels[2]["state"].as_u64(), channels[2]["text"].as_str()), (Some(0), Some("v7.2.5")));
            assert_eq!((channels[3]["state"].as_u64(), channels[3]["text"].as_str()), (Some(0), Some("OK")));
        }

        assert_eq!(send(&pool, "DELETE", &format!("{uri}/snmp_fw"), &operator, None).await.0, StatusCode::NO_CONTENT);
        assert!(rules(&pool, &id).await.iter().all(|r| !r.0.starts_with("monitorflow_snmp_fw")));
        let actions: Vec<String> = sqlx::query_scalar("SELECT action FROM audit_log WHERE action LIKE 'snmp_check.%' ORDER BY id").fetch_all(&pool).await.unwrap();
        assert_eq!(actions, ["snmp_check.create", "snmp_check.update", "snmp_check.delete"]);
        let audit: Vec<String> = sqlx::query_scalar("SELECT details::text FROM audit_log").fetch_all(&pool).await.unwrap();
        assert!(audit.iter().all(|d| !d.contains("firewall")), "no community in the audit log");
    }
}
