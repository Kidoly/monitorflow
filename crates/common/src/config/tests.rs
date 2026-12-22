use super::*;

const AGENT_MIN: &str = r#"upstream_url = "https://relay:7443""#;
const SERVER_MIN: &str = r#"database_url = "postgres://mf:hunter2@db:5432/mf""#;

fn path() -> &'static Path {
    Path::new("/etc/monitorflow/test.toml")
}

fn env(pairs: &[(&str, &str)]) -> Env {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn parse<T: LoadConfig>(text: &str) -> Result<T, ConfigError> {
    parse_with_env(text, path(), &Env::new())
}

fn err<T: LoadConfig + fmt::Debug>(text: &str, vars: &[(&str, &str)]) -> String {
    parse_with_env::<T>(text, path(), &env(vars))
        .unwrap_err()
        .to_string()
}

fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../deploy/config")
        .join(name)
}

#[test]
fn example_files_parse() {
    let env = Env::new();
    let agent: AgentConfig = load_with_env(&example("agent.example.toml"), &env).unwrap();
    assert_eq!(agent.upstream_url, "https://relay.example.com:7443");
    let relay: RelayConfig = load_with_env(&example("relay.example.toml"), &env).unwrap();
    assert_eq!(relay.upstream_url, "https://monitorflow.example.com:7443");
    assert_eq!(relay.mirror, RelayMirrorConfig::default());
    let server: ServerConfig = load_with_env(&example("server.example.toml"), &env).unwrap();
    assert!(server.database_url.expose().starts_with("postgres://"));
}

#[test]
fn defaults_apply() {
    let agent: AgentConfig = parse(AGENT_MIN).unwrap();
    assert_eq!(agent.data_dir, Path::new("/var/lib/monitorflow/agent"));
    assert_eq!(agent.heartbeat_interval, 30);
    assert_eq!(agent.enrollment_token, None);
    assert_eq!(agent.log, LogConfig::default());
    assert_eq!(agent.log.level, LogLevel::Info);
    assert_eq!(agent.log.format, LogFormat::Text);
    let tls = agent.tls_paths();
    assert_eq!(
        tls.ca_cert,
        Path::new("/var/lib/monitorflow/agent/tls/ca.pem")
    );
    assert_eq!(
        tls.cert,
        Path::new("/var/lib/monitorflow/agent/tls/cert.pem")
    );
    assert_eq!(tls.key, Path::new("/var/lib/monitorflow/agent/tls/key.pem"));
    assert_eq!(agent.enroll_url(), "https://relay:7445");

    let relay: RelayConfig = parse(AGENT_MIN).unwrap();
    assert_eq!(relay.listen_addr, "0.0.0.0:7443".parse().unwrap());
    assert_eq!(relay.data_dir, Path::new("/var/lib/monitorflow/relay"));
    assert_eq!(relay.heartbeat_interval, 30);
    assert_eq!(relay.enroll_url(), "https://relay:7445");
    assert_eq!(
        relay.tls_paths().cert,
        Path::new("/var/lib/monitorflow/relay/tls/cert.pem")
    );

    let server: ServerConfig = parse(SERVER_MIN).unwrap();
    assert_eq!(server.grpc_listen_addr.port(), 7443);
    assert_eq!(server.api_listen_addr, "127.0.0.1:7444".parse().unwrap());
    assert!(server.api_cookie_secure);
    assert_eq!(server.api_session_lifetime, None);
    assert_eq!(server.api_session_idle_timeout, None);
    assert_eq!(server.enroll_listen_addr, "0.0.0.0:7445".parse().unwrap());
    assert_eq!(server.victoriametrics_url, "http://localhost:8428");
    assert_eq!(server.data_dir, Path::new("/var/lib/monitorflow/server"));
    assert_eq!(server.heartbeat_timeout, 3 * agent.heartbeat_interval);
}

#[test]
fn server_names_default_and_override() {
    let server: ServerConfig = parse(SERVER_MIN).unwrap();
    assert_eq!(server.server_names, ["localhost", "127.0.0.1"]);
    let vars = env(&[("MONITORFLOW_SERVER_NAMES", "mf.example.com, 10.0.0.5")]);
    let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &vars).unwrap();
    assert_eq!(server.server_names, ["mf.example.com", "10.0.0.5"]);
    let vars = env(&[("MONITORFLOW_SERVER_NAMES", "mf.example.com,,")]);
    let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &vars).unwrap();
    assert_eq!(server.server_names, ["mf.example.com"]);
    let msg = err::<ServerConfig>(SERVER_MIN, &[("MONITORFLOW_SERVER_NAMES", " , ")]);
    assert!(msg.contains("server_names"), "{msg}");
    let text = format!("server_names = []\n{SERVER_MIN}");
    let err = parse::<ServerConfig>(&text).unwrap_err().to_string();
    assert!(err.contains("server_names"), "{err}");
}

#[test]
fn enroll_listen_addr_has_an_env_override() {
    let vars = env(&[("MONITORFLOW_ENROLL_LISTEN_ADDR", "127.0.0.1:9445")]);
    let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &vars).unwrap();
    assert_eq!(server.enroll_listen_addr, "127.0.0.1:9445".parse().unwrap());
}

#[test]
fn env_beats_file() {
    let text = format!("{AGENT_MIN}\nheartbeat_interval = 10\n[log]\nlevel = \"warn\"\n");
    let vars = env(&[
        ("MONITORFLOW_HEARTBEAT_INTERVAL", "5"),
        ("MONITORFLOW_LOG_LEVEL", "debug"),
        ("MONITORFLOW_ENROLLMENT_TOKEN", "tok"),
        ("MONITORFLOW_TLS_CERT", "/tmp/cert.pem"),
    ]);
    let agent: AgentConfig = parse_with_env(&text, path(), &vars).unwrap();
    assert_eq!(agent.heartbeat_interval, 5);
    assert_eq!(agent.log.level, LogLevel::Debug);
    assert_eq!(agent.enrollment_token, Some(Secret::new("tok")));
    assert_eq!(agent.tls_paths().cert, Path::new("/tmp/cert.pem"));
    assert_eq!(
        agent.tls_paths().key,
        Path::new("/var/lib/monitorflow/agent/tls/key.pem")
    );
}

#[test]
fn agent_enroll_url_is_derived_or_validated() {
    let agent: AgentConfig = parse(r#"upstream_url = "https://[::1]:9000/""#).unwrap();
    assert_eq!(agent.enroll_url(), "https://[::1]:7445");
    let text = format!("{AGENT_MIN}\nenroll_url = \"https://central:8445\"");
    let agent: AgentConfig = parse(&text).unwrap();
    assert_eq!(agent.enroll_url(), "https://central:8445");
    let msg = err::<AgentConfig>(AGENT_MIN, &[("MONITORFLOW_ENROLL_URL", "http://central")]);
    assert!(
        msg.contains("key `enroll_url`") && msg.contains("https"),
        "{msg}"
    );
}

#[test]
fn agent_tls_paths_follow_data_dir() {
    let text = format!("{AGENT_MIN}\ndata_dir = \"/srv/mf\"\n[tls]\nca_cert = \"/etc/ca.pem\"");
    let tls = parse::<AgentConfig>(&text).unwrap().tls_paths();
    assert_eq!(tls.ca_cert, Path::new("/etc/ca.pem"));
    assert_eq!(tls.cert, Path::new("/srv/mf/tls/cert.pem"));
}

#[test]
fn agent_sensor_limits_default_and_validate() {
    let agent: AgentConfig = parse(AGENT_MIN).unwrap();
    assert_eq!(
        agent.sensors.script_dir,
        Path::new("/etc/monitorflow/scripts.d")
    );
    let text = format!("{AGENT_MIN}\n[sensors]\nscript_dir = \"/opt/checks\"\n");
    let agent: AgentConfig = parse(&text).unwrap();
    assert_eq!(agent.sensors.script_dir, Path::new("/opt/checks"));
    let vars = [("MONITORFLOW_SENSORS_SCRIPT_DIR", "/srv/checks")];
    let agent: AgentConfig = parse_with_env(AGENT_MIN, path(), &env(&vars)).unwrap();
    assert_eq!(agent.sensors.script_dir, Path::new("/srv/checks"));
    let msg = err::<AgentConfig>(AGENT_MIN, &[("MONITORFLOW_SENSORS_SCRIPT_DIR", "checks")]);
    assert!(
        msg.contains("sensors.script_dir") && msg.contains("absolute"),
        "{msg}"
    );
    assert_eq!(agent.sensors.log_dirs, [Path::new("/var/log")]);
    assert_eq!(agent.sensors.script_args, ScriptArgs::None);
    let text = format!("{AGENT_MIN}\n[sensors]\nscript_args = \"any\"\n");
    assert_eq!(
        parse::<AgentConfig>(&text).unwrap().sensors.script_args,
        ScriptArgs::Any
    );
    let text = format!("{AGENT_MIN}\n[sensors]\nscript_args = \"some\"\n");
    assert!(parse::<AgentConfig>(&text).is_err());
    let vars = [("MONITORFLOW_SENSORS_SCRIPT_ARGS", "ANY")];
    let any: AgentConfig = parse_with_env(AGENT_MIN, path(), &env(&vars)).unwrap();
    assert_eq!(any.sensors.script_args, ScriptArgs::Any);
    let msg = err::<AgentConfig>(AGENT_MIN, &[("MONITORFLOW_SENSORS_SCRIPT_ARGS", "all")]);
    assert!(msg.contains("expected none or any"), "{msg}");
    let text = format!("{AGENT_MIN}\n[sensors]\nlog_dirs = [\"/var/log/app\", \"/srv/logs\"]\n");
    let agent: AgentConfig = parse(&text).unwrap();
    assert_eq!(
        agent.sensors.log_dirs,
        [Path::new("/var/log/app"), Path::new("/srv/logs")]
    );
    let agent: AgentConfig = parse(&format!("{AGENT_MIN}\n[sensors]\nlog_dirs = []\n")).unwrap();
    assert!(agent.sensors.log_dirs.is_empty());
    let vars = [("MONITORFLOW_SENSORS_LOG_DIRS", "/a, /b")];
    let agent: AgentConfig = parse_with_env(AGENT_MIN, path(), &env(&vars)).unwrap();
    assert_eq!(agent.sensors.log_dirs, [Path::new("/a"), Path::new("/b")]);
    let vars = [("MONITORFLOW_SENSORS_LOG_DIRS", " /a,, /b ,")];
    let agent: AgentConfig = parse_with_env(AGENT_MIN, path(), &env(&vars)).unwrap();
    assert_eq!(agent.sensors.log_dirs, [Path::new("/a"), Path::new("/b")]);
    for bad in ["logs", "/var/log/../../etc"] {
        let msg = err::<AgentConfig>(AGENT_MIN, &[("MONITORFLOW_SENSORS_LOG_DIRS", bad)]);
        assert!(msg.contains("sensors.log_dirs"), "{msg}");
    }
    assert_eq!(agent.sensors.event_channels, ["Application", "System"]);
    let text = format!("{AGENT_MIN}\n[sensors]\nevent_channels = [\"Security\"]\n");
    assert_eq!(
        parse::<AgentConfig>(&text).unwrap().sensors.event_channels,
        ["Security"]
    );
    let vars = [("MONITORFLOW_SENSORS_EVENT_CHANNELS", "System, Setup")];
    let agent: AgentConfig = parse_with_env(AGENT_MIN, path(), &env(&vars)).unwrap();
    assert_eq!(agent.sensors.event_channels, ["System", "Setup"]);
    assert_eq!(agent.sensors.port_targets, None);
    let text = format!("{AGENT_MIN}\n[sensors]\nport_targets = [\"10.0.0.0/8:22\"]\n");
    assert_eq!(
        parse::<AgentConfig>(&text).unwrap().sensors.port_targets,
        Some(vec!["10.0.0.0/8:22".to_owned()])
    );
    let vars = [("MONITORFLOW_SENSORS_PORT_TARGETS", "127.0.0.1, db.lan:5432")];
    let agent: AgentConfig = parse_with_env(AGENT_MIN, path(), &env(&vars)).unwrap();
    let expected = ["127.0.0.1", "db.lan:5432"].map(String::from).to_vec();
    assert_eq!(agent.sensors.port_targets, Some(expected));
    let msg = err::<AgentConfig>(&format!("{AGENT_MIN}\n[sensors]\nscripts = \"/x\""), &[]);
    assert!(msg.contains("scripts"), "{msg}");
}

#[test]
fn server_mirror_settings() {
    let server = parse::<ServerConfig>(SERVER_MIN).unwrap();
    assert_eq!(server.mirror_listen_addr.to_string(), "0.0.0.0:7480");
    assert_eq!(
        server.mirror_dir(),
        Path::new("/var/lib/monitorflow/server/mirrors")
    );
    assert_eq!(server.mirror, MirrorConfig::default());

    let text = format!("{SERVER_MIN}\ndata_dir = \"/srv/mf\"\n[mirror]\naptly = \"/opt/aptly\"");
    let vars = env(&[
        ("MONITORFLOW_MIRROR_SYNC_TIMEOUT", "60"),
        ("MONITORFLOW_MIRROR_LISTEN_ADDR", "127.0.0.1:8480"),
    ]);
    let server: ServerConfig = parse_with_env(&text, path(), &vars).unwrap();
    assert_eq!(server.mirror_dir(), Path::new("/srv/mf/mirrors"));
    assert_eq!(server.mirror.aptly, Path::new("/opt/aptly"));
    assert_eq!(server.mirror.sync_timeout, 60);
    assert_eq!(server.mirror_listen_addr.to_string(), "127.0.0.1:8480");
    let vars = env(&[("MONITORFLOW_MIRROR_DIR", "/data/m")]);
    let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &vars).unwrap();
    assert_eq!(server.mirror_dir(), Path::new("/data/m"));

    let msg = err::<ServerConfig>(
        SERVER_MIN,
        &[("MONITORFLOW_MIRROR_MAX_CONCURRENT_SYNCS", "0")],
    );
    assert!(msg.contains("mirror.max_concurrent_syncs"), "{msg}");
    let msg = err::<ServerConfig>(&format!("{SERVER_MIN}\n[mirror]\ngpg = \"\""), &[]);
    assert!(msg.contains("must name a program"), "{msg}");
}

#[test]
fn server_ai_defaults_overrides_and_checks() {
    let server = parse::<ServerConfig>(SERVER_MIN).unwrap();
    assert_eq!(server.ai, AiConfig::default());
    assert!(!server.ai.enabled, "AI remediation is opt-in");
    assert_eq!(server.ai.model, "claude-opus-5-5");

    let text = format!(
        "{SERVER_MIN}\n[ai]\nenabled = true\nprovider = \"claude\"\napi_key_file = \"/etc/mf/ai.key\"\nmax_tokens = 8000"
    );
    let vars = env(&[
        ("MONITORFLOW_AI_MODEL", "claude-sonnet-5-5"),
        ("MONITORFLOW_AI_REQUEST_TIMEOUT", "60"),
    ]);
    let server: ServerConfig = parse_with_env(&text, path(), &vars).unwrap();
    assert!(server.ai.enabled);
    assert_eq!(server.ai.provider, AiProviderKind::Anthropic);
    assert_eq!(
        server.ai.api_key_file.as_deref(),
        Some(Path::new("/etc/mf/ai.key"))
    );
    assert_eq!(server.ai.model, "claude-sonnet-5-5");
    assert_eq!(server.ai.max_tokens, Some(8000));
    assert_eq!(server.ai.request_timeout, 60);

    // Settings of a disabled section are not checked.
    parse::<ServerConfig>(&format!("{SERVER_MIN}\n[ai]\nmax_tokens = 0")).unwrap();
    let on = [("MONITORFLOW_AI_ENABLED", "true")];
    let msg = err::<ServerConfig>(SERVER_MIN, &on);
    assert!(
        msg.contains("ai.api_key_file") && msg.contains("MONITORFLOW_AI_API_KEY_FILE"),
        "{msg}"
    );
    let with_key = [on[0], ("MONITORFLOW_AI_API_KEY_FILE", "/k")];
    let msg = err::<ServerConfig>(&format!("{SERVER_MIN}\n[ai]\nmax_tokens = 0"), &with_key);
    assert!(msg.contains("ai.max_tokens"), "{msg}");
    let msg = err::<ServerConfig>(&format!("{SERVER_MIN}\n[ai]\nmodel = \"\""), &with_key);
    assert!(msg.contains("ai.model"), "{msg}");
    let msg = err::<ServerConfig>(SERVER_MIN, &[("MONITORFLOW_AI_PROVIDER", "gemini")]);
    assert!(msg.contains("MONITORFLOW_AI_PROVIDER"), "{msg}");
    let msg = err::<ServerConfig>(&format!("{SERVER_MIN}\n[ai]\napi_key = \"sk\""), &[]);
    assert!(msg.contains("unknown field"), "{msg}");
}

#[test]
fn server_ai_local_models_need_an_address_not_a_key() {
    let local = format!(
        "{SERVER_MIN}\n[ai]\nenabled = true\nprovider = \"openai_compatible\"\nbase_url = \"http://ollama.lan:11434/v1\"\nmodel = \"qwen3:8b\""
    );
    let server = parse::<ServerConfig>(&local).unwrap();
    assert_eq!(server.ai.provider, AiProviderKind::OpenAiCompatible);
    assert_eq!(server.ai.api_key_file, None);
    assert_eq!(server.ai.max_tokens, None, "each provider has its default");

    let msg = err::<ServerConfig>(
        &format!("{SERVER_MIN}\n[ai]\nenabled = true\nprovider = \"openai-compatible\""),
        &[],
    );
    assert!(msg.contains("ai.base_url"), "{msg}");
    let vars = env(&[("MONITORFLOW_AI_PROVIDER", "openai")]);
    let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &vars).unwrap();
    assert_eq!(server.ai.provider, AiProviderKind::OpenAi);
    for (text, kind) in [
        ("claude", AiProviderKind::Anthropic),
        ("Anthropic", AiProviderKind::Anthropic),
    ] {
        assert_eq!(text.parse::<AiProviderKind>().unwrap(), kind);
    }
    for kind in AiProviderKind::ALL {
        assert_eq!(kind.as_str().parse::<AiProviderKind>().unwrap(), kind);
    }
}

#[test]
fn server_ai_through_a_claude_plan_needs_no_key() {
    let plan = format!("{SERVER_MIN}\n[ai]\nenabled = true\nprovider = \"claude_subscription\"");
    let server = parse::<ServerConfig>(&plan).unwrap();
    assert_eq!(server.ai.provider, AiProviderKind::ClaudeSubscription);
    assert_eq!(server.ai.api_key_file, None);
    assert_eq!(server.ai.claude_home, None, "the server's own home");
    let vars = env(&[
        ("MONITORFLOW_AI_PROVIDER", "claude-subscription"),
        ("MONITORFLOW_AI_CLAUDE_HOME", "/var/lib/monitorflow/claude"),
    ]);
    let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &vars).unwrap();
    assert_eq!(server.ai.provider, AiProviderKind::ClaudeSubscription);
    assert_eq!(
        server.ai.claude_home.as_deref(),
        Some(Path::new("/var/lib/monitorflow/claude"))
    );
}

#[test]
fn server_proxmox_defaults_overrides_and_checks() {
    let server = parse::<ServerConfig>(SERVER_MIN).unwrap();
    assert_eq!(server.proxmox, ProxmoxConfig::default());
    assert!(!server.proxmox.enabled, "Proxmox snapshots are opt-in");
    assert_eq!(server.proxmox.keep_snapshots, 3);

    let cluster = "[[proxmox.clusters]]\nname = \"pve-1\"\nurl = \"https://pve1.example.net:8006\"\ntoken_id = \"monitorflow@pve!snapshots\"\ntoken_secret_file = \"/etc/mf/pve.secret\"";
    let text = format!("{SERVER_MIN}\n[proxmox]\nenabled = true\nkeep_snapshots = 5\n{cluster}\nca_file = \"/etc/mf/pve-ca.pem\"");
    let vars = env(&[("MONITORFLOW_PROXMOX_TASK_TIMEOUT", "60")]);
    let server: ServerConfig = parse_with_env(&text, path(), &vars).unwrap();
    let proxmox = &server.proxmox;
    assert!(proxmox.enabled);
    assert_eq!((proxmox.keep_snapshots, proxmox.task_timeout), (5, 60));
    assert_eq!(proxmox.clusters[0].name, "pve-1");
    assert_eq!(
        proxmox.clusters[0].ca_file.as_deref(),
        Some(Path::new("/etc/mf/pve-ca.pem"))
    );

    let on = [("MONITORFLOW_PROXMOX_ENABLED", "true")];
    let msg = err::<ServerConfig>(SERVER_MIN, &on);
    assert!(msg.contains("proxmox.clusters"), "{msg}");
    let msg = err::<ServerConfig>(
        &format!("{SERVER_MIN}\n{cluster}"),
        &[("MONITORFLOW_PROXMOX_KEEP_SNAPSHOTS", "0"), on[0]],
    );
    assert!(msg.contains("proxmox.keep_snapshots"), "{msg}");
    for (bad, key) in [
        ("http://pve1:8006", "proxmox.clusters.pve-1.url"),
        ("https://", "proxmox.clusters.pve-1.url"),
    ] {
        let text = format!(
            "{SERVER_MIN}\n{}",
            cluster.replace("https://pve1.example.net:8006", bad)
        );
        let msg = err::<ServerConfig>(&text, &[]);
        assert!(msg.contains(key), "{msg}");
    }

    // A cluster belongs to everyone, a customer or a site (ADR-0093).
    let customer = "0b3f2c4e-1111-2222-3333-444455556666";
    let owned = format!("{SERVER_MIN}\n{cluster}\ncustomer = \"{customer}\"");
    let server: ServerConfig = parse_with_env(&owned, path(), &env(&[])).unwrap();
    assert_eq!(
        server.proxmox.clusters[0].customer.as_deref(),
        Some(customer)
    );
    assert_eq!(server.proxmox.clusters[0].site, None);
    let msg = err::<ServerConfig>(
        &format!("{SERVER_MIN}\n{cluster}\ncustomer = \"acme\""),
        &[],
    );
    assert!(msg.contains("proxmox.clusters.pve-1.customer"), "{msg}");
    let both = format!("{owned}\nsite = \"{customer}\"");
    assert!(err::<ServerConfig>(&both, &[]).contains("proxmox.clusters.pve-1.site"));
    let text = format!(
        "{SERVER_MIN}\n{}",
        cluster.replace("monitorflow@pve!snapshots", "monitorflow@pve")
    );
    assert!(err::<ServerConfig>(&text, &[]).contains("token_id"));
    let text = format!("{SERVER_MIN}\n{cluster}\n{cluster}");
    assert!(err::<ServerConfig>(&text, &[]).contains("listed twice"));
    let text = format!("{SERVER_MIN}\n{cluster}\ntoken_secret = \"abc\"");
    assert!(err::<ServerConfig>(&text, &[]).contains("unknown field"));
}

#[test]
fn proxmox_names_and_token_ids() {
    assert!(valid_proxmox_cluster_name("pve_1.lab-a"));
    assert!(!valid_proxmox_cluster_name(""));
    assert!(!valid_proxmox_cluster_name("pve 1"));
    assert!(!valid_proxmox_cluster_name(&"a".repeat(65)));
    assert!(valid_proxmox_token_id("monitorflow@pve!snap-1"));
    assert!(valid_proxmox_token_id("root@pam!mf"));
    for bad in [
        "",
        "root@pam",
        "root!mf",
        "@pam!mf",
        "root@pam!",
        "root@pam!1mf",
        "ro ot@pam!mf",
        "root@pam!mf=secret",
    ] {
        assert!(!valid_proxmox_token_id(bad), "{bad}");
    }
}

#[test]
fn server_mirror_public_url() {
    assert_eq!(
        parse::<ServerConfig>(SERVER_MIN).unwrap().mirror_public_url,
        None
    );
    let vars = env(&[("MONITORFLOW_MIRROR_PUBLIC_URL", "http://mf.example:7480")]);
    let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &vars).unwrap();
    assert_eq!(
        server.mirror_public_url.as_deref(),
        Some("http://mf.example:7480")
    );
    for bad in [
        "ftp://mf.example",
        "http://",
        "http://user:pw@mf.example",
        "https://mf.example/?x=1",
        "https://mf.example/#a",
        "https://mf example",
    ] {
        let msg = err::<ServerConfig>(SERVER_MIN, &[("MONITORFLOW_MIRROR_PUBLIC_URL", bad)]);
        assert!(msg.contains("mirror_public_url"), "{bad}: {msg}");
    }
    assert!(valid_mirror_url("https://mf.example/base/"));
    let vars = env(&[("MONITORFLOW_MIRROR_DEFAULT_URL", "http://mf.example:7480")]);
    let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &vars).unwrap();
    assert_eq!(server.mirror_public_url, None);
    assert_eq!(
        server.mirror_default_url.as_deref(),
        Some("http://mf.example:7480")
    );
    let msg = err::<ServerConfig>(SERVER_MIN, &[("MONITORFLOW_MIRROR_DEFAULT_URL", "ftp://x")]);
    assert!(msg.contains("mirror_default_url"), "{msg}");
}

#[test]
fn server_agent_download_url() {
    assert_eq!(
        parse::<ServerConfig>(SERVER_MIN)
            .unwrap()
            .agent_download_url,
        DEFAULT_AGENT_DOWNLOAD_URL
    );
    let vars = env(&[(
        "MONITORFLOW_AGENT_DOWNLOAD_URL",
        "https://files.example/monitorflow/0.2.0",
    )]);
    let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &vars).unwrap();
    assert_eq!(
        server.agent_download_url,
        "https://files.example/monitorflow/0.2.0"
    );
    for bad in [
        "http://files.example",
        "https://",
        "https://user:pw@files.example",
        "https://files.example/?x=1",
        "https://files example",
    ] {
        let msg = err::<ServerConfig>(SERVER_MIN, &[("MONITORFLOW_AGENT_DOWNLOAD_URL", bad)]);
        assert!(msg.contains("agent_download_url"), "{bad}: {msg}");
    }
}

#[test]
fn server_update_settings() {
    let server = parse::<ServerConfig>(SERVER_MIN).unwrap();
    assert_eq!((server.release_url, server.server_update_dir), (None, None));
    let vars = env(&[
        ("MONITORFLOW_RELEASE_URL", "http://files:8080/mf/"),
        (
            "MONITORFLOW_SERVER_UPDATE_DIR",
            "/var/lib/monitorflow/update",
        ),
        ("MONITORFLOW_BACKUP_DIR", "/var/lib/monitorflow/backups"),
        (
            "MONITORFLOW_STORAGE_TLS_DIR",
            "/var/lib/monitorflow/storage-tls",
        ),
    ]);
    let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &vars).unwrap();
    assert_eq!(server.release_url.as_deref(), Some("http://files:8080/mf/"));
    assert_eq!(
        server.server_update_dir.as_deref(),
        Some(Path::new("/var/lib/monitorflow/update"))
    );
    assert_eq!(
        server.backup_dir.as_deref(),
        Some(Path::new("/var/lib/monitorflow/backups"))
    );
    assert_eq!(
        server.storage_tls_dir.as_deref(),
        Some(Path::new("/var/lib/monitorflow/storage-tls"))
    );
    for bad in ["ftp://files", "https://u:p@files", "https://files/?x"] {
        let msg = err::<ServerConfig>(SERVER_MIN, &[("MONITORFLOW_RELEASE_URL", bad)]);
        assert!(msg.contains("release_url"), "{bad}: {msg}");
    }
}

#[test]
fn server_agent_install_source() {
    let server = parse::<ServerConfig>(SERVER_MIN).unwrap();
    assert_eq!(server.agent_install_source, None);
    assert_eq!(server.custom_agent_download_url(), None);
    let vars = env(&[("MONITORFLOW_AGENT_INSTALL_SOURCE", "Central")]);
    let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &vars).unwrap();
    assert_eq!(
        server.agent_install_source,
        Some(AgentInstallSource::Central)
    );
    let vars = env(&[
        ("MONITORFLOW_AGENT_INSTALL_SOURCE", "custom"),
        (
            "MONITORFLOW_AGENT_DOWNLOAD_URL",
            "https://files.example/mf/",
        ),
    ]);
    let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &vars).unwrap();
    assert_eq!(
        server.custom_agent_download_url().as_deref(),
        Some("https://files.example/mf")
    );
    let msg = err::<ServerConfig>(
        SERVER_MIN,
        &[("MONITORFLOW_AGENT_INSTALL_SOURCE", "custom")],
    );
    assert!(msg.contains("agent_install_source"), "{msg}");
    let msg = err::<ServerConfig>(SERVER_MIN, &[("MONITORFLOW_AGENT_INSTALL_SOURCE", "relay")]);
    assert!(msg.contains("unknown install source"), "{msg}");
}

#[test]
fn server_tls_paths_follow_data_dir() {
    let tls = parse::<ServerConfig>(SERVER_MIN).unwrap().tls_paths();
    assert_eq!(
        tls.ca_cert,
        Path::new("/var/lib/monitorflow/server/tls/ca.pem")
    );
    assert_eq!(
        tls.cert,
        Path::new("/var/lib/monitorflow/server/tls/cert.pem")
    );
    assert_eq!(
        tls.key,
        Path::new("/var/lib/monitorflow/server/tls/key.pem")
    );

    let text = format!("{SERVER_MIN}\ndata_dir = \"/tmp/x\"");
    let tls = parse::<ServerConfig>(&text).unwrap().tls_paths();
    assert_eq!(tls.ca_cert, Path::new("/tmp/x/tls/ca.pem"));
    assert_eq!(tls.cert, Path::new("/tmp/x/tls/cert.pem"));
    assert_eq!(tls.key, Path::new("/tmp/x/tls/key.pem"));

    // Explicit paths win one by one; the others still follow data_dir.
    let text = format!("{SERVER_MIN}\ndata_dir = \"/srv/mf\"\n[tls]\ncert = \"/etc/mf/cert.pem\"");
    let vars = env(&[("MONITORFLOW_TLS_KEY", "/etc/mf/key.pem")]);
    let server: ServerConfig = parse_with_env(&text, path(), &vars).unwrap();
    let tls = server.tls_paths();
    assert_eq!(tls.cert, Path::new("/etc/mf/cert.pem"));
    assert_eq!(tls.key, Path::new("/etc/mf/key.pem"));
    assert_eq!(tls.ca_cert, Path::new("/srv/mf/tls/ca.pem"));

    let msg = err::<ServerConfig>(&format!("{SERVER_MIN}\n[tls]\nkey_file = \"/k\""), &[]);
    assert!(msg.contains("key `tls.key_file`"), "{msg}");
}

#[test]
fn env_fills_required_key_and_empty_env_is_ignored() {
    let vars = env(&[
        ("MONITORFLOW_DATABASE_URL", "postgres://db/mf"),
        ("MONITORFLOW_LOG_FORMAT", ""),
    ]);
    let server: ServerConfig = parse_with_env("", path(), &vars).unwrap();
    assert_eq!(server.database_url.expose(), "postgres://db/mf");
    assert_eq!(server.log.format, LogFormat::Text);
}

#[test]
fn bad_env_value_names_the_variable() {
    let msg = err::<AgentConfig>(AGENT_MIN, &[("MONITORFLOW_HEARTBEAT_INTERVAL", "soon")]);
    assert!(msg.contains("MONITORFLOW_HEARTBEAT_INTERVAL"), "{msg}");
    assert!(msg.contains("`heartbeat_interval`"), "{msg}");
}

#[test]
fn unknown_key_is_rejected() {
    let msg = err::<AgentConfig>(&format!("{AGENT_MIN}\nheartbeat_intervall = 5"), &[]);
    assert!(msg.contains("test.toml"), "{msg}");
    assert!(msg.contains("line 2"), "{msg}");
    assert!(msg.contains("unknown field `heartbeat_intervall`"), "{msg}");

    let msg = err::<AgentConfig>(&format!("{AGENT_MIN}\n[log]\nlevle = \"info\""), &[]);
    assert!(msg.contains("key `log.levle`"), "{msg}");
}

#[test]
fn upstream_must_be_present_and_https() {
    let msg = err::<AgentConfig>("", &[]);
    assert!(msg.contains("key `upstream_url`: is required"), "{msg}");
    assert!(msg.contains("MONITORFLOW_UPSTREAM_URL"), "{msg}");

    for url in [
        "http://relay:7443",
        "relay:7443",
        "https://",
        "not a url",
        "https://relay:7443/prefix",
    ] {
        let msg = err::<RelayConfig>(&format!("upstream_url = \"{url}\""), &[]);
        assert!(
            msg.contains("key `upstream_url`: must be an https URL"),
            "{msg}"
        );
    }
}

#[test]
fn database_url_must_be_postgres_without_leaking_it() {
    let msg = err::<ServerConfig>(r#"database_url = "mysql://mf:hunter2@db/mf""#, &[]);
    assert!(
        msg.contains("key `database_url`: must start with postgres://"),
        "{msg}"
    );
    assert!(!msg.contains("hunter2"), "{msg}");

    let msg = err::<ServerConfig>("", &[]);
    assert!(msg.contains("key `database_url`: is required"), "{msg}");
}

#[test]
fn database_migrate_url_is_optional_checked_and_redacted() {
    let server: ServerConfig = parse(SERVER_MIN).unwrap();
    assert_eq!(server.database_migrate_url, None);
    assert!(!server.database_require_restricted_role);

    let vars = env(&[
        (
            "MONITORFLOW_DATABASE_MIGRATE_URL",
            "postgres://owner:0wner-pw@db/mf",
        ),
        ("MONITORFLOW_DATABASE_REQUIRE_RESTRICTED_ROLE", "true"),
    ]);
    let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &vars).unwrap();
    assert!(server.database_require_restricted_role);
    let out = format!("{server:?}");
    assert!(!out.contains("0wner-pw"), "{out}");
    assert!(out.contains("postgres://owner:[redacted]@db/mf"), "{out}");

    let msg = err::<ServerConfig>(
        &format!("{SERVER_MIN}\ndatabase_migrate_url = \"mysql://mf:hunter3@db/mf\""),
        &[],
    );
    assert!(
        msg.contains("key `database_migrate_url`: must start with postgres://"),
        "{msg}"
    );
    assert!(!msg.contains("hunter3"), "{msg}");
}

#[test]
fn storage_urls_accept_http_but_not_other_schemes() {
    let text = format!("{SERVER_MIN}\nvictorialogs_url = \"https://logs:9428\"");
    assert!(parse::<ServerConfig>(&text).is_ok());
    let msg = err::<ServerConfig>(
        &format!("{SERVER_MIN}\nvictoriametrics_url = \"ftp://vm\""),
        &[],
    );
    assert!(
        msg.contains("key `victoriametrics_url`: must be an http or https URL"),
        "{msg}"
    );
    // A store URL may carry credentials: the error, which is logged, does
    // not.
    let msg = err::<ServerConfig>(
        &format!("{SERVER_MIN}\nvictoriametrics_url = \"ftp://vm:hunter4@vm\""),
        &[],
    );
    assert!(msg.contains("ftp://vm:[redacted]@vm"), "{msg}");
    assert!(!msg.contains("hunter4"), "{msg}");
}

#[test]
fn intervals_and_sizes_must_be_positive() {
    let msg = err::<AgentConfig>(&format!("{AGENT_MIN}\nheartbeat_interval = 0"), &[]);
    assert!(
        msg.contains("key `heartbeat_interval`: must be greater than zero"),
        "{msg}"
    );
    let msg = err::<ServerConfig>(SERVER_MIN, &[("MONITORFLOW_HEARTBEAT_TIMEOUT", "0")]);
    assert!(
        msg.contains("key `heartbeat_timeout`: must be greater than zero"),
        "{msg}"
    );
}

#[test]
fn heartbeat_timeout_can_be_overridden() {
    let text = format!("{SERVER_MIN}\nheartbeat_timeout = 60");
    let server: ServerConfig = parse(&text).unwrap();
    assert_eq!(server.heartbeat_timeout, 60);
    let vars = env(&[("MONITORFLOW_HEARTBEAT_TIMEOUT", "45")]);
    let server: ServerConfig = parse_with_env(&text, path(), &vars).unwrap();
    assert_eq!(server.heartbeat_timeout, 45);
}

#[test]
fn trusted_proxies_default_to_loopback_and_are_checked() {
    let server: ServerConfig = parse(SERVER_MIN).unwrap();
    assert_eq!(server.api_trusted_proxies, ["127.0.0.1", "::1"]);
    let text = format!("{SERVER_MIN}\napi_trusted_proxies = [\"10.0.0.0/8\"]");
    let server: ServerConfig = parse(&text).unwrap();
    assert_eq!(server.api_trusted_proxies, ["10.0.0.0/8"]);
    let vars = env(&[("MONITORFLOW_API_TRUSTED_PROXIES", "web, 127.0.0.1")]);
    let server: ServerConfig = parse_with_env(&text, path(), &vars).unwrap();
    assert_eq!(server.api_trusted_proxies, ["web", "127.0.0.1"]);
    // Only separators: no proxy is trusted.
    let vars = env(&[("MONITORFLOW_API_TRUSTED_PROXIES", ",")]);
    let server: ServerConfig = parse_with_env(&text, path(), &vars).unwrap();
    assert!(server.api_trusted_proxies.is_empty());

    let msg = err::<ServerConfig>(
        SERVER_MIN,
        &[("MONITORFLOW_API_TRUSTED_PROXIES", "10.0.0.0/40")],
    );
    assert!(msg.contains("api_trusted_proxies"), "{msg}");
}

#[test]
fn api_settings_can_be_overridden_and_must_be_positive() {
    let text = format!("{SERVER_MIN}\napi_cookie_secure = false\napi_session_lifetime = 3600");
    let server: ServerConfig = parse(&text).unwrap();
    assert!(!server.api_cookie_secure);
    assert_eq!(server.api_session_lifetime, Some(3600));
    let vars = env(&[("MONITORFLOW_API_COOKIE_SECURE", "true")]);
    let server: ServerConfig = parse_with_env(&text, path(), &vars).unwrap();
    assert!(server.api_cookie_secure);

    let msg = err::<ServerConfig>(SERVER_MIN, &[("MONITORFLOW_API_SESSION_IDLE_TIMEOUT", "0")]);
    assert!(msg.contains("api_session_idle_timeout"), "{msg}");
    let msg = err::<ServerConfig>(SERVER_MIN, &[("MONITORFLOW_API_COOKIE_SECURE", "yes")]);
    assert!(msg.contains("MONITORFLOW_API_COOKIE_SECURE"), "{msg}");
}

#[test]
fn addresses_must_be_socket_addresses() {
    let msg = err::<ServerConfig>(
        &format!("{SERVER_MIN}\napi_listen_addr = \"localhost\""),
        &[],
    );
    assert!(msg.contains("line 2, key `api_listen_addr`"), "{msg}");
    assert!(msg.contains("socket address"), "{msg}");

    let msg = err::<RelayConfig>(AGENT_MIN, &[("MONITORFLOW_LISTEN_ADDR", "7443")]);
    assert!(msg.contains("MONITORFLOW_LISTEN_ADDR"), "{msg}");
}

#[test]
fn log_level_and_format_are_checked() {
    let msg = err::<AgentConfig>(&format!("{AGENT_MIN}\n[log]\nformat = \"xml\""), &[]);
    assert!(msg.contains("key `log.format`"), "{msg}");
    let msg = err::<AgentConfig>(AGENT_MIN, &[("MONITORFLOW_LOG_LEVEL", "loud")]);
    assert!(msg.contains("unknown log level `loud`"), "{msg}");
}

#[test]
fn missing_file_names_the_path() {
    let missing = Path::new("/nonexistent/monitorflow.toml");
    let msg = load_with_env::<AgentConfig>(missing, &Env::new())
        .unwrap_err()
        .to_string();
    assert!(msg.contains("/nonexistent/monitorflow.toml"), "{msg}");
}

#[test]
fn debug_output_redacts_secrets() {
    let vars = env(&[("MONITORFLOW_ENROLLMENT_TOKEN", "s3cret-token")]);
    let agent: AgentConfig = parse_with_env(AGENT_MIN, path(), &vars).unwrap();
    let out = format!("{agent:?}");
    assert!(!out.contains("s3cret-token"), "{out}");
    assert!(out.contains("[redacted]"), "{out}");

    let server: ServerConfig = parse(SERVER_MIN).unwrap();
    let out = format!("{server:?}");
    assert!(!out.contains("hunter2"), "{out}");
    assert!(out.contains("postgres://mf:[redacted]@db:5432/mf"), "{out}");

    // The stores may take a password in their URLs, as may a release
    // source or a mirror behind a proxy.
    let server = ServerConfig {
        victoriametrics_url: "https://mf:vm-s3cret@vm:8428".into(),
        victorialogs_url: "https://mf:vl-s3cret@vl:9428".into(),
        release_url: Some("https://u:rel-s3cret@releases.example".into()),
        mirror_default_url: Some("http://u:mir-s3cret@mirror.example".into()),
        ..server
    };
    let out = format!("{server:?}");
    for secret in ["vm-s3cret", "vl-s3cret", "rel-s3cret", "mir-s3cret"] {
        assert!(!out.contains(secret), "{out}");
    }
    assert!(out.contains("https://mf:[redacted]@vm:8428"), "{out}");
    assert!(out.contains("heartbeat_timeout"), "{out}");
}

#[test]
fn parse_errors_do_not_echo_secret_lines() {
    let text = "enrollment_token = \"s3cret-token\" oops\n";
    let msg = err::<AgentConfig>(text, &[]);
    assert!(!msg.contains("s3cret-token"), "{msg}");
    assert!(msg.contains("line 1"), "{msg}");
}

#[test]
fn ingest_defaults_overrides_and_bounds() {
    let server: ServerConfig = parse(SERVER_MIN).unwrap();
    assert_eq!(server.ingest, IngestConfig::default());
    assert_eq!(server.ingest.batch_size, 5_000);
    assert_eq!(server.ingest.flush_interval_ms, 1_000);
    assert_eq!(server.ingest.queue_capacity, 100_000);

    let text = format!("{SERVER_MIN}\n[ingest]\nbatch_size = 100\nqueue_capacity = 1000");
    let vars = env(&[("MONITORFLOW_INGEST_FLUSH_INTERVAL_MS", "250")]);
    let server: ServerConfig = parse_with_env(&text, path(), &vars).unwrap();
    assert_eq!(server.ingest.batch_size, 100);
    assert_eq!(server.ingest.queue_capacity, 1000);
    assert_eq!(server.ingest.flush_interval_ms, 250);

    for (var, value, key) in [
        ("MONITORFLOW_INGEST_BATCH_SIZE", "0", "ingest.batch_size"),
        (
            "MONITORFLOW_INGEST_BATCH_SIZE",
            "100001",
            "ingest.batch_size",
        ),
        (
            "MONITORFLOW_INGEST_FLUSH_INTERVAL_MS",
            "0",
            "ingest.flush_interval_ms",
        ),
        (
            "MONITORFLOW_INGEST_QUEUE_CAPACITY",
            "10",
            "ingest.queue_capacity",
        ),
        (
            "MONITORFLOW_INGEST_SHUTDOWN_TIMEOUT",
            "0",
            "ingest.shutdown_timeout",
        ),
    ] {
        let msg = err::<ServerConfig>(SERVER_MIN, &[(var, value)]);
        assert!(
            msg.contains(&format!("key `{key}`")),
            "{var}={value}: {msg}"
        );
    }
}

#[test]
fn relay_buffer_defaults_and_overrides() {
    let relay: RelayConfig = parse(AGENT_MIN).unwrap();
    assert_eq!(relay.buffer, BufferConfig::default());
    assert_eq!(relay.buffer.max_bytes, 1024 * 1024 * 1024);
    assert_eq!(relay.buffer.max_age, 7 * 24 * 60 * 60);
    assert_eq!(relay.buffer.fsync_interval_ms, 1_000);
    assert_eq!(
        relay.buffer_dir(),
        Path::new("/var/lib/monitorflow/relay/buffer")
    );

    let text = format!(
        "{AGENT_MIN}\n[buffer]\nmax_bytes = 2097152\nmax_age = 3600\nfsync_interval_ms = 0"
    );
    let env = env(&[("MONITORFLOW_BUFFER_MAX_AGE", "60")]);
    let relay: RelayConfig = parse_with_env(&text, Path::new("relay.toml"), &env).unwrap();
    assert_eq!(
        relay.buffer,
        BufferConfig {
            max_bytes: 2 * 1024 * 1024,
            max_age: 60,
            fsync_interval_ms: 0,
        }
    );
}

#[test]
fn relay_buffer_limits_are_checked() {
    for (line, message) in [
        (
            "max_bytes = 1000",
            "key `buffer.max_bytes`: must be at least",
        ),
        ("max_age = 0", "key `buffer.max_age`: must be 1 to 604800"),
        (
            "max_age = 604801",
            "key `buffer.max_age`: must be 1 to 604800",
        ),
        (
            "fsync_interval_ms = 60001",
            "key `buffer.fsync_interval_ms`: must be at most",
        ),
        ("max_size = 1", "unknown field `max_size`"),
    ] {
        let msg = err::<RelayConfig>(&format!("{AGENT_MIN}\n[buffer]\n{line}"), &[]);
        assert!(msg.contains(message), "{line}: {msg}");
    }
    // The old top-level key is gone.
    let msg = err::<RelayConfig>(&format!("{AGENT_MIN}\nbuffer_max_bytes = 1"), &[]);
    assert!(msg.contains("unknown field `buffer_max_bytes`"), "{msg}");
}

#[test]
fn flow_ports_default_and_override() {
    let relay: RelayConfig = parse(AGENT_MIN).unwrap();
    assert_eq!(relay.flows, FlowConfig::default());
    assert_eq!(relay.flows.ports(), [2055, 4739, 6343]);
    let text = format!("{AGENT_MIN}\n[flows]\nlisten = \"192.0.2.10\"\nsflow_port = 0\n");
    let vars = [("MONITORFLOW_FLOWS_IPFIX_PORT", "2055")];
    let relay: RelayConfig = parse_with_env(&text, path(), &env(&vars)).unwrap();
    assert_eq!(relay.flows.listen, Some("192.0.2.10".parse().unwrap()));
    assert_eq!(relay.flows.ports(), [2055], "off, and one port once");
    let server: ServerConfig = parse_with_env(
        SERVER_MIN,
        path(),
        &env(&[("MONITORFLOW_FLOWS_NETFLOW_PORT", "9995")]),
    )
    .unwrap();
    assert_eq!(server.flows.netflow_port, 9995);
}

#[test]
fn relay_mirror_defaults_and_overrides() {
    let relay: RelayConfig = parse(AGENT_MIN).unwrap();
    assert_eq!(relay.mirror, RelayMirrorConfig::default());
    assert!(!relay.mirror.enabled, "relay mirroring is opt-in");
    assert_eq!(relay.mirror_listen_addr, "0.0.0.0:7480".parse().unwrap());
    assert_eq!(
        relay.mirror_dir(),
        Path::new("/var/lib/monitorflow/relay/mirrors")
    );
    assert_eq!(relay.mirror_upstream_url(), "http://relay:7480");
    let v6: RelayConfig = parse(r#"upstream_url = "https://[::1]:9000""#).unwrap();
    assert_eq!(v6.mirror_upstream_url(), "http://[::1]:7480");

    let text = format!(
        "{AGENT_MIN}\nmirror_dir = \"/srv/m\"\n[mirror]\nupstream_url = \"http://parent:8080/\"\nmirrors = [\"debian\"]\nkeep_snapshots = 1\n"
    );
    let vars = [
        ("MONITORFLOW_MIRROR_MIRRORS", "debian, rocky9"),
        ("MONITORFLOW_MIRROR_MAX_DOWNLOADS", "8"),
        ("MONITORFLOW_MIRROR_LISTEN_ADDR", "127.0.0.1:9480"),
        ("MONITORFLOW_MIRROR_PUBLIC_URL", "http://relay.example:7480"),
    ];
    let relay: RelayConfig = parse_with_env(&text, path(), &env(&vars)).unwrap();
    assert_eq!(relay.mirror_dir(), Path::new("/srv/m"));
    assert_eq!(relay.mirror_upstream_url(), "http://parent:8080");
    assert_eq!(relay.mirror.mirrors, ["debian", "rocky9"]);
    assert_eq!(relay.mirror.keep_snapshots, 1);
    assert_eq!(relay.mirror.max_downloads, 8);
    assert_eq!(relay.mirror_listen_addr, "127.0.0.1:9480".parse().unwrap());
    assert_eq!(
        relay.mirror.public_url.as_deref(),
        Some("http://relay.example:7480")
    );
}

#[test]
fn relay_mirror_list_override_drops_empty_items() {
    let text = format!("{AGENT_MIN}\n[mirror]\nenabled = true\nmirrors = [\"debian\"]\n");
    let relay = |value: &str| {
        let vars = env(&[("MONITORFLOW_MIRROR_MIRRORS", value)]);
        parse_with_env::<RelayConfig>(&text, path(), &vars).map(|r| r.mirror.mirrors)
    };
    assert_eq!(relay("rocky9, ,alma9,").unwrap(), ["rocky9", "alma9"]);
    // Only separators or spaces: every mirror the upstream lists.
    assert!(relay(" ").unwrap().is_empty());
    assert!(relay(",").unwrap().is_empty());
    // An empty variable is ignored like any other.
    assert_eq!(relay("").unwrap(), ["debian"]);
    let vars = env(&[("MONITORFLOW_MIRROR_ENABLED", "true")]);
    assert!(
        parse_with_env::<RelayConfig>(AGENT_MIN, path(), &vars)
            .unwrap()
            .mirror
            .enabled
    );
}

#[test]
fn relay_mirror_limits_are_checked() {
    for (line, key) in [
        ("upstream_url = \"ftp://x\"", "mirror.upstream_url"),
        ("public_url = \"ftp://x\"", "mirror.public_url"),
        ("public_url = \"http://x/?a=b\"", "mirror.public_url"),
        ("sync_interval = 59", "mirror.sync_interval"),
        ("mirrors = [\"../x\"]", "mirror.mirrors"),
        ("keep_snapshots = 0", "mirror.keep_snapshots"),
        ("max_downloads = 0", "mirror.max_downloads"),
        ("max_downloads = 65", "mirror.max_downloads"),
        ("request_timeout = 0", "mirror.request_timeout"),
        ("max_snapshot_bytes = 0", "mirror.max_snapshot_bytes"),
    ] {
        let msg = err::<RelayConfig>(&format!("{AGENT_MIN}\n[mirror]\n{line}"), &[]);
        assert!(msg.contains(&format!("key `{key}`")), "{line}: {msg}");
    }
}

#[test]
fn relay_mirror_snapshot_size_bound() {
    let relay: RelayConfig = parse(AGENT_MIN).unwrap();
    assert_eq!(relay.mirror.max_snapshot_bytes, 512 << 30);
    let text = format!("{AGENT_MIN}\n[mirror]\nmax_snapshot_bytes = 1000\n");
    assert_eq!(
        parse::<RelayConfig>(&text)
            .unwrap()
            .mirror
            .max_snapshot_bytes,
        1000
    );
    let vars = [("MONITORFLOW_MIRROR_MAX_SNAPSHOT_BYTES", "2000")];
    let relay: RelayConfig = parse_with_env(&text, path(), &env(&vars)).unwrap();
    assert_eq!(relay.mirror.max_snapshot_bytes, 2000);
}

#[test]
fn agent_package_report_interval_defaults_and_validates() {
    let agent: AgentConfig = parse(AGENT_MIN).unwrap();
    assert_eq!(agent.packages.report_interval, 21_600);
    let text = format!("{AGENT_MIN}\n[packages]\nreport_interval = 3600\n");
    assert_eq!(
        parse::<AgentConfig>(&text)
            .unwrap()
            .packages
            .report_interval,
        3600
    );
    let vars = [("MONITORFLOW_PACKAGES_REPORT_INTERVAL", "600")];
    let agent: AgentConfig = parse_with_env(AGENT_MIN, path(), &env(&vars)).unwrap();
    assert_eq!(agent.packages.report_interval, 600);
    let msg = err::<AgentConfig>(AGENT_MIN, &[("MONITORFLOW_PACKAGES_REPORT_INTERVAL", "0")]);
    assert!(msg.contains("packages.report_interval"), "{msg}");
}

#[test]
fn agent_shell_commands_are_off_unless_enabled() {
    let agent: AgentConfig = parse(AGENT_MIN).unwrap();
    assert!(!agent.commands.shell);
    let text = format!("{AGENT_MIN}\n[commands]\nshell = true\n");
    assert!(parse::<AgentConfig>(&text).unwrap().commands.shell);
    let vars = [("MONITORFLOW_COMMANDS_SHELL", "true")];
    let agent: AgentConfig = parse_with_env(AGENT_MIN, path(), &env(&vars)).unwrap();
    assert!(agent.commands.shell);
}

/// Root actions follow the file only: the root helper reads it under
/// sudo, without the service's environment (ADR-0181).
#[test]
fn agent_root_actions_come_from_the_file_only() {
    let agent: AgentConfig = parse(AGENT_MIN).unwrap();
    assert!(!agent.commands.root_actions);
    let text = format!("{AGENT_MIN}\n[commands]\nroot_actions = true\n");
    assert!(parse::<AgentConfig>(&text).unwrap().commands.root_actions);
    let vars = [("MONITORFLOW_COMMANDS_ROOT_ACTIONS", "true")];
    let agent: AgentConfig = parse_with_env(AGENT_MIN, path(), &env(&vars)).unwrap();
    assert!(!agent.commands.root_actions);
}

#[test]
fn agent_remote_terminals_are_off_unless_the_file_allows_them() {
    let agent: AgentConfig = parse(AGENT_MIN).unwrap();
    assert!(!agent.remote.terminal);
    let text = format!("{AGENT_MIN}\n[remote]\nterminal = true\n");
    assert!(parse::<AgentConfig>(&text).unwrap().remote.terminal);
    // Only the file says so: no environment variable turns them on.
    let vars = [("MONITORFLOW_REMOTE_TERMINAL", "true")];
    let agent: AgentConfig = parse_with_env(AGENT_MIN, path(), &env(&vars)).unwrap();
    assert!(!agent.remote.terminal);
    let text = format!("{AGENT_MIN}\n[remote]\nterminal = true\nterminal_user = \"ops\"\n");
    let agent: AgentConfig = parse(&text).unwrap();
    assert_eq!(agent.remote.terminal_user.as_deref(), Some("ops"));
    for bad in ["-oProxy", "Ops", "", "a b", "ops;id"] {
        let text = format!("{AGENT_MIN}\n[remote]\nterminal_user = {bad:?}\n");
        assert!(parse::<AgentConfig>(&text).is_err(), "{bad}");
    }
    // Files have their own consent, off by default and by the file only.
    assert!(!agent.remote.files);
    let vars = [("MONITORFLOW_REMOTE_FILES", "true")];
    let agent: AgentConfig = parse_with_env(AGENT_MIN, path(), &env(&vars)).unwrap();
    assert!(!agent.remote.files);
    let text = format!("{AGENT_MIN}\n[remote]\nfiles = true\n");
    let agent: AgentConfig = parse(&text).unwrap();
    assert!(agent.remote.files && !agent.remote.terminal);
    let text = format!("{AGENT_MIN}\n[remote]\nscreen = true\n");
    assert!(parse::<AgentConfig>(&text).is_err());
}

#[test]
fn agent_tools_are_off_unless_the_file_allows_each_one() {
    let agent: AgentConfig = parse(AGENT_MIN).unwrap();
    assert_eq!(agent.remote.processes, ToolAccess::Off);
    assert_eq!(agent.remote.services, ToolAccess::Off);
    assert_eq!(agent.remote.registry, ToolAccess::Off);
    let text = format!(
        "{AGENT_MIN}\n[remote]\nprocesses = \"read\"\nservices = \"change\"\nregistry = \"off\"\n"
    );
    let agent: AgentConfig = parse(&text).unwrap();
    assert_eq!(agent.remote.processes, ToolAccess::Read);
    assert_eq!(agent.remote.services, ToolAccess::Change);
    assert_eq!(agent.remote.registry, ToolAccess::Off);
    // Each tool apart, and none of the other consents.
    assert!(!agent.remote.files && !agent.remote.terminal);
    // Only the file says so: no environment variable sets them.
    let vars = [
        ("MONITORFLOW_REMOTE_PROCESSES", "change"),
        ("MONITORFLOW_REMOTE_SERVICES", "change"),
        ("MONITORFLOW_REMOTE_REGISTRY", "change"),
    ];
    let agent: AgentConfig = parse_with_env(AGENT_MIN, path(), &env(&vars)).unwrap();
    assert_eq!(agent.remote.processes, ToolAccess::Off);
    assert_eq!(agent.remote.services, ToolAccess::Off);
    assert_eq!(agent.remote.registry, ToolAccess::Off);
    // A boolean or another word is a mistake, not a consent.
    for bad in ["true", "1", "\"on\"", "\"write\""] {
        let text = format!("{AGENT_MIN}\n[remote]\nprocesses = {bad}\n");
        assert!(parse::<AgentConfig>(&text).is_err(), "{bad}");
    }
}

#[test]
fn tool_access_orders_reading_below_changing() {
    assert!(!ToolAccess::Off.reads() && !ToolAccess::Off.changes());
    assert!(ToolAccess::Read.reads() && !ToolAccess::Read.changes());
    assert!(ToolAccess::Change.reads() && ToolAccess::Change.changes());
    for access in ToolAccess::ALL {
        assert_eq!(ToolAccess::parse(access.as_str()), Some(access));
    }
    assert_eq!(ToolAccess::parse("on"), None);
    assert_eq!(ToolAccess::parse("Read"), None);
}

#[test]
fn agent_remote_desktops_have_their_own_consent_off_by_default() {
    let agent: AgentConfig = parse(AGENT_MIN).unwrap();
    assert!(!agent.remote.desktop);
    let text = format!("{AGENT_MIN}\n[remote]\nterminal = true\n");
    assert!(!parse::<AgentConfig>(&text).unwrap().remote.desktop);
    let text = format!("{AGENT_MIN}\n[remote]\ndesktop = true\n");
    let agent: AgentConfig = parse(&text).unwrap();
    assert!(agent.remote.desktop && !agent.remote.terminal);
    let vars = [("MONITORFLOW_REMOTE_DESKTOP", "true")];
    let agent: AgentConfig = parse_with_env(AGENT_MIN, path(), &env(&vars)).unwrap();
    assert!(!agent.remote.desktop);
}

#[test]
fn agent_switch_from_web_is_off_unless_allowed() {
    let agent: AgentConfig = parse(AGENT_MIN).unwrap();
    assert!(!agent.commands.from_web);
    let text = format!("{AGENT_MIN}\n[commands]\nfrom_web = true\n");
    assert!(parse::<AgentConfig>(&text).unwrap().commands.from_web);
    let vars = [("MONITORFLOW_COMMANDS_FROM_WEB", "true")];
    let agent: AgentConfig = parse_with_env(AGENT_MIN, path(), &env(&vars)).unwrap();
    assert!(agent.commands.from_web);
}

#[test]
fn agent_library_scripts_are_off_unless_enabled() {
    let agent: AgentConfig = parse(AGENT_MIN).unwrap();
    assert!(!agent.commands.scripts);
    let text = format!("{AGENT_MIN}\n[commands]\nscripts = true\n");
    assert!(parse::<AgentConfig>(&text).unwrap().commands.scripts);
    let vars = [("MONITORFLOW_COMMANDS_SCRIPTS", "true")];
    let agent: AgentConfig = parse_with_env(AGENT_MIN, path(), &env(&vars)).unwrap();
    assert!(agent.commands.scripts);
}

#[test]
fn agent_software_is_off_unless_allowed() {
    let agent: AgentConfig = parse(AGENT_MIN).unwrap();
    assert!(!agent.commands.software);
    let text = format!("{AGENT_MIN}\n[commands]\nsoftware = true\n");
    assert!(parse::<AgentConfig>(&text).unwrap().commands.software);
    let vars = [("MONITORFLOW_COMMANDS_SOFTWARE", "true")];
    let agent: AgentConfig = parse_with_env(AGENT_MIN, path(), &env(&vars)).unwrap();
    assert!(agent.commands.software);
}

#[test]
fn remediation_limits_default_and_validate() {
    let server: ServerConfig = parse(SERVER_MIN).unwrap();
    assert_eq!(server.remediation, RemediationConfig::default());
    assert_eq!(server.remediation.max_commands, 10);
    let vars = [("MONITORFLOW_REMEDIATION_MAX_DURATION", "600")];
    let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &env(&vars)).unwrap();
    assert_eq!(server.remediation.max_duration, 600);
    for (key, value) in [
        ("MONITORFLOW_REMEDIATION_MAX_COMMANDS", "0"),
        ("MONITORFLOW_REMEDIATION_COMMAND_TIMEOUT", "3601"),
    ] {
        let msg = err::<ServerConfig>(SERVER_MIN, &[(key, value)]);
        assert!(msg.contains("remediation."), "{msg}");
    }
}

#[test]
fn auto_update_follows_the_database_unless_configured() {
    let server: ServerConfig = parse(SERVER_MIN).unwrap();
    assert_eq!(server.auto_update.enabled, None);
    let text = format!("{SERVER_MIN}\n[auto_update]\nenabled = true\n");
    let server: ServerConfig = parse(&text).unwrap();
    assert_eq!(server.auto_update.enabled, Some(true));
    let vars = [("MONITORFLOW_AUTO_UPDATE_ENABLED", "false")];
    let server: ServerConfig = parse_with_env(&text, path(), &env(&vars)).unwrap();
    assert_eq!(server.auto_update.enabled, Some(false));
    let msg = err::<ServerConfig>(SERVER_MIN, &[("MONITORFLOW_AUTO_UPDATE_ENABLED", "maybe")]);
    assert!(msg.contains("AUTO_UPDATE_ENABLED"), "{msg}");
    assert_eq!(server.auto_update.interval, 300);
    let vars = [("MONITORFLOW_AUTO_UPDATE_INTERVAL", "10")];
    let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &env(&vars)).unwrap();
    assert_eq!(server.auto_update.interval, 10);
    let msg = err::<ServerConfig>(SERVER_MIN, &[("MONITORFLOW_AUTO_UPDATE_INTERVAL", "9")]);
    assert!(msg.contains("auto_update.interval"), "{msg}");
}

#[test]
fn server_web_url() {
    let server = parse::<ServerConfig>(SERVER_MIN).unwrap();
    assert_eq!(server.web_base_url(), "https://localhost");
    let vars = env(&[("MONITORFLOW_SERVER_NAMES", "::1,localhost")]);
    let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &vars).unwrap();
    assert_eq!(server.web_base_url(), "https://[::1]");
    for (url, base) in [
        ("https://mon.example.net:443", "https://mon.example.net"),
        (
            "https://mon.example.net:8443/",
            "https://mon.example.net:8443",
        ),
        ("https://mon.example.net/mf/", "https://mon.example.net/mf"),
    ] {
        let vars = env(&[("MONITORFLOW_WEB_URL", url)]);
        let server: ServerConfig = parse_with_env(SERVER_MIN, path(), &vars).unwrap();
        assert_eq!(server.web_base_url(), base, "{url}");
    }
    for bad in ["http://mon", "https://u:p@mon", "https://mon/#x"] {
        let msg = err::<ServerConfig>(SERVER_MIN, &[("MONITORFLOW_WEB_URL", bad)]);
        assert!(msg.contains("web_url"), "{bad}: {msg}");
    }
}
