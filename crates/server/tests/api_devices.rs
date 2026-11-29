//! Devices and probe checks through the API against a real PostgreSQL
//! (ADR-0148). Ignored without `DATABASE_URL`.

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

async fn site(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO sites (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn relay(pool: &PgPool, site: Uuid, peer: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO relays (peer_id, site_id, name) VALUES ($1, $2, $1) RETURNING id",
    )
    .bind(peer)
    .bind(site)
    .fetch_one(pool)
    .await
    .unwrap()
}

db_tests! {
    #[sqlx::test]
    async fn devices_are_added_with_a_ping_from_the_default_probe(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let lyon = site(&pool, "lyon").await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(paris)).await;
        let viewer = login(&pool, "viewer", Role::Viewer, GrantScope::Site(paris)).await;

        // Without a relay, the central server pings it.
        let (status, nas) = send(&pool, "POST", "/api/devices", &operator, Some(json!({"site_id": paris, "name": "NAS (backup)", "address": " 192.0.2.5 "}))).await;
        assert_eq!(status, StatusCode::CREATED, "{nas}");
        assert_eq!(nas["kind"], "device");
        assert_eq!(nas["status"], "device");
        assert_eq!(nas["state"], "ok");
        assert_eq!(nas["peer_id"], "nas-backup");
        assert_eq!(nas["hostname"], "NAS (backup)");
        assert_eq!(nas["address"], "192.0.2.5");
        assert_eq!(nas["os_family"], "device");
        assert_eq!(nas["package_updates"], false);
        assert_eq!(nas["awaiting_agent"], false);
        let id = nas["id"].as_str().unwrap().to_owned();
        let (_, rows) = send(&pool, "GET", &format!("/api/servers/{id}/sensor_configs"), &viewer, None).await;
        let ping = &rows["entries"][0];
        assert_eq!((ping["kind"].as_str(), ping["probe"].as_str(), ping["instance"].as_str()),
                   (Some("ping"), Some("central"), Some("central")));
        let (_, thresholds) = send(&pool, "GET", &format!("/api/servers/{id}/thresholds"), &viewer, None).await;
        assert_eq!(thresholds["entries"].as_array().unwrap().len(), 2, "{thresholds}");
        // What the device runs: its probe checks only, no built-in ones.
        let (_, effective) = send(&pool, "GET", &format!("/api/servers/{id}/sensors"), &viewer, None).await;
        let sensors = effective["sensors"].as_array().unwrap();
        assert_eq!(sensors.len(), 1, "{effective}");
        assert_eq!(sensors[0]["probe"], "central");
        assert!(SensorConfigStore::new(pool.clone()).load("nas-backup").await.unwrap().unwrap().sensors.is_empty());
        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        assert_eq!(sets["central"].checks[0].config.params["host"], "192.0.2.5");

        // With a relay on the site, it is the default.
        let relay_id = relay(&pool, paris, "relay-paris").await;
        let (_, probes) = send(&pool, "GET", &format!("/api/sites/{paris}/probes"), &viewer, None).await;
        assert_eq!(probes["probes"].as_array().unwrap().len(), 2, "{probes}");
        assert_eq!(probes["probes"][0]["default"], false);
        assert_eq!(probes["probes"][1]["relay_id"], json!(relay_id));
        assert_eq!(probes["probes"][1]["default"], true);
        assert_eq!(probes["probes"][1]["online"], false);
        let (status, switch) = send(&pool, "POST", "/api/devices", &operator, Some(json!({"site_id": paris, "name": "NAS backup", "address": "switch.lan"}))).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(switch["peer_id"], "nas-backup-2", "IDs stay unique");
        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        assert_eq!(sets["relay-paris"].checks[0].config.instance, "relay-paris");

        // Who may: a viewer reads, a relay of another site is refused, and
        // another site is not found.
        let body = json!({"site_id": paris, "name": "x", "address": "x"});
        assert_eq!(send(&pool, "POST", "/api/devices", &viewer, Some(body)).await.0, StatusCode::FORBIDDEN);
        let other = relay(&pool, lyon, "relay-lyon").await;
        let (status, error) = send(&pool, "POST", "/api/devices", &operator, Some(json!({"site_id": paris, "name": "x", "address": "x", "probe": other}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
        let (status, _) = send(&pool, "POST", "/api/devices", &operator, Some(json!({"site_id": lyon, "name": "x", "address": "x"}))).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        for bad in [json!({"site_id": paris, "name": "", "address": "x"}),
                    json!({"site_id": paris, "name": "x", "address": "http://x"})] {
            assert_eq!(send(&pool, "POST", "/api/devices", &operator, Some(bad)).await.0, StatusCode::BAD_REQUEST);
        }

        // Renaming and moving it.
        let (status, moved) = send(&pool, "PUT", &format!("/api/devices/{id}"), &operator, Some(json!({"address": "192.0.2.6"}))).await;
        assert_eq!(status, StatusCode::OK, "{moved}");
        assert_eq!((moved["address"].as_str(), moved["hostname"].as_str()), (Some("192.0.2.6"), Some("NAS (backup)")));
        let audit: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action LIKE 'device.%'")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(audit, 3);
    }

    #[sqlx::test]
    async fn probe_checks_run_where_they_can(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let relay_id = relay(&pool, paris, "relay-paris").await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(paris)).await;
        let server: Uuid = sqlx::query_scalar(
            "INSERT INTO servers (peer_id, site_id, hostname, os_family) VALUES ('web-01', $1, 'web-01', 'debian') RETURNING id",
        )
        .bind(paris)
        .fetch_one(&pool)
        .await
        .unwrap();
        let post = |body: Value| {
            let (pool, operator) = (pool.clone(), operator.clone());
            async move { send(&pool, "POST", &format!("/api/servers/{server}/sensor_configs"), &operator, Some(body)).await }
        };
        // An agent never pings nor checks UDP.
        let (status, error) = post(json!({"kind": "ping", "interval_ms": 60000, "params": {"host": "192.0.2.1"}})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error["error"].as_str().unwrap().contains("set `probe`"), "{error}");
        let (status, _) = post(json!({"kind": "port", "name": "dns", "interval_ms": 60000,
            "params": {"port": 53, "protocol": "udp", "host": "192.0.2.1"}})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        // From a probe, the host is named and the instance is the probe.
        let (status, _) = post(json!({"kind": "port", "name": "dns", "interval_ms": 60000,
            "params": {"port": 53, "protocol": "udp"}, "probe": "central"})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "no host");
        let (status, row) = post(json!({"kind": "port", "name": "dns", "interval_ms": 60000,
            "params": {"port": 53, "protocol": "udp", "host": "198.51.100.7"}, "probe": relay_id})).await;
        assert_eq!(status, StatusCode::CREATED, "{row}");
        assert_eq!((row["probe"].as_str(), row["instance"].as_str()), (Some("relay"), Some("relay-paris")));
        assert_eq!(row["probe_relay_id"], json!(relay_id));
        let (status, _) = post(json!({"kind": "ping", "interval_ms": 60000, "params": {"host": "198.51.100.7"},
            "probe": "central"})).await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, error) = post(json!({"kind": "cpu", "interval_ms": 60000, "probe": "central"})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
        // The agent's configuration leaves them out; the effective list
        // shows them after the agent's.
        let agent = SensorConfigStore::new(pool.clone()).load("web-01").await.unwrap().unwrap();
        assert_eq!(agent.sensors.len(), 5, "the built-in checks only");
        let (_, effective) = send(&pool, "GET", &format!("/api/servers/{server}/sensors"), &operator, None).await;
        let names: Vec<_> = effective["sensors"].as_array().unwrap().iter()
            .map(|s| (s["name"].as_str().unwrap().to_owned(), s["probe"].clone())).collect();
        assert_eq!(names.len(), 7, "{names:?}");
        assert_eq!(names[5], ("dns".to_string(), json!("relay")));
        assert_eq!(names[6], ("ping".to_string(), json!("central")));
        // A site's row runs on agents.
        let (status, error) = send(&pool, "POST", &format!("/api/sites/{paris}/sensor_configs"), &operator, Some(json!({"kind": "ping", "interval_ms": 60000, "params": {"host": "x"}, "probe": "central"}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error["error"].as_str().unwrap().contains("a server's own check"), "{error}");
        // Changing the probe of a row moves it.
        let id = row["id"].as_str().unwrap();
        let (status, moved) = send(&pool, "PUT", &format!("/api/sensor_configs/{id}"), &operator, Some(json!({"kind": "port", "name": "dns", "instance": "central", "interval_ms": 60000,
                        "params": {"port": 53, "protocol": "udp", "host": "198.51.100.7"}, "probe": "central"}))).await;
        assert_eq!(status, StatusCode::OK, "{moved}");
        assert_eq!(moved["probe"], "central");
        assert_eq!(moved["probe_relay_id"], Value::Null);
    }

    /// SNMP devices (ADR-0149): a template gives checks and thresholds,
    /// credentials are sealed and never come back, and probes get them.
    #[sqlx::test]
    async fn snmp_devices_from_a_template(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(paris)).await;
        let viewer = login(&pool, "viewer", Role::Viewer, GrantScope::Site(paris)).await;
        let (_, templates) = send(&pool, "GET", "/api/devices/templates", &viewer, None).await;
        let keys: Vec<_> = templates["templates"].as_array().unwrap().iter().map(|t| t["key"].as_str().unwrap().to_owned()).collect();
        assert_eq!(keys, ["switch", "router", "firewall", "printer", "ups", "nas", "generic"]);

        let body = json!({"site_id": paris, "name": "UPS room", "address": "192.0.2.30", "template": "ups",
                          "snmp": {"version": "v3", "user": "monitor", "auth_protocol": "sha256",
                                   "auth_password": "secret-auth-1", "priv_protocol": "aes128", "priv_password": "secret-priv-1"}});
        let (status, ups) = send(&pool, "POST", "/api/devices", &operator, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{ups}");
        assert!(!ups.to_string().contains("secret-"), "{ups}");
        let id = ups["id"].as_str().unwrap().to_owned();
        let (_, rows) = send(&pool, "GET", &format!("/api/servers/{id}/sensor_configs"), &viewer, None).await;
        let mut names: Vec<_> = rows["entries"].as_array().unwrap().iter()
            .map(|r| (r["name"].as_str().unwrap().to_owned(), r["params"]["what"].as_str().unwrap_or("").to_owned()))
            .collect();
        names.sort();
        assert_eq!(names, [("ping".into(), String::new()), ("snmp".into(), "system".into()), ("snmp_ups".into(), "ups".into())]);
        assert!(!rows.to_string().contains("secret-"));
        let (_, thresholds) = send(&pool, "GET", &format!("/api/servers/{id}/thresholds"), &viewer, None).await;
        let metrics: Vec<_> = thresholds["entries"].as_array().unwrap().iter().map(|t| t["metric"].as_str().unwrap().to_owned()).collect();
        assert!(metrics.contains(&"monitorflow_snmp_ups_on_battery".to_string()), "{metrics:?}");
        assert!(metrics.contains(&"monitorflow_snmp_up".to_string()));

        // What the API shows: never a secret.
        let (status, view) = send(&pool, "GET", &format!("/api/devices/{id}/snmp"), &viewer, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!((view["user"].as_str(), view["auth_password_set"].as_bool()), (Some("monitor"), Some(true)));
        assert!(!view.to_string().contains("secret-"), "{view}");
        let stored: String = sqlx::query_scalar("SELECT secret FROM snmp_credentials").fetch_one(&pool).await.unwrap();
        assert!(stored.starts_with("mfs1:") && !stored.contains("secret-"), "sealed");
        let audit: Vec<String> = sqlx::query_scalar("SELECT details::text FROM audit_log").fetch_all(&pool).await.unwrap();
        assert!(audit.iter().all(|d| !d.contains("secret-")), "{audit:?}");

        // What the probe gets: the opened credentials with each SNMP check.
        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        let snmp_check = sets["central"].checks.iter().find(|c| c.kind == "snmp").unwrap();
        assert_eq!(snmp_check.config.params["auth_password"], "secret-auth-1");
        assert_eq!(snmp_check.config.params["host"], "192.0.2.30");

        // A change of port keeps the passwords; a viewer cannot change.
        let (status, view) = send(&pool, "PUT", &format!("/api/devices/{id}/snmp"), &operator, Some(json!({"version": "v3", "user": "monitor", "port": 1161, "auth_protocol": "sha256", "priv_protocol": "aes128"}))).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!((view["port"].as_u64(), view["priv_password_set"].as_bool()), (Some(1161), Some(true)));
        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        let snmp_check = sets["central"].checks.iter().find(|c| c.kind == "snmp").unwrap();
        assert_eq!((snmp_check.config.params["port"].as_str(), snmp_check.config.params["priv_password"].as_str()), ("1161", "secret-priv-1"));
        assert_eq!(send(&pool, "PUT", &format!("/api/devices/{id}/snmp"), &viewer, Some(json!({"version": "v2c", "community": "x"}))).await.0, StatusCode::FORBIDDEN);

        // Rows never hold credentials, and SNMP is for devices.
        let (status, error) = send(&pool, "POST", &format!("/api/servers/{id}/sensor_configs"), &operator, Some(json!({"kind": "snmp", "name": "snmp_if", "interval_ms": 60000, "params": {"what": "interfaces", "community": "x"}}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error["error"].as_str().unwrap().contains("/snmp"), "{error}");
        let (status, _) = send(&pool, "POST", &format!("/api/servers/{id}/sensor_configs"), &operator, Some(json!({"kind": "snmp", "name": "snmp_if", "interval_ms": 60000, "params": {"what": "interfaces"}}))).await;
        assert_eq!(status, StatusCode::CREATED);
        // Nor a host of their own: the credentials go to the device only.
        for kind in ["snmp", "snmp_custom"] {
            let (status, error) = send(&pool, "POST", &format!("/api/servers/{id}/sensor_configs"), &operator, Some(json!({"kind": kind, "name": "snmp_elsewhere", "interval_ms": 60000,
                            "params": {"what": "interfaces", "oid1": "1.3.6.1.2.1.1.3.0", "host": "198.51.100.7"}}))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{kind}: {error}");
            assert!(error["error"].as_str().unwrap().contains("host"), "{error}");
        }
        // One stored before is sent to the device's address all the same.
        sqlx::query("UPDATE sensor_configs SET params = params || '{\"host\": \"198.51.100.7\"}' WHERE name = 'snmp_if'")
            .execute(&pool).await.unwrap();
        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        let snmp_if = sets["central"].checks.iter().find(|c| c.config.name == "snmp_if").unwrap();
        assert_eq!(snmp_if.config.params["host"], "192.0.2.30");
        for bad in [
            json!({"site_id": paris, "name": "x", "address": "192.0.2.31", "template": "toaster", "snmp": {"version": "v2c", "community": "c"}}),
            json!({"site_id": paris, "name": "x", "address": "192.0.2.31", "template": "ups"}),
            json!({"site_id": paris, "name": "x", "address": "192.0.2.31", "snmp": {"version": "v3", "user": "u", "auth_protocol": "sha", "auth_password": "short"}}),
        ] {
            assert_eq!(send(&pool, "POST", "/api/devices", &operator, Some(bad)).await.0, StatusCode::BAD_REQUEST);
        }
        assert_eq!(send(&pool, "DELETE", &format!("/api/devices/{id}/snmp"), &operator, None).await.0, StatusCode::NO_CONTENT);
        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        assert!(sets["central"].checks.iter().all(|c| c.kind != "snmp"), "no credentials, no SNMP checks");

        // Credentials go to the device's address: a new name keeps them, a
        // new address does not take them along.
        let (status, _) = send(&pool, "PUT", &format!("/api/devices/{id}/snmp"), &operator, Some(json!({"version": "v2c", "community": "secret-community"}))).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = send(&pool, "PUT", &format!("/api/devices/{id}"), &operator, Some(json!({"name": "UPS hall", "address": "192.0.2.30"}))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(send(&pool, "GET", &format!("/api/devices/{id}/snmp"), &viewer, None).await.0, StatusCode::OK);
        let (status, _) = send(&pool, "PUT", &format!("/api/devices/{id}"), &operator, Some(json!({"address": "198.51.100.66"}))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(send(&pool, "GET", &format!("/api/devices/{id}/snmp"), &viewer, None).await.0, StatusCode::NOT_FOUND);
        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        assert!(sets["central"].checks.iter().all(|c| !c.config.params.values().any(|v| v.contains("secret-"))));
        let details: String = sqlx::query_scalar("SELECT details::text FROM audit_log WHERE action = 'device.update' ORDER BY id DESC LIMIT 1")
            .fetch_one(&pool).await.unwrap();
        assert!(details.contains("\"credentials_removed\": [\"snmp\"]"), "{details}");
    }

    /// Custom SNMP checks (ADR-0157): SNMPv1 credentials, lookups built in
    /// or the customer's own, expanded for the probe.
    #[sqlx::test]
    async fn custom_snmp_checks_name_their_lookups(pool: PgPool) {
        monitorflow_server::secrets::install_for_tests();
        let paris = site(&pool, "paris").await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(paris)).await;
        let body = json!({"site_id": paris, "name": "Old UPS", "address": "192.0.2.40",
                          "snmp": {"version": "v1", "community": "secret-community"}});
        let (status, device) = send(&pool, "POST", "/api/devices", &operator, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{device}");
        let id = device["id"].as_str().unwrap().to_owned();
        let (_, view) = send(&pool, "GET", &format!("/api/devices/{id}/snmp"), &operator, None).await;
        assert_eq!((view["version"].as_str(), view["community_set"].as_bool()), (Some("v1"), Some(true)));
        let customer: Uuid = sqlx::query_scalar("SELECT customer_id FROM sites WHERE id = $1").bind(paris).fetch_one(&pool).await.unwrap();
        let other: Uuid = sqlx::query_scalar("INSERT INTO customers (name) VALUES ('Other') RETURNING id").fetch_one(&pool).await.unwrap();
        let definition = json!({"entries": [{"value": 1, "name": "Online", "state": "ok"}, {"value": 2, "name": "On battery", "state": "critical"}]});
        let lookup = |owner: Uuid| {
            let pool = pool.clone();
            let definition = definition.clone();
            async move {
                sqlx::query_scalar::<_, Uuid>("INSERT INTO snmp_lookups (customer_id, name, definition) VALUES ($1, 'Power', $2) RETURNING id")
                    .bind(owner).bind(definition).fetch_one(&pool).await.unwrap()
            }
        };
        let mine = lookup(customer).await;
        let theirs = lookup(other).await;
        let check = |lookup: String| json!({"kind": "snmp_custom", "name": "snmp_power", "interval_ms": 60000,
            "params": {"oid1": "1.3.6.1.4.1.318.1.1.1.4.1.1.0", "name1": "Output", "lookup1": lookup,
                       "oid2": "1.3.6.1.4.1.318.1.1.1.2.2.1.0", "name2": "Charge", "unit2": "%", "lookup2": ""}});
        let uri = format!("/api/servers/{id}/sensor_configs");
        let (status, error) = send(&pool, "POST", &uri, &operator, Some(check(theirs.to_string()))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "another customer's lookup");
        assert!(error["error"].as_str().unwrap().contains("no lookup"), "{error}");
        for (key, value) in [("community", "x"), ("lookup1_map", "{}"), ("oid11", "1.3.6.1")] {
            let mut bad = check(mine.to_string());
            bad["params"][key] = json!(value);
            assert_eq!(send(&pool, "POST", &uri, &operator, Some(bad)).await.0, StatusCode::BAD_REQUEST, "{key}");
        }
        let (status, row) = send(&pool, "POST", &uri, &operator, Some(check(mine.to_string()))).await;
        assert_eq!(status, StatusCode::CREATED, "{row}");
        let mut builtin = check("builtin:truth_value".into());
        builtin["name"] = json!("snmp_power2");
        assert_eq!(send(&pool, "POST", &uri, &operator, Some(builtin)).await.0, StatusCode::CREATED);
        // A server with an agent has no address: custom SNMP is for devices.
        let server: Uuid = sqlx::query_scalar("INSERT INTO servers (peer_id, hostname, site_id, os_family) VALUES ('web-1', 'web-1', $1, 'debian') RETURNING id")
            .bind(paris).fetch_one(&pool).await.unwrap();
        let mut on_server = check(mine.to_string());
        on_server["probe"] = json!("central");
        assert_eq!(send(&pool, "POST", &format!("/api/servers/{server}/sensor_configs"), &operator, Some(on_server)).await.0, StatusCode::BAD_REQUEST);

        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        let sent: Vec<_> = sets["central"].checks.iter().filter(|c| c.kind == "snmp_custom").collect();
        assert_eq!(sent.len(), 2);
        for c in &sent {
            assert_eq!(c.config.params["version"], "v1");
            assert_eq!(c.config.params["community"], "secret-community");
            let custom = monitorflow_snmp::custom::parse(&c.config.params).unwrap();
            assert!(custom.channels[0].lookup.is_some());
        }
        let power = sent.iter().find(|c| c.config.name == "snmp_power").unwrap();
        assert!(power.config.params["lookup1_map"].contains("On battery"));
        // A changed lookup reaches the probe at its next read.
        sqlx::query("UPDATE snmp_lookups SET definition = jsonb_set(definition, '{entries,1,name}', '\"Battery\"') WHERE id = $1")
            .bind(mine).execute(&pool).await.unwrap();
        let sets = ProbeStore::new(pool.clone()).load().await.unwrap();
        let power = sets["central"].checks.iter().find(|c| c.config.name == "snmp_power").unwrap();
        assert!(power.config.params["lookup1_map"].contains("Battery") && !power.config.params["lookup1_map"].contains("On battery"));
        let audit: Vec<String> = sqlx::query_scalar("SELECT details::text FROM audit_log").fetch_all(&pool).await.unwrap();
        assert!(audit.iter().all(|d| !d.contains("secret-")), "{audit:?}");
    }

    /// Detection from the central server against net-snmp, when
    /// `MF_SNMPD` names one (deploy/probe-test/run-e2e.sh starts it).
    #[sqlx::test]
    async fn detection_suggests_a_template(pool: PgPool) {
        let paris = site(&pool, "paris").await;
        let operator = login(&pool, "op", Role::Operator, GrantScope::Site(paris)).await;
        // Nothing listens on this port: no answer, said plainly.
        let closed = std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let (status, result) = send(&pool, "POST", "/api/devices/detect", &operator, Some(json!({"site_id": paris, "address": "127.0.0.1", "probe": "central",
                        "snmp": {"version": "v2c", "community": "c", "port": closed}}))).await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!((result["answers"].as_bool(), result["template"].clone()), (Some(false), Value::Null));
        assert!(result["error"].as_str().is_some(), "{result}");
        let Ok(addr) = std::env::var("MF_SNMPD") else { return };
        let (host, port) = addr.rsplit_once(':').unwrap();
        let (status, result) = send(&pool, "POST", "/api/devices/detect", &operator, Some(json!({"site_id": paris, "address": host, "probe": "central",
                        "snmp": {"version": "v2c", "community": "e2e-community", "port": port.parse::<u16>().unwrap()}}))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["answers"], true, "{result}");
        assert_eq!(result["name"], "nas-e2e");
        assert_eq!(result["template"], "nas");
    }
}
