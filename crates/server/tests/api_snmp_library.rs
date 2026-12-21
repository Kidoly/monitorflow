//! Lookups, MIB files and object names of custom SNMP checks through the
//! API against a real PostgreSQL (ADR-0157). Ignored without `DATABASE_URL`.

use api_support::{login, send};
use axum::http::StatusCode;
use monitorflow_server::api::users::GrantScope;
use monitorflow_server::api::Role;
use serde_json::json;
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

const NAS_MIB: &str = r#"
TEST-NAS-MIB DEFINITIONS ::= BEGIN
IMPORTS MODULE-IDENTITY, OBJECT-TYPE, Integer32, enterprises FROM SNMPv2-SMI
        DisplayString FROM SNMPv2-TC;
testNas MODULE-IDENTITY LAST-UPDATED "202611190000Z" ORGANIZATION "Test" CONTACT-INFO "none"
    DESCRIPTION "A test NAS." ::= { enterprises 99999 }
storage OBJECT IDENTIFIER ::= { testNas 3 }
raidTable OBJECT-TYPE SYNTAX SEQUENCE OF RaidEntry MAX-ACCESS not-accessible STATUS current
    DESCRIPTION "Volumes." ::= { storage 1 }
raidEntry OBJECT-TYPE SYNTAX RaidEntry MAX-ACCESS not-accessible STATUS current
    DESCRIPTION "A volume." INDEX { raidIndex } ::= { raidTable 1 }
RaidEntry ::= SEQUENCE { raidIndex Integer32, raidName DisplayString, raidStatus INTEGER }
raidIndex OBJECT-TYPE SYNTAX Integer32 MAX-ACCESS not-accessible STATUS current DESCRIPTION "Index." ::= { raidEntry 1 }
raidName OBJECT-TYPE SYNTAX DisplayString MAX-ACCESS read-only STATUS current DESCRIPTION "Name." ::= { raidEntry 2 }
raidStatus OBJECT-TYPE SYNTAX INTEGER { normal(1), degraded(11), crashed(12) } MAX-ACCESS read-only
    STATUS current DESCRIPTION "State." ::= { raidEntry 3 }
END
"#;

const EXTRA_MIB: &str = r#"
TEST-NAS-EXTRA-MIB DEFINITIONS ::= BEGIN
IMPORTS OBJECT-TYPE FROM SNMPv2-SMI testNas FROM TEST-NAS-MIB;
fanSpeed OBJECT-TYPE SYNTAX INTEGER UNITS "rpm" MAX-ACCESS read-only STATUS current
    DESCRIPTION "Fan." ::= { testNas 7 }
END
"#;

db_tests! {
    #[sqlx::test]
    async fn lookups_belong_to_the_customer(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let admin = login(&pool, "admin", Role::Operator, GrantScope::Global).await;
        let site_operator = login(&pool, "siteop", Role::Operator, GrantScope::Site(paris)).await;
        let viewer = login(&pool, "viewer", Role::Viewer, GrantScope::Site(paris)).await;
        let (_, list) = send(&pool, "GET", "/api/snmp-lookups", &viewer, None).await;
        let builtins = list["lookups"].as_array().unwrap();
        assert_eq!(builtins.len(), 6);
        assert!(builtins.iter().all(|l| l["builtin"] == json!(true) && l["can_change"] == json!(false)));
        let (status, one) = send(&pool, "GET", "/api/snmp-lookups/builtin:if_status", &viewer, None).await;
        assert_eq!((status, one["entries"][1]["name"].as_str()), (StatusCode::OK, Some("Down")));

        let body = json!({"name": "RAID state", "entries": [
            {"value": 1, "name": "Normal", "state": "ok"},
            {"value": 10, "max": 19, "name": "Degraded", "state": "critical"}]});
        // Viewers and operators of one site only read.
        assert_eq!(send(&pool, "POST", "/api/snmp-lookups", &viewer, Some(body.clone())).await.0, StatusCode::FORBIDDEN);
        assert_eq!(send(&pool, "POST", "/api/snmp-lookups", &site_operator, Some(body.clone())).await.0, StatusCode::FORBIDDEN);
        let (status, made) = send(&pool, "POST", "/api/snmp-lookups", &admin, Some(body.clone())).await;
        assert_eq!(status, StatusCode::CREATED, "{made}");
        assert_eq!(made["otherwise"], json!("warning"));
        let id = made["id"].as_str().unwrap().to_owned();
        assert_eq!(send(&pool, "POST", "/api/snmp-lookups", &admin, Some(body.clone())).await.0, StatusCode::CONFLICT);
        let mut bad = body.clone();
        bad["entries"] = json!([{"value": 5, "max": 1, "name": "x", "state": "ok"}]);
        assert_eq!(send(&pool, "POST", "/api/snmp-lookups", &admin, Some(bad)).await.0, StatusCode::BAD_REQUEST);
        let (_, list) = send(&pool, "GET", "/api/snmp-lookups", &site_operator, None).await;
        assert!(list.to_string().contains(&id), "a site's operator reads its customer's lookups");

        // A check names it; then it cannot go.
        let device = json!({"site_id": paris, "name": "nas", "address": "192.0.2.50", "snmp": {"version": "v2c", "community": "c"}});
        let (status, nas) = send(&pool, "POST", "/api/devices", &site_operator, Some(device)).await;
        assert_eq!(status, StatusCode::CREATED, "{nas}");
        let check = json!({"kind": "snmp_custom", "name": "snmp_raid", "interval_ms": 60000,
            "params": {"table": "1.3.6.1.4.1.99999.3.1.1", "oid1": "1.3.6.1.4.1.99999.3.1.1.3", "lookup1": id}});
        let (status, row) = send(&pool, "POST", &format!("/api/servers/{}/sensor_configs", nas["id"].as_str().unwrap()), &site_operator, Some(check)).await;
        assert_eq!(status, StatusCode::CREATED, "{row}");
        let (_, one) = send(&pool, "GET", &format!("/api/snmp-lookups/{id}"), &viewer, None).await;
        assert_eq!(one["used_by"], json!(1));
        // Built-in lookups are everyone's: each counts the checks they read.
        let check = json!({"kind": "snmp_custom", "name": "snmp_ports", "interval_ms": 60000,
            "params": {"table": "1.3.6.1.2.1.2.2.1", "oid1": "1.3.6.1.2.1.2.2.1.8", "lookup1": "builtin:if_status"}});
        let (status, row) = send(&pool, "POST", &format!("/api/servers/{}/sensor_configs", nas["id"].as_str().unwrap()), &site_operator, Some(check)).await;
        assert_eq!(status, StatusCode::CREATED, "{row}");
        let lyon = site(&pool, "lyon").await;
        let lyon_viewer = login(&pool, "lyon-viewer", Role::Viewer, GrantScope::Site(lyon)).await;
        for (who, count) in [(&viewer, 1), (&lyon_viewer, 0)] {
            let (_, one) = send(&pool, "GET", "/api/snmp-lookups/builtin:if_status", who, None).await;
            assert_eq!(one["used_by"], json!(count));
        }
        let mut renamed = body;
        renamed["name"] = json!("Volume state");
        let (status, changed) = send(&pool, "PUT", &format!("/api/snmp-lookups/{id}"), &admin, Some(renamed)).await;
        assert_eq!((status, changed["name"].as_str()), (StatusCode::OK, Some("Volume state")));
        assert_eq!(send(&pool, "PUT", "/api/snmp-lookups/builtin:if_status", &admin, Some(json!({"name": "x", "entries": []}))).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(send(&pool, "DELETE", &format!("/api/snmp-lookups/{id}"), &admin, None).await.0, StatusCode::CONFLICT);
        sqlx::query("DELETE FROM sensor_configs WHERE name = 'snmp_raid'").execute(&pool).await.unwrap();
        assert_eq!(send(&pool, "DELETE", &format!("/api/snmp-lookups/{id}"), &admin, None).await.0, StatusCode::NO_CONTENT);
        let actions: Vec<String> = sqlx::query_scalar("SELECT action FROM audit_log WHERE action LIKE 'snmp_lookup.%' ORDER BY id").fetch_all(&pool).await.unwrap();
        assert_eq!(actions, ["snmp_lookup.create", "snmp_lookup.update", "snmp_lookup.delete"]);
    }

    #[sqlx::test]
    async fn mib_files_name_objects(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let admin = login(&pool, "admin", Role::Operator, GrantScope::Global).await;
        let viewer = login(&pool, "viewer", Role::Viewer, GrantScope::Site(paris)).await;
        let file = |name: &str, text: &str| json!({"name": name, "text": text});
        // Alone, the extra module names what is missing.
        let (status, error) = send(&pool, "POST", "/api/snmp-mibs", &admin, Some(json!({"files": [file("extra.txt", EXTRA_MIB)]}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error["error"].as_str().unwrap().contains("TEST-NAS-MIB (for testNas)"), "{error}");
        let (status, error) = send(&pool, "POST", "/api/snmp-mibs", &admin, Some(json!({"files": [file("x.txt", "not a MIB")]}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error["error"].as_str().unwrap().contains("x.txt"), "{error}");
        assert_eq!(send(&pool, "POST", "/api/snmp-mibs", &viewer, Some(json!({"files": [file("nas.txt", NAS_MIB)]}))).await.0, StatusCode::FORBIDDEN);
        let (status, uploaded) = send(&pool, "POST", "/api/snmp-mibs", &admin, Some(json!({"files": [file("../nas.txt", NAS_MIB)]}))).await;
        assert_eq!(status, StatusCode::CREATED, "{uploaded}");
        assert_eq!(uploaded["mibs"][0]["module"], json!("TEST-NAS-MIB"));
        assert_eq!(uploaded["mibs"][0]["file_name"], json!("nas.txt"));
        assert_eq!(uploaded["offered_lookups"][0]["name"], json!("raidStatus"));
        assert_eq!(uploaded["offered_lookups"][0]["entries"][2]["state"], json!("critical"));
        // Now the extra module reads, against what was uploaded.
        let (status, _) = send(&pool, "POST", "/api/snmp-mibs", &admin, Some(json!({"files": [file("extra.txt", EXTRA_MIB)]}))).await;
        assert_eq!(status, StatusCode::CREATED);
        let (_, list) = send(&pool, "GET", "/api/snmp-mibs", &viewer, None).await;
        assert_eq!(list["mibs"].as_array().unwrap().len(), 2);

        let (_, found) = send(&pool, "GET", "/api/snmp-objects?q=raidstat", &viewer, None).await;
        let raid = found["objects"].as_array().unwrap().iter().find(|o| o["source"] == json!("mib")).unwrap().clone();
        assert_eq!(raid["oid"], json!("1.3.6.1.4.1.99999.3.1.1.3"));
        assert_eq!(raid["kind"], json!("column"));
        assert_eq!(raid["suggestion"]["table"], json!("1.3.6.1.4.1.99999.3.1.1"));
        assert_eq!(raid["suggestion"]["name_column"], json!("1.3.6.1.4.1.99999.3.1.1.2"), "{raid}");
        // An OID prefix finds it; wildcards in a search match themselves only.
        let mib_objects = |found: &serde_json::Value| found["objects"].as_array().unwrap().iter().filter(|o| o["source"] == json!("mib")).count();
        let (_, found) = send(&pool, "GET", "/api/snmp-objects?q=1.3.6.1.4.1.99999.3", &viewer, None).await;
        assert!(mib_objects(&found) > 0, "{found}");
        for wildcard in ["%25", "_", "1.3.6.1.4.1.9999_", "1%25"] {
            let (status, found) = send(&pool, "GET", &format!("/api/snmp-objects?q={wildcard}"), &viewer, None).await;
            assert_eq!(status, StatusCode::OK, "{found}");
            assert_eq!(mib_objects(&found), 0, "{wildcard}: {found}");
        }
        // The library answers too.
        let (_, found) = send(&pool, "GET", "/api/snmp-objects?q=sessions", &viewer, None).await;
        assert!(found.to_string().contains("1.3.6.1.4.1.12356.101.4.1.8.0"), "{found}");
        let (_, named) = send(&pool, "GET", "/api/snmp-objects?oids=1.3.6.1.4.1.99999.3.1.1.3.0,1.3.6.1.4.1.99999.7.0,1.3.6.1.2.1.1.5.0,1.9.9", &viewer, None).await;
        assert_eq!(named["names"]["1.3.6.1.4.1.99999.3.1.1.3.0"], json!("raidStatus.0"));
        assert_eq!(named["names"]["1.3.6.1.4.1.99999.7.0"], json!("fanSpeed.0"));
        assert_eq!(named["names"]["1.3.6.1.2.1.1.5.0"], json!("sysName.0"));
        assert!(named["names"].get("1.9.9").is_none());
        assert_eq!(send(&pool, "GET", "/api/snmp-objects", &viewer, None).await.0, StatusCode::BAD_REQUEST);

        // Uploading a module again replaces it.
        let (_, again) = send(&pool, "POST", "/api/snmp-mibs", &admin, Some(json!({"files": [file("nas2.txt", NAS_MIB)]}))).await;
        let (_, list) = send(&pool, "GET", "/api/snmp-mibs", &viewer, None).await;
        assert_eq!(list["mibs"].as_array().unwrap().len(), 2);
        let id = again["mibs"][0]["id"].as_str().unwrap();
        assert_eq!(send(&pool, "DELETE", &format!("/api/snmp-mibs/{id}"), &viewer, None).await.0, StatusCode::FORBIDDEN);
        assert_eq!(send(&pool, "DELETE", &format!("/api/snmp-mibs/{id}"), &admin, None).await.0, StatusCode::NO_CONTENT);
        let (_, named) = send(&pool, "GET", "/api/snmp-objects?oids=1.3.6.1.4.1.99999.3.1.1.3.0", &viewer, None).await;
        assert!(!named.to_string().contains("raidStatus"), "{named}");
        let actions: Vec<String> = sqlx::query_scalar("SELECT action FROM audit_log WHERE action LIKE 'snmp_mib.%' ORDER BY id").fetch_all(&pool).await.unwrap();
        assert_eq!(actions, ["snmp_mib.upload", "snmp_mib.upload", "snmp_mib.upload", "snmp_mib.delete"]);
    }
}
