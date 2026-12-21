//! Checks against real servers, run when their addresses are given
//! (ADR-0183); skipped otherwise, as CI has none. `scripts/apps-test.sh`
//! starts PostgreSQL, MySQL, MariaDB, SQL Server and Redis in containers
//! with the read-only accounts the guides describe, Tomcat and Kafka with
//! the Jolokia agent, and runs these.
//!
//! `MF_APPS_TEST_POSTGRESQL`, `MF_APPS_TEST_MYSQL`, `MF_APPS_TEST_MARIADB`,
//! `MF_APPS_TEST_MSSQL`, `MF_APPS_TEST_REDIS`, `MF_APPS_TEST_TOMCAT` and
//! `MF_APPS_TEST_KAFKA` (their Jolokia agents) are `host:port`; the account is `monitorflow`
//! with the password in `MF_APPS_TEST_PASSWORD`. `MF_APPS_TEST_DOCKER=1`
//! reads the local engine, and `MF_APPS_TEST_DOCKER_FIXTURES=1` checks the
//! containers the script makes for it. `MF_APPS_TEST_MSSQL_STRICT` is a SQL Server
//! 2025 whose certificate the CA in `SSL_CERT_FILE` signed, for strict
//! encryption. `MF_APPS_TEST_PBS` is a Proxmox Backup Server's `host:port`,
//! read with the token `monitorflow@pbs!monitorflow` whose secret is in
//! `MF_APPS_TEST_PBS_TOKEN`, its certificate pinned by
//! `MF_APPS_TEST_PBS_FINGERPRINT`.

use std::collections::BTreeMap;
use std::time::Duration;

use monitorflow_apps::{build, Place};
use monitorflow_sensors::Sample;

fn target(var: &str) -> Option<(String, String)> {
    let value = std::env::var(var).ok().filter(|v| !v.is_empty())?;
    let (host, port) = value.rsplit_once(':')?;
    Some((host.to_owned(), port.to_owned()))
}

fn params(host: &str, port: &str, password: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("host".to_owned(), host.to_owned()),
        ("port".to_owned(), port.to_owned()),
        ("user".to_owned(), "monitorflow".to_owned()),
        ("password".to_owned(), password.to_owned()),
    ])
}

async fn collect(kind: &str, params: &BTreeMap<String, String>) -> Vec<Sample> {
    let sensor = build(kind, params, Place::Relay).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    sensor.collect(deadline).await.unwrap()
}

fn find<'a>(samples: &'a [Sample], metric: &str) -> Option<&'a Sample> {
    samples.iter().find(|s| s.sensor == metric)
}

/// Collects twice, so changes have a value, and checks `wanted` are there
/// with `up` at 1; then a wrong password gives `up` 0 for `login`.
async fn check(kind: &str, var: &str, wanted: &[&str]) {
    let Some((host, port)) = target(var) else {
        eprintln!("{var} not set: skipped");
        return;
    };
    let password = std::env::var("MF_APPS_TEST_PASSWORD").unwrap_or_default();
    let good = params(&host, &port, &password);
    let sensor = build(kind, &good, Place::Relay).unwrap();
    let deadline = || tokio::time::Instant::now() + Duration::from_secs(10);
    let _ = sensor.collect(deadline()).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let samples = sensor.collect(deadline()).await.unwrap();
    let up = find(&samples, "up").expect("up");
    assert_eq!(up.value, 1.0, "{kind}: {up:?}");
    assert!(!up.labels["version"].is_empty());
    for metric in wanted {
        assert!(
            find(&samples, metric).is_some(),
            "{kind}: no {metric} in {samples:#?}"
        );
    }
    for sample in &samples {
        assert!(sample.value.is_finite(), "{sample:?}");
        assert!(!format!("{sample:?}").contains(&password) || password.len() < 3);
    }

    // Not a literal: any value but the real password is refused.
    let wrong = params(&host, &port, &format!("{password}-wrong"));
    let samples = collect(kind, &wrong).await;
    let up = find(&samples, "up").unwrap();
    assert_eq!(up.value, 0.0);
    assert_eq!(up.labels["reason"], "login", "{kind}: {up:?}");
}

#[tokio::test]
async fn postgresql() {
    check(
        "postgresql",
        "MF_APPS_TEST_POSTGRESQL",
        &[
            "response_seconds",
            "connections",
            "connections_ratio",
            "slow_queries",
            "locks_waiting",
            "deadlocks",
            "transactions_per_second",
            "database_size_bytes",
            "replicas",
        ],
    )
    .await;
}

#[tokio::test]
async fn mysql() {
    let wanted = [
        "connections",
        "connections_ratio",
        "threads_running",
        "queries_per_second",
        "slow_queries",
        "buffer_pool_hit_ratio",
        "lock_waits",
    ];
    check("mysql", "MF_APPS_TEST_MYSQL", &wanted).await;
}

#[tokio::test]
async fn mariadb() {
    let wanted = [
        "connections",
        "connections_ratio",
        "queries_per_second",
        "lock_waits",
    ];
    check("mysql", "MF_APPS_TEST_MARIADB", &wanted).await;
    if let Some((host, port)) = target("MF_APPS_TEST_MARIADB") {
        let password = std::env::var("MF_APPS_TEST_PASSWORD").unwrap_or_default();
        let samples = collect("mysql", &params(&host, &port, &password)).await;
        assert_eq!(find(&samples, "up").unwrap().labels["flavor"], "mariadb");
    }
}

#[tokio::test]
async fn redis() {
    check(
        "redis",
        "MF_APPS_TEST_REDIS",
        &[
            "clients",
            "memory_used_bytes",
            "keys",
            "evicted_keys",
            "last_save_ok",
            "replicas",
        ],
    )
    .await;
}

#[tokio::test]
async fn jmx_tomcat() {
    check(
        "jmx",
        "MF_APPS_TEST_TOMCAT",
        &[
            "heap_used_bytes",
            "heap_usage_ratio",
            "non_heap_used_bytes",
            "gc_collections",
            "gc_time_ratio",
            "threads",
            "threads_deadlocked",
            "file_descriptors_ratio",
            "uptime_seconds",
            "tomcat_threads_ratio",
            "tomcat_requests_per_second",
            "tomcat_errors",
        ],
    )
    .await;
}

#[tokio::test]
async fn jmx_kafka() {
    check(
        "jmx",
        "MF_APPS_TEST_KAFKA",
        &[
            "heap_used_bytes",
            "gc_collections",
            "threads",
            "kafka_under_replicated",
            "kafka_under_min_isr",
            "kafka_partitions",
            "kafka_active_controller",
            "kafka_offline_partitions",
            "kafka_messages_in_per_second",
            "kafka_handler_idle_ratio",
        ],
    )
    .await;
    // Tomcat's MBeans are not there, and nothing says otherwise.
    if let Some((host, port)) = target("MF_APPS_TEST_KAFKA") {
        let password = std::env::var("MF_APPS_TEST_PASSWORD").unwrap_or_default();
        let samples = collect("jmx", &params(&host, &port, &password)).await;
        assert!(find(&samples, "tomcat_threads_ratio").is_none());
        assert!(find(&samples, "kafka_partitions").unwrap().value >= 2.0);
    }
}

#[tokio::test]
async fn docker() {
    if std::env::var("MF_APPS_TEST_DOCKER").as_deref() != Ok("1") {
        eprintln!("MF_APPS_TEST_DOCKER not set: skipped");
        return;
    }
    let sensor = build("docker", &BTreeMap::new(), Place::Agent(None)).unwrap();
    let deadline = || tokio::time::Instant::now() + Duration::from_secs(30);
    let _ = sensor.collect(deadline()).await.unwrap();
    let samples = sensor.collect(deadline()).await.unwrap();
    let up = find(&samples, "up").unwrap();
    assert_eq!(up.value, 1.0, "{up:?}");
    assert!(find(&samples, "containers_running").unwrap().value >= 1.0);
    let running = find(&samples, "container_running").unwrap();
    assert!(!running.instance.is_empty());
    assert!(find(&samples, "container_memory_bytes").is_some());
    assert!(find(&samples, "container_cpu_ratio").is_some());
    assert!(find(&samples, "containers_image_outdated").is_some());
    if std::env::var("MF_APPS_TEST_DOCKER_FIXTURES").as_deref() != Ok("1") {
        return;
    }
    // The containers `scripts/apps-test.sh` makes: one whose tag moved on
    // since it was made, and one restarting in a loop (ADR-0234).
    let of = |metric: &str, instance: &str| {
        samples
            .iter()
            .find(|s| s.sensor == metric && s.instance == instance)
            .map(|s| s.value)
    };
    assert_eq!(
        of("container_image_outdated", "mf-apps-outdated"),
        Some(1.0),
        "{samples:?}"
    );
    assert_eq!(of("container_running", "mf-apps-outdated"), Some(1.0));
    assert_eq!(of("container_image_outdated", "mf-apps-redis"), Some(0.0));
    assert_eq!(of("container_running", "mf-apps-restarting"), Some(0.0));
    assert!(find(&samples, "containers_stopped").unwrap().value >= 1.0);
}

/// SQL Server, encrypted by default with the certificate it made itself,
/// then without encryption; its Always On metrics come from the one
/// replica availability group `scripts/apps-test.sh` creates; a login
/// without `VIEW SERVER STATE` is a `permission` failure.
#[tokio::test]
async fn mssql() {
    let wanted = [
        "connections",
        "connections_ratio",
        "batch_requests_per_second",
        "page_life_expectancy_seconds",
        "buffer_cache_hit_ratio",
        "processes_blocked",
        "longest_blocked_seconds",
        "lock_waits_per_second",
        "deadlocks",
        "database_size_bytes",
        "log_size_bytes",
        "log_used_ratio",
        "ag_replica_connected",
        "ag_replica_healthy",
    ];
    check("mssql", "MF_APPS_TEST_MSSQL", &wanted).await;
    let Some((host, port)) = target("MF_APPS_TEST_MSSQL") else {
        return;
    };
    let password = std::env::var("MF_APPS_TEST_PASSWORD").unwrap_or_default();
    let mut plain = params(&host, &port, &password);
    plain.insert("tls".into(), "off".into());
    let samples = collect("mssql", &plain).await;
    assert_eq!(find(&samples, "up").unwrap().value, 1.0, "{samples:#?}");
    let shop = samples
        .iter()
        .find(|s| s.sensor == "database_size_bytes" && s.instance == "shop")
        .expect("the shop database");
    assert!(shop.value > 0.0);
    let replica = find(&samples, "ag_replica_healthy").unwrap();
    assert!(replica.instance.starts_with("mf_ag/"), "{replica:?}");
    assert_eq!(replica.labels["role"], "primary");
    // Verified encryption refuses the certificate SQL Server made itself.
    let mut verify = params(&host, &port, &password);
    verify.insert("tls".into(), "verify".into());
    let up = collect("mssql", &verify).await;
    assert_eq!(find(&up, "up").unwrap().labels["reason"], "tls", "{up:?}");

    let mut bare = params(&host, &port, &password);
    bare.insert("user".into(), "mf_bare".into());
    let up = collect("mssql", &bare).await;
    assert_eq!(
        find(&up, "up").unwrap().labels["reason"],
        "permission",
        "{up:?}"
    );
}

/// TDS 8.0's strict encryption against SQL Server 2025, its certificate
/// verified against the test's CA; the 2022 server's own certificate is
/// refused for it.
#[tokio::test]
async fn mssql_strict() {
    let Some((host, port)) = target("MF_APPS_TEST_MSSQL_STRICT") else {
        eprintln!("MF_APPS_TEST_MSSQL_STRICT not set: skipped");
        return;
    };
    let password = std::env::var("MF_APPS_TEST_PASSWORD").unwrap_or_default();
    let mut strict = params(&host, &port, &password);
    strict.insert("tls".into(), "strict".into());
    let samples = collect("mssql", &strict).await;
    let up = find(&samples, "up").unwrap();
    assert_eq!(up.value, 1.0, "{samples:#?}");
    assert!(up.labels["version"].starts_with("17."), "{up:?}");
    assert!(find(&samples, "page_life_expectancy_seconds").is_some());
    let mut wrong = strict.clone();
    wrong.insert("password".into(), format!("{password}-wrong"));
    let up = collect("mssql", &wrong).await;
    assert_eq!(find(&up, "up").unwrap().labels["reason"], "login", "{up:?}");
    // The same server by address: the certificate is for `localhost`.
    let mut by_address = strict.clone();
    by_address.insert("host".into(), "127.0.0.1".into());
    let up = collect("mssql", &by_address).await;
    assert_eq!(find(&up, "up").unwrap().labels["reason"], "tls", "{up:?}");

    let Some((host, port)) = target("MF_APPS_TEST_MSSQL") else {
        return;
    };
    let mut self_signed = params(&host, &port, &password);
    self_signed.insert("tls".into(), "strict".into());
    let up = collect("mssql", &self_signed).await;
    assert_eq!(find(&up, "up").unwrap().labels["reason"], "tls", "{up:?}");
}

/// A named instance: the test plays SQL Server Browser on UDP 1434 of
/// 127.0.0.1, giving the 2022 server's port, then stops answering.
#[tokio::test]
async fn mssql_named_instance() {
    let Some((host, port)) = target("MF_APPS_TEST_MSSQL") else {
        eprintln!("MF_APPS_TEST_MSSQL not set: skipped");
        return;
    };
    let browser = tokio::net::UdpSocket::bind("127.0.0.1:1434")
        .await
        .expect("UDP 1434 of 127.0.0.1 is free for the test's SQL Server Browser");
    let served = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = served.clone();
    let answer = format!(
        "ServerName;MF-TEST;InstanceName;MFTEST;IsClustered;No;Version;16.0.4000.0;tcp;{port};;"
    );
    let browsing = tokio::spawn(async move {
        let mut buf = [0u8; 64];
        loop {
            let (n, from) = browser.recv_from(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], b"\x04MFTEST\x00");
            let mut out = vec![0x05];
            out.extend_from_slice(&u16::try_from(answer.len()).unwrap().to_le_bytes());
            out.extend_from_slice(answer.as_bytes());
            browser.send_to(&out, from).await.unwrap();
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    });
    let password = std::env::var("MF_APPS_TEST_PASSWORD").unwrap_or_default();
    let mut named = params(&host, &port, &password);
    named.remove("port");
    named.insert("instance".into(), "MFTEST".into());
    let samples = collect("mssql", &named).await;
    assert_eq!(find(&samples, "up").unwrap().value, 1.0, "{samples:#?}");
    assert_eq!(served.load(std::sync::atomic::Ordering::SeqCst), 1);
    // No Browser: `connect`, saying so.
    browsing.abort();
    let _ = browsing.await;
    let up = collect("mssql", &named).await;
    let up = find(&up, "up").unwrap();
    assert_eq!(up.labels["reason"], "connect", "{up:?}");
    assert!(up.labels["error"].contains("Browser"), "{up:?}");
}

/// A real cluster (`scripts/kubernetes-test.sh` starts k3s):
/// `MF_APPS_TEST_KUBERNETES` is `host:port` of its API,
/// `MF_APPS_TEST_KUBERNETES_TOKEN` the token of the guide's read-only
/// service account and `MF_APPS_TEST_KUBERNETES_CA` the file of the
/// cluster's CA. The script runs k3s without a pod network, so its node
/// is not ready and its pods pending, and leaves a deployment short of
/// replicas and a claim of a storage class that does not exist. With
/// `MF_APPS_TEST_KUBERNETES_FULL=1` (`--full`, as CI runs it) the cluster
/// has its pod network and metrics-server, and a job that failed: the
/// node is then ready and the inventory has resource use.
#[tokio::test]
async fn kubernetes() {
    let Some((host, port)) = target("MF_APPS_TEST_KUBERNETES") else {
        eprintln!("MF_APPS_TEST_KUBERNETES not set: skipped");
        return;
    };
    let token = std::env::var("MF_APPS_TEST_KUBERNETES_TOKEN").unwrap();
    let ca = std::fs::read_to_string(std::env::var("MF_APPS_TEST_KUBERNETES_CA").unwrap()).unwrap();
    let params = |token: &str, ca: &str| {
        BTreeMap::from([
            ("host".to_owned(), host.clone()),
            ("port".to_owned(), port.clone()),
            ("token".to_owned(), token.to_owned()),
            ("ca_certificate".to_owned(), ca.to_owned()),
        ])
    };
    let good = params(&token, &ca);
    let sensor = build("kubernetes", &good, Place::Relay).unwrap();
    let deadline = || tokio::time::Instant::now() + Duration::from_secs(20);
    let _ = sensor.collect(deadline()).await.unwrap();
    let samples = sensor.collect(deadline()).await.unwrap();
    let up = find(&samples, "up").expect("up");
    assert_eq!(up.value, 1.0, "{samples:#?}");
    assert!(up.labels["version"].starts_with("v1."), "{up:?}");
    let value = |metric: &str, instance: &str| {
        samples
            .iter()
            .find(|s| s.sensor == metric && s.instance == instance)
            .map(|s| s.value)
    };
    assert_eq!(value("nodes", ""), Some(1.0));
    let node = find(&samples, "node_ready").unwrap();
    assert!(node.labels["roles"].contains("control-plane"), "{node:?}");
    assert_eq!(value("nodes_not_ready", ""), Some(1.0 - node.value));
    let broken = samples
        .iter()
        .find(|s| s.sensor == "namespace_pods_not_running" && s.instance == "mf-test")
        .unwrap_or_else(|| panic!("{samples:#?}"));
    assert!(broken.value >= 1.0, "{broken:?}");
    assert!(broken.labels["pods"].contains("broken-"), "{broken:?}");
    assert_eq!(
        value("workload_replicas_desired", "mf-test/deployment/broken"),
        Some(1.0)
    );
    assert_eq!(
        value("workload_ready_ratio", "mf-test/deployment/broken"),
        Some(0.0)
    );
    assert_eq!(value("namespace_claims_pending", "mf-test"), Some(1.0));
    assert!(value("namespace_pod_restarts", "kube-system").is_some());

    // The inventory (ADR-0156): the node with what matches it to a
    // server, the namespaces listed, the workloads.
    let full = std::env::var("MF_APPS_TEST_KUBERNETES_FULL").is_ok_and(|v| v == "1");
    let info = samples
        .iter()
        .find(|s| s.sensor == "node_info")
        .unwrap_or_else(|| panic!("{samples:#?}"));
    assert_eq!(info.labels["virt"], "node");
    assert!(!info.labels["key"].is_empty(), "{info:?}");
    assert!(info.labels.contains_key("hostname"), "{info:?}");
    assert!(info.labels["addresses"].contains('.'), "{info:?}");
    assert!(value("node_cpu_cores", &node.instance).unwrap() > 0.0);
    assert!(value("node_memory_bytes", &node.instance).unwrap() > 0.0);
    let ns = samples
        .iter()
        .find(|s| s.sensor == "namespace_info" && s.instance == "mf-test")
        .unwrap_or_else(|| panic!("{samples:#?}"));
    assert_eq!(ns.labels["phase"], "Active");
    assert!(samples
        .iter()
        .any(|s| s.sensor == "workload_info" && s.instance == "mf-test/deployment/broken"));
    let unread = up.labels.get("unread").cloned().unwrap_or_default();
    assert!(
        !unread.contains("jobs") && !unread.contains("namespaces"),
        "{unread}"
    );
    if full {
        assert_eq!(node.value, 1.0, "{node:?}");
        assert!(unread.is_empty(), "{unread}");
        let used = value("node_cpu_usage_ratio", &node.instance).unwrap();
        assert!(used > 0.0 && used <= 1.0, "{used}");
        assert!(value("namespace_memory_usage_bytes", "kube-system").unwrap() > 0.0);
        assert_eq!(value("namespace_jobs_failed", "mf-test"), Some(1.0));
        let job = samples
            .iter()
            .find(|s| s.sensor == "job_info" && s.instance == "mf-test/fails")
            .unwrap_or_else(|| panic!("{samples:#?}"));
        assert_eq!(job.labels["reason"], "BackoffLimitExceeded", "{job:?}");
    } else {
        assert_eq!(unread, "metrics-server (not installed)");
        assert_eq!(value("namespace_jobs_failed", "mf-test"), Some(0.0));
    }
    for sample in &samples {
        assert!(!format!("{sample:?}").contains(&token));
    }

    // A wrong token is a login failure; no CA, a certificate failure.
    let wrong = build("kubernetes", &params("not-the-token", &ca), Place::Relay).unwrap();
    let up = wrong.collect(deadline()).await.unwrap();
    assert_eq!(find(&up, "up").unwrap().labels["reason"], "login", "{up:?}");
    let untrusted = build("kubernetes", &params(&token, ""), Place::Relay).unwrap();
    let up = untrusted.collect(deadline()).await.unwrap();
    assert_eq!(find(&up, "up").unwrap().labels["reason"], "tls", "{up:?}");
}

#[tokio::test]
async fn a_proxmox_backup_server_lists_its_jobs() {
    let Some((host, port)) = target("MF_APPS_TEST_PBS") else {
        return;
    };
    let params = BTreeMap::from([
        ("host".to_owned(), host),
        ("port".to_owned(), port),
        (
            "token".to_owned(),
            std::env::var("MF_APPS_TEST_PBS_TOKEN").unwrap_or_default(),
        ),
        (
            "fingerprint".to_owned(),
            std::env::var("MF_APPS_TEST_PBS_FINGERPRINT").unwrap_or_default(),
        ),
    ]);
    let sensor = build(monitorflow_apps::PBS, &params, Place::Relay).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let samples = sensor.collect(deadline).await.unwrap();
    let value = |name: &str| samples.iter().find(|s| s.sensor == name).map(|s| s.value);
    assert_eq!(value("up"), Some(1.0), "{samples:?}");
    assert!(value("jobs").unwrap_or_default() >= 1.0, "{samples:?}");
}
