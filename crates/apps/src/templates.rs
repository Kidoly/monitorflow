//! What each kind measures and the alerts that come with it (ADR-0183):
//! the template the server applies when a check is added with its
//! default alerts, and lists in its API.

use crate::{
    backup, borg, pbs, restic, BORG, DOCKER, JMX, KUBERNETES, MSSQL, MYSQL, PBS, POSTGRESQL,
    PROXMOX, REDIS, RESTIC, VEEAM, VEEAM_AGENT, WINDOWS_BACKUP,
};

/// One metric of a kind, by its suffix: the check's name, `_`, then this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metric {
    pub suffix: &'static str,
    /// `""`, `seconds`, `bytes`, `ratio` (0 to 1), `per_second`, `count`.
    pub unit: &'static str,
    /// One per instance: a database, a replica, a container.
    pub per: Option<&'static str>,
    pub description: &'static str,
}

/// A default alert on a metric, an ordinary threshold once added.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Alert {
    pub suffix: &'static str,
    /// `>`, `>=`, `<` or `<=`.
    pub comparison: &'static str,
    pub warning: Option<f64>,
    pub critical: Option<f64>,
    /// How long it must hold, in minutes; 0 alerts at once.
    pub minutes: i32,
    /// `value`, on what the metric says, or `nodata`, when it says
    /// nothing for `warning` seconds (ADR-0242).
    pub kind: &'static str,
}

impl Alert {
    /// An alert on the metric's value.
    pub const fn value(
        suffix: &'static str,
        comparison: &'static str,
        warning: Option<f64>,
        critical: Option<f64>,
        minutes: i32,
    ) -> Self {
        Self {
            suffix,
            comparison,
            warning,
            critical,
            minutes,
            kind: "value",
        }
    }

    /// A warning when the metric has said nothing for `after_s` seconds.
    pub const fn nodata(suffix: &'static str, after_s: f64) -> Self {
        Self {
            suffix,
            comparison: ">",
            warning: Some(after_s),
            critical: None,
            minutes: 0,
            kind: "nodata",
        }
    }
}

/// A parameter of a kind's checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Param {
    pub name: &'static str,
    /// What applies when it is absent; `None` when nothing does.
    pub default: Option<&'static str>,
    pub description: &'static str,
}

/// One kind's template.
#[derive(Debug, Clone, Copy)]
pub struct Template {
    pub kind: &'static str,
    pub title: &'static str,
    /// `agent_or_probe`, `agent` or `probe`.
    pub runs: &'static str,
    pub default_port: Option<u16>,
    pub params: &'static [Param],
    pub metrics: &'static [Metric],
    pub alerts: &'static [Alert],
    /// The suffix of the metric that stands for the check in a server's
    /// sensor list (ADR-0235): its value and last hour on the check's row,
    /// or, for a metric `per` container, node or database, one row each.
    pub primary: &'static str,
    /// Seconds between two runs and before one gives up, when the kind
    /// needs others than a check's defaults; backups change seldom and
    /// some tools answer slowly (ADR-0242).
    pub schedule: Option<(u32, u32)>,
}

impl Template {
    /// The metric `primary` names.
    pub fn primary_metric(&self) -> Option<&'static Metric> {
        self.metrics.iter().find(|m| m.suffix == self.primary)
    }
}

const fn m(
    suffix: &'static str,
    unit: &'static str,
    per: Option<&'static str>,
    description: &'static str,
) -> Metric {
    Metric {
        suffix,
        unit,
        per,
        description,
    }
}

const fn a(
    suffix: &'static str,
    comparison: &'static str,
    warning: Option<f64>,
    critical: Option<f64>,
    minutes: i32,
) -> Alert {
    Alert::value(suffix, comparison, warning, critical, minutes)
}

const fn p(name: &'static str, default: Option<&'static str>, description: &'static str) -> Param {
    Param {
        name,
        default,
        description,
    }
}

const HOST: Param = p(
    "host",
    Some("127.0.0.1"),
    "Address or name to connect to; from a probe, the device's address by default",
);
const USER: Param = p("user", Some("monitorflow"), "The account, read-only");
const PASSWORD: Param = p(
    "password",
    None,
    "Kept sealed by the server, never returned; absent from an update, the stored one is kept",
);
const TLS: Param = p(
    "tls",
    Some("prefer"),
    "`prefer` (encrypted when offered, certificate not verified), `verify` (certificate and name verified) or `off`",
);

const UP: Metric = m(
    "up",
    "",
    None,
    "1 when it answered and the login worked; 0 with labels `reason` and `error`",
);
const RESPONSE: Metric = m(
    "response_seconds",
    "seconds",
    None,
    "Time to connect, log in and read the first answer",
);
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

pub const POSTGRESQL_TEMPLATE: Template = Template {
    kind: POSTGRESQL,
    title: "PostgreSQL",
    runs: "agent_or_probe",
    default_port: Some(5432),
    params: &[
        HOST,
        p("port", Some("5432"), "Port"),
        USER,
        PASSWORD,
        p("database", Some("postgres"), "Database to connect to"),
        TLS,
        p(
            "slow_after",
            Some("30"),
            "Seconds after which a running query counts as slow",
        ),
    ],
    metrics: &[
        UP,
        RESPONSE,
        m(
            "connections",
            "count",
            None,
            "Client connections, the check's own included",
        ),
        m("connections_max", "count", None, "`max_connections`"),
        m(
            "connections_ratio",
            "ratio",
            None,
            "Connections against `max_connections`",
        ),
        m(
            "connections_active",
            "count",
            None,
            "Connections running a query",
        ),
        m(
            "connections_idle_in_transaction",
            "count",
            None,
            "Connections idle inside an open transaction",
        ),
        m(
            "slow_queries",
            "count",
            None,
            "Queries running for longer than `slow_after` seconds (30)",
        ),
        m(
            "longest_query_seconds",
            "seconds",
            None,
            "Age of the longest running query",
        ),
        m(
            "longest_transaction_seconds",
            "seconds",
            None,
            "Age of the oldest open transaction",
        ),
        m("locks_waiting", "count", None, "Locks waited for"),
        m(
            "deadlocks",
            "count",
            None,
            "Deadlocks since the last collection",
        ),
        m(
            "cache_hit_ratio",
            "ratio",
            None,
            "Blocks found in shared buffers since the last collection",
        ),
        m(
            "transactions_per_second",
            "per_second",
            None,
            "Commits and rollbacks per second",
        ),
        m(
            "database_size_bytes",
            "bytes",
            Some("database"),
            "Size of each database",
        ),
        m(
            "replicas",
            "count",
            None,
            "Replicas streaming from this primary",
        ),
        m(
            "replica_lag_bytes",
            "bytes",
            Some("replica"),
            "WAL a replica has not replayed yet",
        ),
        m(
            "replica_lag_seconds",
            "seconds",
            Some("replica"),
            "How late a replica replays",
        ),
        m(
            "wal_receiver_up",
            "",
            None,
            "On a replica: 1 while it streams from its primary",
        ),
        m(
            "replication_delay_seconds",
            "seconds",
            None,
            "On a replica: age of the last replayed transaction, 0 when caught up",
        ),
    ],
    alerts: &[
        a("up", "<", None, Some(1.0), 2),
        a("connections_ratio", ">", Some(0.8), Some(0.95), 5),
        a("longest_transaction_seconds", ">", Some(3600.0), None, 5),
        a("locks_waiting", ">", Some(10.0), None, 5),
        a("deadlocks", ">", Some(0.0), None, 0),
        a("cache_hit_ratio", "<", Some(0.9), None, 30),
        a("replica_lag_bytes", ">", Some(GIB), None, 10),
        a("wal_receiver_up", "<", None, Some(1.0), 5),
        a(
            "replication_delay_seconds",
            ">",
            Some(300.0),
            Some(1800.0),
            5,
        ),
    ],
    primary: "connections_ratio",
    schedule: None,
};

pub const MYSQL_TEMPLATE: Template = Template {
    kind: MYSQL,
    title: "MySQL and MariaDB",
    runs: "agent_or_probe",
    default_port: Some(3306),
    params: &[HOST, p("port", Some("3306"), "Port"), USER, PASSWORD, TLS],
    metrics: &[
        UP,
        RESPONSE,
        m("connections", "count", None, "`Threads_connected`"),
        m("connections_max", "count", None, "`max_connections`"),
        m(
            "connections_ratio",
            "ratio",
            None,
            "Connections against `max_connections`",
        ),
        m(
            "threads_running",
            "count",
            None,
            "`Threads_running`: queries running now",
        ),
        m(
            "queries_per_second",
            "per_second",
            None,
            "Statements sent by clients per second (`Questions`)",
        ),
        m(
            "slow_queries",
            "count",
            None,
            "Queries over `long_query_time` since the last collection",
        ),
        m(
            "aborted_connections",
            "count",
            None,
            "Failed connection attempts since the last collection",
        ),
        m(
            "buffer_pool_hit_ratio",
            "ratio",
            None,
            "InnoDB reads served from the buffer pool since the last collection",
        ),
        m(
            "lock_waits",
            "count",
            None,
            "InnoDB row locks waited for now",
        ),
        m(
            "database_size_bytes",
            "bytes",
            Some("schema"),
            "Data and indexes of each schema the account sees, every 10 minutes",
        ),
        m(
            "replica_io_running",
            "",
            None,
            "On a replica: 1 while its I/O thread runs",
        ),
        m(
            "replica_sql_running",
            "",
            None,
            "On a replica: 1 while its SQL thread runs",
        ),
        m(
            "replication_delay_seconds",
            "seconds",
            None,
            "On a replica: `Seconds_Behind_Source`",
        ),
    ],
    alerts: &[
        a("up", "<", None, Some(1.0), 2),
        a("connections_ratio", ">", Some(0.8), Some(0.95), 5),
        a("slow_queries", ">", Some(10.0), None, 5),
        a("buffer_pool_hit_ratio", "<", Some(0.95), None, 30),
        a("lock_waits", ">", Some(10.0), None, 5),
        a("replica_io_running", "<", None, Some(1.0), 2),
        a("replica_sql_running", "<", None, Some(1.0), 2),
        a(
            "replication_delay_seconds",
            ">",
            Some(300.0),
            Some(1800.0),
            5,
        ),
    ],
    primary: "connections_ratio",
    schedule: None,
};

pub const MSSQL_TEMPLATE: Template = Template {
    kind: MSSQL,
    title: "SQL Server",
    runs: "agent_or_probe",
    default_port: Some(1433),
    params: &[
        HOST,
        p(
            "port",
            Some("1433"),
            "Port; with `instance` and no port, the instance's port from SQL Server Browser (UDP 1434)",
        ),
        p(
            "instance",
            None,
            "A named instance, such as `SQLEXPRESS`: its port is asked from SQL Server Browser at each collection unless `port` is given",
        ),
        p(
            "auth",
            Some("sql"),
            "`sql` (a SQL Server login) or `windows` (a Windows account through SSPI, NTLM or Kerberos; on the server's Windows agent only, not from a probe)",
        ),
        p(
            "user",
            Some("monitorflow"),
            "A login with `VIEW SERVER STATE` only. With `auth` `windows`: empty for the account the agent runs as, or `DOMAIN\\name` or `name@domain` with its `password`",
        ),
        PASSWORD,
        p(
            "tls",
            Some("prefer"),
            "`prefer` (encrypted, certificate not verified), `verify` (certificate and name verified), `strict` (TDS 8.0: TLS before anything else, certificate and name verified; SQL Server 2022 or later) or `off` (the password then goes in clear)",
        ),
    ],
    metrics: &[
        UP,
        RESPONSE,
        m(
            "connections",
            "count",
            None,
            "User connections, the check's own included",
        ),
        m(
            "connections_max",
            "count",
            None,
            "`user connections`, 32767 when unlimited",
        ),
        m(
            "connections_ratio",
            "ratio",
            None,
            "Connections against `user connections`",
        ),
        m(
            "batch_requests_per_second",
            "per_second",
            None,
            "Batches of statements received per second",
        ),
        m(
            "page_life_expectancy_seconds",
            "seconds",
            None,
            "How long a page stays in the buffer pool",
        ),
        m(
            "buffer_cache_hit_ratio",
            "ratio",
            None,
            "Pages found in the buffer pool without reading the disk",
        ),
        m(
            "processes_blocked",
            "count",
            None,
            "Requests waiting for another one's lock",
        ),
        m(
            "longest_blocked_seconds",
            "seconds",
            None,
            "Longest wait of a blocked request, 0 when none is",
        ),
        m(
            "longest_query_seconds",
            "seconds",
            None,
            "Age of the longest running request",
        ),
        m(
            "lock_waits_per_second",
            "per_second",
            None,
            "Lock requests that had to wait, per second",
        ),
        m(
            "deadlocks",
            "count",
            None,
            "Deadlocks since the last collection",
        ),
        m(
            "database_size_bytes",
            "bytes",
            Some("database"),
            "Data files of each database",
        ),
        m(
            "log_size_bytes",
            "bytes",
            Some("database"),
            "Transaction log of each database",
        ),
        m(
            "log_used_ratio",
            "ratio",
            Some("database"),
            "Share of each database's log in use",
        ),
        m(
            "ag_replica_connected",
            "",
            Some("replica"),
            "Always On: 1 while the replica is connected; label `role`",
        ),
        m(
            "ag_replica_healthy",
            "",
            Some("replica"),
            "Always On: 1 while the replica's synchronization is healthy",
        ),
        m(
            "ag_log_send_queue_bytes",
            "bytes",
            Some("database"),
            "Always On: log a secondary has not received yet",
        ),
        m(
            "ag_redo_queue_bytes",
            "bytes",
            Some("database"),
            "Always On: log a secondary has not replayed yet",
        ),
        m(
            "ag_secondary_lag_seconds",
            "seconds",
            Some("database"),
            "Always On: how far a secondary is behind, from SQL Server 2016",
        ),
    ],
    alerts: &[
        a("up", "<", None, Some(1.0), 2),
        a("connections_ratio", ">", Some(0.8), Some(0.95), 5),
        a("page_life_expectancy_seconds", "<", Some(300.0), None, 15),
        a("buffer_cache_hit_ratio", "<", Some(0.95), None, 30),
        a("processes_blocked", ">", Some(0.0), None, 5),
        a("deadlocks", ">", Some(0.0), None, 0),
        a("log_used_ratio", ">", Some(0.8), Some(0.95), 5),
        a("ag_replica_connected", "<", None, Some(1.0), 2),
        a("ag_replica_healthy", "<", None, Some(1.0), 5),
        a("ag_log_send_queue_bytes", ">", Some(GIB), None, 10),
        a(
            "ag_secondary_lag_seconds",
            ">",
            Some(300.0),
            Some(1800.0),
            5,
        ),
    ],
    primary: "connections_ratio",
    schedule: None,
};

pub const REDIS_TEMPLATE: Template = Template {
    kind: REDIS,
    title: "Redis",
    runs: "agent_or_probe",
    default_port: Some(6379),
    params: &[
        HOST,
        p("port", Some("6379"), "Port"),
        p("user", None, "An ACL user; the default user without one"),
        PASSWORD,
        p(
            "tls",
            Some("off"),
            "`off`: encrypted Redis is not checked yet",
        ),
    ],
    metrics: &[
        UP,
        RESPONSE,
        m("clients", "count", None, "Connected clients"),
        m(
            "blocked_clients",
            "count",
            None,
            "Clients waiting on a blocking command",
        ),
        m(
            "rejected_connections",
            "count",
            None,
            "Connections refused for `maxclients` since the last collection",
        ),
        m("memory_used_bytes", "bytes", None, "`used_memory`"),
        m("memory_max_bytes", "bytes", None, "`maxmemory`, when set"),
        m(
            "memory_usage_ratio",
            "ratio",
            None,
            "Used memory against `maxmemory`, when set",
        ),
        m(
            "memory_fragmentation_ratio",
            "",
            None,
            "Memory the system gave against what Redis uses",
        ),
        m(
            "evicted_keys",
            "count",
            None,
            "Keys evicted for `maxmemory` since the last collection",
        ),
        m(
            "keyspace_hit_ratio",
            "ratio",
            None,
            "Lookups that found their key since the last collection",
        ),
        m("keys", "count", None, "Keys in every database"),
        m(
            "last_save_ok",
            "",
            None,
            "1 when the last snapshot (RDB) was written",
        ),
        m(
            "aof_write_ok",
            "",
            None,
            "With AOF: 1 when the last append-only file write worked",
        ),
        m("replicas", "count", None, "Connected replicas"),
        m(
            "replica_lag_bytes",
            "bytes",
            Some("replica"),
            "Replication stream a replica has not acknowledged",
        ),
        m(
            "primary_link_up",
            "",
            None,
            "On a replica: 1 while linked to its primary",
        ),
        m(
            "primary_last_io_seconds",
            "seconds",
            None,
            "On a replica: time since its primary last spoke",
        ),
    ],
    alerts: &[
        a("up", "<", None, Some(1.0), 2),
        a("memory_usage_ratio", ">", Some(0.8), Some(0.95), 5),
        a("evicted_keys", ">", Some(0.0), None, 15),
        a("rejected_connections", ">", Some(0.0), None, 0),
        a("last_save_ok", "<", None, Some(1.0), 0),
        a("aof_write_ok", "<", None, Some(1.0), 0),
        a("primary_link_up", "<", None, Some(1.0), 2),
    ],
    primary: "memory_used_bytes",
    schedule: None,
};

pub const JMX_TEMPLATE: Template = Template {
    kind: JMX,
    title: "Java (JMX)",
    runs: "agent_or_probe",
    default_port: Some(crate::jmx::DEFAULT_PORT),
    params: &[
        HOST,
        p("port", Some("8778"), "Port of the Jolokia agent"),
        p("path", Some("/jolokia/"), "Path Jolokia answers on"),
        p("user", None, "Jolokia's HTTP Basic user; none by default"),
        p(
            "password",
            None,
            "Kept sealed by the server, never returned; sent over HTTPS only, or to the loopback",
        ),
        p(
            "tls",
            Some("off"),
            "`off` (HTTP) or `verify` (HTTPS, certificate and name verified)",
        ),
        p(
            "groups",
            Some("tomcat,kafka"),
            "MBeans read besides the JVM's, where they exist: `tomcat`, `kafka`, or `none`",
        ),
    ],
    metrics: &[
        m(
            "up",
            "",
            None,
            "1 when Jolokia answered with the JVM's memory; 0 with labels `reason` and `error`",
        ),
        m(
            "response_seconds",
            "seconds",
            None,
            "Time Jolokia took to answer every read",
        ),
        m("heap_used_bytes", "bytes", None, "Heap in use"),
        m(
            "heap_committed_bytes",
            "bytes",
            None,
            "Heap the JVM holds from the system",
        ),
        m("heap_max_bytes", "bytes", None, "Largest heap (`-Xmx`)"),
        m(
            "heap_usage_ratio",
            "ratio",
            None,
            "Heap in use against its maximum",
        ),
        m(
            "non_heap_used_bytes",
            "bytes",
            None,
            "Metaspace, code cache and other memory outside the heap",
        ),
        m(
            "non_heap_committed_bytes",
            "bytes",
            None,
            "Non-heap memory the JVM holds from the system",
        ),
        m(
            "non_heap_max_bytes",
            "bytes",
            None,
            "Largest non-heap memory, when set",
        ),
        m(
            "non_heap_usage_ratio",
            "ratio",
            None,
            "Non-heap memory in use against its maximum, when set",
        ),
        m(
            "gc_collections",
            "count",
            Some("collector"),
            "Collections since the last collection",
        ),
        m(
            "gc_seconds",
            "seconds",
            Some("collector"),
            "Time spent collecting since the last collection",
        ),
        m(
            "gc_time_ratio",
            "ratio",
            None,
            "Share of time every collector spent collecting since the last collection",
        ),
        m("threads", "count", None, "Live threads"),
        m("threads_daemon", "count", None, "Live daemon threads"),
        m(
            "threads_peak",
            "count",
            None,
            "Most live threads since the JVM started",
        ),
        m(
            "threads_deadlocked",
            "count",
            None,
            "Threads deadlocked; absent when a Jolokia policy refuses `exec`",
        ),
        m(
            "process_cpu_ratio",
            "ratio",
            None,
            "Share of the machine's processor time the JVM uses",
        ),
        m(
            "file_descriptors_open",
            "count",
            None,
            "Open file descriptors (Unix)",
        ),
        m(
            "file_descriptors_ratio",
            "ratio",
            None,
            "Open file descriptors against the process's limit (Unix)",
        ),
        m(
            "uptime_seconds",
            "seconds",
            None,
            "Time since the JVM started",
        ),
        m(
            "tomcat_threads_busy",
            "count",
            Some("connector"),
            "Tomcat: threads serving a request",
        ),
        m(
            "tomcat_threads_max",
            "count",
            Some("connector"),
            "Tomcat: `maxThreads`",
        ),
        m(
            "tomcat_threads_ratio",
            "ratio",
            Some("connector"),
            "Tomcat: busy threads against `maxThreads`",
        ),
        m(
            "tomcat_requests_per_second",
            "per_second",
            Some("connector"),
            "Tomcat: requests per second",
        ),
        m(
            "tomcat_errors",
            "count",
            Some("connector"),
            "Tomcat: responses with an error status (400 or more) since the last collection",
        ),
        m(
            "tomcat_request_seconds",
            "seconds",
            Some("connector"),
            "Tomcat: average time per request since the last collection",
        ),
        m(
            "tomcat_sessions",
            "count",
            Some("context"),
            "Tomcat: active sessions of each web application",
        ),
        m(
            "kafka_under_replicated",
            "count",
            None,
            "Kafka: partitions led here with fewer in-sync replicas than replicas",
        ),
        m(
            "kafka_under_min_isr",
            "count",
            None,
            "Kafka: partitions led here under `min.insync.replicas`, refusing `acks=all` writes",
        ),
        m(
            "kafka_offline_partitions",
            "count",
            None,
            "Kafka, on the active controller: partitions without a leader",
        ),
        m(
            "kafka_active_controller",
            "",
            None,
            "Kafka: 1 on the broker that is the active controller",
        ),
        m(
            "kafka_partitions",
            "count",
            None,
            "Kafka: partitions on this broker",
        ),
        m(
            "kafka_isr_shrinks",
            "count",
            None,
            "Kafka: times a replica fell out of sync since the last collection",
        ),
        m(
            "kafka_messages_in_per_second",
            "per_second",
            None,
            "Kafka: messages received per second",
        ),
        m(
            "kafka_bytes_in_per_second",
            "per_second",
            None,
            "Kafka: bytes received from clients per second",
        ),
        m(
            "kafka_bytes_out_per_second",
            "per_second",
            None,
            "Kafka: bytes sent to clients per second",
        ),
        m(
            "kafka_handler_idle_ratio",
            "ratio",
            None,
            "Kafka: share of time request handler threads are idle, over a minute",
        ),
    ],
    alerts: &[
        a("up", "<", None, Some(1.0), 2),
        a("heap_usage_ratio", ">", Some(0.9), Some(0.95), 10),
        a("gc_time_ratio", ">", Some(0.1), Some(0.25), 10),
        a("threads_deadlocked", ">", None, Some(0.0), 0),
        a("file_descriptors_ratio", ">", Some(0.8), Some(0.95), 5),
        a("tomcat_threads_ratio", ">", Some(0.9), None, 5),
        a("kafka_under_replicated", ">", Some(0.0), None, 5),
        a("kafka_under_min_isr", ">", None, Some(0.0), 2),
        a("kafka_offline_partitions", ">", None, Some(0.0), 2),
        a("kafka_handler_idle_ratio", "<", Some(0.2), None, 10),
    ],
    primary: "heap_usage_ratio",
    schedule: None,
};

pub const DOCKER_TEMPLATE: Template = Template {
    kind: DOCKER,
    title: "Docker containers",
    runs: "agent",
    default_port: None,
    params: &[
        p(
            "engine",
            Some("docker"),
            "`docker` (/var/run/docker.sock) or `podman` (/run/podman/podman.sock)",
        ),
        p(
            "containers",
            None,
            "A regular expression the container names must match; all by default",
        ),
        p(
            "stats",
            Some("true"),
            "`false` skips processor and memory, one request per container",
        ),
    ],
    metrics: &[
        m(
            "up",
            "",
            None,
            "1 when the engine answered; 0 with labels `reason` and `error`",
        ),
        m(
            "response_seconds",
            "seconds",
            None,
            "Time the engine took to answer",
        ),
        m(
            "containers_running",
            "count",
            None,
            "Watched containers that run",
        ),
        m(
            "containers_stopped",
            "count",
            None,
            "Watched containers that do not run, restarting ones included",
        ),
        m(
            "containers_image_outdated",
            "count",
            None,
            "Watched containers whose image is out of date",
        ),
        m(
            "container_running",
            "",
            Some("container"),
            "1 when it runs; 0 when stopped, restarting or paused; labels `image` and `state`",
        ),
        m(
            "container_restart_count",
            "count",
            Some("container"),
            "Restarts since it was created",
        ),
        m(
            "container_restarts",
            "count",
            Some("container"),
            "Restarts since the last collection",
        ),
        m(
            "container_health",
            "",
            Some("container"),
            "Its health check: 0 healthy, 1 starting, 2 unhealthy",
        ),
        m(
            "container_image_outdated",
            "",
            Some("container"),
            "1 when its image tag names another image on this machine now (pulled or built since it was created): made again, it would run that one; label `image`. The registry is not asked",
        ),
        m(
            "container_cpu_ratio",
            "ratio",
            Some("container"),
            "Share of the machine's processor time",
        ),
        m(
            "container_memory_bytes",
            "bytes",
            Some("container"),
            "Memory used, without the page cache",
        ),
        m(
            "container_memory_ratio",
            "ratio",
            Some("container"),
            "Memory used against its limit",
        ),
    ],
    alerts: &[
        a("up", "<", None, Some(1.0), 2),
        a("container_running", "<", None, Some(1.0), 2),
        a("container_restarts", ">", Some(0.0), None, 0),
        a("container_health", ">=", None, Some(2.0), 2),
        a("container_memory_ratio", ">", Some(0.9), None, 5),
        a("container_image_outdated", ">", Some(0.0), None, 60),
    ],
    primary: "container_running",
    schedule: None,
};

pub const KUBERNETES_TEMPLATE: Template = Template {
    kind: KUBERNETES,
    title: "Kubernetes cluster",
    runs: "probe",
    default_port: Some(crate::kubernetes::DEFAULT_PORT),
    params: &[
        p(
            "host",
            None,
            "Address or name of the API server; the device's address by default",
        ),
        p("port", Some("6443"), "Port of the API server"),
        p(
            "token",
            None,
            "A read-only service account's token, kept sealed with the CA, never returned; absent from an update, both stored ones are kept",
        ),
        p(
            "ca_certificate",
            None,
            "The cluster's CA in PEM, or the `certificate-authority-data` of a kubeconfig; the machine's roots without it. Sealed with the token: give both again to change either",
        ),
        p(
            "namespaces",
            None,
            "A regular expression the namespaces must match; all by default",
        ),
    ],
    metrics: &[
        m(
            "up",
            "",
            None,
            "1 when the API answered and took the token, label `version`; 0 with labels `reason` and `error`",
        ),
        m(
            "response_seconds",
            "seconds",
            None,
            "Time to read the version and the nodes",
        ),
        m("nodes", "count", None, "Nodes of the cluster"),
        m("nodes_not_ready", "count", None, "Nodes not ready"),
        m(
            "node_ready",
            "",
            Some("node"),
            "1 when ready; labels `roles` and `kubelet_version`",
        ),
        m(
            "node_memory_pressure",
            "",
            Some("node"),
            "1 while the node is short of memory",
        ),
        m(
            "node_disk_pressure",
            "",
            Some("node"),
            "1 while the node is short of disk space",
        ),
        m(
            "node_pid_pressure",
            "",
            Some("node"),
            "1 while the node is short of process IDs",
        ),
        m(
            "node_network_unavailable",
            "",
            Some("node"),
            "1 while the node's network is not set up",
        ),
        m(
            "node_unschedulable",
            "",
            Some("node"),
            "1 when cordoned: no new pod goes there",
        ),
        m("pods", "count", None, "Pods of the watched namespaces"),
        m(
            "pods_not_running",
            "count",
            None,
            "Pods pending, failed, unknown or running but not ready",
        ),
        m(
            "namespace_pods",
            "count",
            Some("namespace"),
            "Pods of the namespace",
        ),
        m(
            "namespace_pods_not_running",
            "count",
            Some("namespace"),
            "Pods that do not run or are not ready, named in label `pods` with why",
        ),
        m(
            "namespace_pod_restarts",
            "count",
            Some("namespace"),
            "Container restarts since the last collection",
        ),
        m(
            "workload_replicas_desired",
            "count",
            Some("workload"),
            "Replicas a deployment, stateful set or daemon set wants; label `workload`",
        ),
        m(
            "workload_replicas_ready",
            "count",
            Some("workload"),
            "Its replicas ready",
        ),
        m(
            "workload_ready_ratio",
            "ratio",
            Some("workload"),
            "Ready replicas against those wanted; absent when scaled to zero",
        ),
        m(
            "workloads_short",
            "count",
            None,
            "Workloads with fewer ready replicas than wanted",
        ),
        m(
            "claims_pending",
            "count",
            None,
            "Persistent volume claims waiting for a volume",
        ),
        m(
            "namespace_claims_pending",
            "count",
            Some("namespace"),
            "Claims waiting for a volume, named in label `claims`",
        ),
        m(
            "namespace_claims_lost",
            "count",
            Some("namespace"),
            "Claims whose volume is gone, named in label `claims`",
        ),
        m(
            "node_info",
            "",
            Some("node"),
            "Always 1; labels describe the node for the inventory: `key` (its UID), `uuid` (its SMBIOS UUID), `hostname`, `addresses`, `roles`, `kubelet_version`, `os_image`, `kernel`, `runtime`, `architecture`",
        ),
        m(
            "node_cpu_cores",
            "",
            Some("node"),
            "Processor cores pods may use (allocatable)",
        ),
        m(
            "node_memory_bytes",
            "bytes",
            Some("node"),
            "Memory pods may use (allocatable)",
        ),
        m(
            "node_pods_capacity",
            "count",
            Some("node"),
            "Pods the node takes at most",
        ),
        m(
            "node_pods",
            "count",
            Some("node"),
            "Pods on the node that have not finished",
        ),
        m(
            "node_cpu_usage_cores",
            "",
            Some("node"),
            "Processor cores in use, from metrics-server",
        ),
        m(
            "node_cpu_usage_ratio",
            "ratio",
            Some("node"),
            "Processor in use against what pods may use, from metrics-server",
        ),
        m(
            "node_memory_usage_bytes",
            "bytes",
            Some("node"),
            "Memory in use (working set), from metrics-server",
        ),
        m(
            "node_memory_usage_ratio",
            "ratio",
            Some("node"),
            "Memory in use against what pods may use, from metrics-server",
        ),
        m(
            "namespace_info",
            "",
            Some("namespace"),
            "Always 1; labels `key` (its UID) and `phase` (`Active`, `Terminating`) when namespaces can be listed",
        ),
        m(
            "namespace_cpu_usage_cores",
            "",
            Some("namespace"),
            "Processor cores its pods use, from metrics-server",
        ),
        m(
            "namespace_memory_usage_bytes",
            "bytes",
            Some("namespace"),
            "Memory its pods use, from metrics-server",
        ),
        m(
            "namespace_jobs_failed",
            "count",
            Some("namespace"),
            "Jobs that failed, named in label `jobs`: a job of no cron job, or a cron job's latest run",
        ),
        m("jobs_failed", "count", None, "Jobs that failed in the watched namespaces"),
        m(
            "job_info",
            "",
            Some("job"),
            "Always 1, for each failed job (`namespace/name`); labels `key`, `namespace`, `cron_job`, `reason`, `message`, `failed_at`",
        ),
        m(
            "workload_info",
            "",
            Some("workload"),
            "Always 1; labels `key` (its UID), `namespace`, `workload` and `name`",
        ),
        m(
            "workload_cpu_usage_cores",
            "",
            Some("workload"),
            "Processor cores its pods use, from metrics-server",
        ),
        m(
            "workload_memory_usage_bytes",
            "bytes",
            Some("workload"),
            "Memory its pods use, from metrics-server",
        ),
    ],
    alerts: &[
        a("up", "<", None, Some(1.0), 2),
        a("node_ready", "<", None, Some(1.0), 5),
        a("node_memory_pressure", ">=", Some(1.0), None, 5),
        a("node_disk_pressure", ">=", Some(1.0), None, 5),
        a("node_pid_pressure", ">=", Some(1.0), None, 5),
        a("node_network_unavailable", ">=", None, Some(1.0), 5),
        a("namespace_pods_not_running", ">", Some(0.0), None, 10),
        a("namespace_pod_restarts", ">", Some(0.0), None, 0),
        a("workload_ready_ratio", "<", Some(1.0), Some(0.5), 10),
        a("namespace_claims_pending", ">", Some(0.0), None, 10),
        a("namespace_claims_lost", ">", None, Some(0.0), 0),
        a("namespace_jobs_failed", ">", Some(0.0), None, 0),
        a("node_memory_usage_ratio", ">", Some(0.9), None, 10),
    ],
    primary: "node_ready",
    schedule: None,
};

pub const RESTIC_TEMPLATE: Template = Template {
    kind: RESTIC,
    title: "restic",
    runs: "agent",
    default_port: None,
    params: &[
        p(
            restic::REPOSITORY_PARAM,
            None,
            "Where the repository is: a local path, `sftp:`, `rest:`, `s3:`, `b2:` or `azure:`, as restic writes it",
        ),
        p(
            "password",
            None,
            "The repository's password, best a key of its own; kept sealed by the server, never returned",
        ),
        p(
            restic::STORAGE_USER_PARAM,
            None,
            "For `rest:`, `s3:`, `b2:` and `azure:`, the storage's account or key ID, read-only",
        ),
        p(
            restic::STORAGE_KEY_PARAM,
            None,
            "Its secret key, sealed with the password; absent from an update, the stored one is kept",
        ),
        p(
            restic::GROUP_BY_PARAM,
            Some(restic::DEFAULT_GROUP_BY),
            "What makes a job: snapshots of the same `host,paths` by default, as `restic snapshots --group-by` takes it",
        ),
    ],
    metrics: &backup::METRICS,
    alerts: &backup::ALERTS,
    primary: backup::PRIMARY,
    schedule: Some((backup::INTERVAL_S, backup::TIMEOUT_S)),
};

pub const BORG_TEMPLATE: Template = Template {
    kind: BORG,
    title: "borg",
    runs: "agent",
    default_port: None,
    params: &[
        p(
            borg::REPOSITORY_PARAM,
            None,
            "Where the repository is: a local path, `ssh://user@host:port/path` or `user@host:path`",
        ),
        p(
            "password",
            None,
            "The repository's passphrase, empty for an unencrypted one; kept sealed by the server, never returned",
        ),
        p(
            borg::GLOB_PARAM,
            None,
            "The archives that make the job, as `borg list --glob-archives` takes them (`web-1-*`); every archive when empty",
        ),
    ],
    metrics: &backup::METRICS,
    alerts: &backup::ALERTS,
    primary: backup::PRIMARY,
    schedule: Some((backup::INTERVAL_S, backup::TIMEOUT_S)),
};

pub const PBS_TEMPLATE: Template = Template {
    kind: PBS,
    title: "Proxmox Backup Server",
    runs: "probe",
    default_port: Some(pbs::DEFAULT_PORT),
    params: &[
        p(
            "host",
            None,
            "The server's address; the device's own when empty",
        ),
        p("port", Some("8007"), "Its API's port"),
        p(
            pbs::TOKEN_ID_PARAM,
            Some(pbs::DEFAULT_TOKEN_ID),
            "The API token's full ID, with the Audit role on `/` and RemoteAudit on `/remote`",
        ),
        p(
            pbs::TOKEN_PARAM,
            None,
            "The token's secret; kept sealed by the server, never returned",
        ),
        p(
            pbs::FINGERPRINT_PARAM,
            None,
            "The SHA-256 fingerprint of its certificate, when the machine's roots do not trust it (the default self-signed one)",
        ),
    ],
    metrics: &backup::METRICS,
    alerts: &backup::ALERTS,
    primary: backup::PRIMARY,
    schedule: Some((backup::INTERVAL_S, backup::TIMEOUT_S)),
};

pub const WINDOWS_BACKUP_TEMPLATE: Template = Template {
    kind: WINDOWS_BACKUP,
    title: "Windows Server Backup",
    runs: "agent",
    default_port: None,
    params: &[],
    metrics: &backup::METRICS,
    alerts: &backup::ALERTS,
    primary: backup::PRIMARY,
    schedule: Some((backup::INTERVAL_S, backup::TIMEOUT_S)),
};

pub const VEEAM_TEMPLATE: Template = Template {
    kind: VEEAM,
    title: "Veeam Backup & Replication",
    runs: "agent_or_probe",
    default_port: Some(crate::veeam::DEFAULT_PORT),
    params: &[
        HOST,
        p("port", Some("9419"), "Its REST API's port"),
        p(
            "user",
            None,
            "An account with the Backup Viewer role, as `DOMAIN\\name` or a local `name`",
        ),
        p(
            "password",
            None,
            "Its password; kept sealed by the server, never returned",
        ),
        p(
            crate::veeam::FINGERPRINT_PARAM,
            None,
            "The SHA-256 fingerprint of its certificate, when the machine's roots do not trust it (the default self-signed one)",
        ),
    ],
    metrics: &backup::METRICS,
    alerts: &backup::ALERTS,
    primary: backup::PRIMARY,
    schedule: Some((backup::INTERVAL_S, backup::TIMEOUT_S)),
};

pub const VEEAM_AGENT_TEMPLATE: Template = Template {
    kind: VEEAM_AGENT,
    title: "Veeam Agent for Linux",
    runs: "agent",
    default_port: None,
    params: &[],
    metrics: &backup::METRICS,
    alerts: &backup::ALERTS,
    primary: backup::PRIMARY,
    schedule: Some((backup::INTERVAL_S, backup::TIMEOUT_S)),
};

pub const PROXMOX_TEMPLATE: Template = Template {
    kind: PROXMOX,
    title: "Proxmox VE",
    runs: "agent_or_probe",
    default_port: Some(crate::proxmox::DEFAULT_PORT),
    params: &[
        HOST,
        p("port", Some("8006"), "Port of the API"),
        p(
            "token_id",
            Some(crate::proxmox::DEFAULT_TOKEN_ID),
            "The API token's full ID, `user@realm!tokenid`; the token needs the `PVEAuditor` role on `/`, as its user does",
        ),
        p(
            "token",
            None,
            "The token's secret, kept sealed by the server, never returned; absent from an update, the stored one is kept",
        ),
        p(
            "fingerprint",
            None,
            "The SHA-256 fingerprint of the API's certificate, to trust it when the machine's roots and the name do not: Proxmox's own certificate is signed by the cluster's CA",
        ),
    ],
    metrics: &[
        m(
            "up",
            "",
            None,
            "1 when the API answered and took the token, labels `version`, `cluster` and `unread` (what could not be read); 0 with labels `reason` and `error`",
        ),
        m(
            "response_seconds",
            "seconds",
            None,
            "Time to read the version",
        ),
        m(
            "quorate",
            "",
            None,
            "1 while the cluster has quorum; absent for a node alone",
        ),
        m("nodes", "count", None, "Nodes of the cluster"),
        m("nodes_online", "count", None, "Nodes the cluster sees online"),
        m("node_online", "", Some("node"), "1 while the node is online"),
        m(
            "node_cpu_usage_ratio",
            "ratio",
            Some("node"),
            "Processor use of the node",
        ),
        m(
            "node_memory_used_bytes",
            "bytes",
            Some("node"),
            "Memory the node uses",
        ),
        m(
            "node_memory_total_bytes",
            "bytes",
            Some("node"),
            "Memory of the node",
        ),
        m(
            "node_memory_usage_ratio",
            "ratio",
            Some("node"),
            "Memory used against the node's memory",
        ),
        m(
            "storage_active",
            "",
            Some("storage"),
            "1 when the storage is available; per `node/storage`, or by its name alone when shared, then 0 when a node cannot reach it, named in label `unreachable_from`; labels `type` and `shared`",
        ),
        m(
            "storage_used_bytes",
            "bytes",
            Some("storage"),
            "Space used on the storage",
        ),
        m(
            "storage_total_bytes",
            "bytes",
            Some("storage"),
            "Size of the storage",
        ),
        m(
            "storage_usage_ratio",
            "ratio",
            Some("storage"),
            "Space used against the storage's size",
        ),
        m(
            "ha_resources",
            "count",
            None,
            "Resources managed by high availability",
        ),
        m(
            "ha_resources_error",
            "count",
            None,
            "High availability resources in the `error` state, which a person must clear, named in label `resources`",
        ),
        m(
            "guests",
            "count",
            None,
            "Virtual machines and containers, templates left out",
        ),
        m(
            "guests_running",
            "count",
            None,
            "Virtual machines and containers that run",
        ),
        m(
            "guests_onboot_stopped",
            "count",
            None,
            "VMs and containers set to start at boot that are stopped, on online nodes, named in label `guests` (`100 (web-01)`)",
        ),
    ],
    alerts: &[
        a("up", "<", None, Some(1.0), 2),
        a("quorate", "<", None, Some(1.0), 2),
        a("node_online", "<", None, Some(1.0), 5),
        a("node_memory_usage_ratio", ">", Some(0.9), Some(0.95), 10),
        a("storage_usage_ratio", ">", Some(0.85), Some(0.95), 5),
        a("ha_resources_error", ">", None, Some(0.0), 0),
        a("guests_onboot_stopped", ">", Some(0.0), None, 10),
    ],
    // One row per node under the check, as for Kubernetes (ADR-0235).
    primary: "node_online",
    schedule: None,
};

/// Every template, in the order they are offered.
pub const TEMPLATES: [Template; 14] = [
    POSTGRESQL_TEMPLATE,
    MYSQL_TEMPLATE,
    MSSQL_TEMPLATE,
    REDIS_TEMPLATE,
    JMX_TEMPLATE,
    DOCKER_TEMPLATE,
    KUBERNETES_TEMPLATE,
    PROXMOX_TEMPLATE,
    RESTIC_TEMPLATE,
    BORG_TEMPLATE,
    PBS_TEMPLATE,
    WINDOWS_BACKUP_TEMPLATE,
    VEEAM_TEMPLATE,
    VEEAM_AGENT_TEMPLATE,
];

/// The template of `kind`.
pub fn of(kind: &str) -> Option<&'static Template> {
    TEMPLATES.iter().find(|t| t.kind == kind)
}

/// The full name of a metric of check `name`, as stored and alerted on.
pub fn metric_name(check: &str, suffix: &str) -> String {
    format!("monitorflow_{check}_{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alerts_name_metrics_of_their_template() {
        for t in TEMPLATES {
            assert!(crate::is_kind(t.kind));
            for alert in t.alerts {
                assert!(
                    t.metrics.iter().any(|m| m.suffix == alert.suffix),
                    "{} {}",
                    t.kind,
                    alert.suffix
                );
                assert!(alert.warning.is_some() || alert.critical.is_some());
                assert!(matches!(alert.comparison, ">" | ">=" | "<" | "<="));
                match alert.kind {
                    "value" => {}
                    // As the thresholds table takes it: a delay, nothing else.
                    "nodata" => assert_eq!(
                        (alert.comparison, alert.critical, alert.minutes),
                        (">", None, 0)
                    ),
                    other => panic!("{} {other}", t.kind),
                }
            }
            // An imported check's name of up to 32 bytes, `_` and the
            // suffix fit the 64 of a sensor's name.
            for metric in t.metrics {
                assert!(metric.suffix.len() <= 31, "{} {}", t.kind, metric.suffix);
            }
            let mut names: Vec<_> = t.metrics.iter().map(|m| m.suffix).collect();
            names.sort_unstable();
            names.dedup();
            assert_eq!(names.len(), t.metrics.len(), "{}", t.kind);
        }
        assert_eq!(metric_name("postgresql", "up"), "monitorflow_postgresql_up");
    }

    #[test]
    fn each_template_names_its_primary_metric() {
        for t in TEMPLATES {
            assert!(t.primary_metric().is_some(), "{} {}", t.kind, t.primary);
        }
        let docker = of("docker").and_then(Template::primary_metric).unwrap();
        assert_eq!(
            (docker.suffix, docker.per),
            ("container_running", Some("container"))
        );
        let kubernetes = of("kubernetes").and_then(Template::primary_metric).unwrap();
        assert_eq!(kubernetes.per, Some("node"));
        let proxmox = of("proxmox").and_then(Template::primary_metric).unwrap();
        assert_eq!((proxmox.suffix, proxmox.per), ("node_online", Some("node")));
        assert_eq!(
            of("postgresql")
                .and_then(Template::primary_metric)
                .unwrap()
                .per,
            None
        );
        assert!(of("redis").is_some() && of("cpu").is_none());
        let restic = of("restic").unwrap();
        assert_eq!(restic.primary_metric().map(|m| m.per), Some(Some("job")));
        assert_eq!(restic.schedule, Some((600, 120)));
        assert_eq!(of("borg").unwrap().schedule, Some((600, 120)));
        assert_eq!(
            of("pbs").map(|t| (t.runs, t.default_port)),
            Some(("probe", Some(8007)))
        );
        let windows = of("windows_backup").unwrap();
        assert_eq!((windows.runs, windows.params.len()), ("agent", 0));
        assert_eq!(windows.schedule, Some((600, 120)));
        let veeam = of("veeam").unwrap();
        assert_eq!(
            (veeam.runs, veeam.default_port, veeam.schedule),
            ("agent_or_probe", Some(9419), Some((600, 120)))
        );
        let agent = of("veeam_agent").unwrap();
        assert_eq!(
            (agent.runs, agent.params.len(), agent.schedule),
            ("agent", 0, Some((600, 120)))
        );
        assert_eq!(of("postgresql").unwrap().schedule, None);
        assert_eq!(of("mssql").map(|t| t.default_port), Some(Some(1433)));
    }
}
