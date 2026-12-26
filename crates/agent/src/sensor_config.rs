//! The sensor configuration pushed by the server (ADR-0016): turning specs
//! into a [`Scheduler`] through a [`SensorFactory`], the channels between
//! the stream and the sensors task, and the copy kept in `data_dir`.
//!
//! A spec that cannot run (unknown kind, invalid name or interval, bad
//! parameters, duplicate, refused by this host) is reported in the
//! acknowledgement; the others run. Sensors are wrapped so that a
//! permanent error, which stops them (ADR-0012), and collections that keep
//! failing are reported too. Nothing here can stop the agent.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use monitorflow_common::config::{AgentSensorsConfig, ScriptArgs};
use monitorflow_common::proto::v1::{SensorConfig, SensorConfigAck, SensorSpec, SensorSpecError};
use monitorflow_plugin::manifest::CHECK_KIND;
use monitorflow_sensors::port::{PortTargets, PortTargetsError};
use monitorflow_sensors::registry::Local;
use monitorflow_sensors::{
    self as sensors, Sample, Scheduler, SchedulerOptions, Sensor, SensorError,
};
use prost::Message;
use tokio::sync::{mpsc, watch};

use crate::plugins::PluginChecks;

/// File in `data_dir` holding the last configuration received.
pub const FILE_NAME: &str = "sensor-config.pb";
/// Acknowledgements waiting for a stream. More are dropped: the server
/// sends the configuration after every Hello, and the agent acknowledges
/// it again.
const ACK_QUEUE: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FactoryError {
    #[error("unknown sensor kind `{0}`")]
    UnknownKind(String),
    /// Valid, but not allowed or not possible on this host, which can
    /// change: a script installed later (ADR-0024).
    #[error("{0}")]
    Refused(String),
    /// The kind exists but refuses this configuration, like a bad param.
    #[error("{0}")]
    Invalid(String),
}

impl FactoryError {
    fn down_kind(&self) -> DownKind {
        match self {
            Self::Refused(_) => DownKind::Refused,
            Self::UnknownKind(_) | Self::Invalid(_) => DownKind::Invalid,
        }
    }
}

/// Builds sensor implementations by kind. The agent uses [`Builtin`];
/// tests plug in fakes.
pub trait SensorFactory: Send + Sync + 'static {
    /// Takes what the whole configuration gives before its specs are
    /// built: the check plugins granted (ADR-0103).
    fn prepare(&self, _config: &SensorConfig) {}

    fn build(
        &self,
        kind: &str,
        config: &sensors::SensorConfig,
    ) -> Result<Arc<dyn Sensor>, FactoryError>;
}

/// The built-in sensors of [`sensors::registry`] (ADR-0015), within the
/// limits of the agent's own configuration (ADR-0024).
#[derive(Clone, Default)]
pub struct Builtin {
    local: Local,
    /// Runs sensors of kind `plugin`; without it they are refused.
    plugins: Option<Arc<PluginChecks>>,
}

impl Builtin {
    pub fn new(local: Local) -> Self {
        Self {
            local,
            plugins: None,
        }
    }

    /// The agent's `sensors.port_targets`, when it sets one.
    pub fn port_targets(&self) -> Option<&PortTargets> {
        self.local.port_targets.as_ref()
    }

    pub fn with_plugins(mut self, plugins: Arc<PluginChecks>) -> Self {
        self.plugins = Some(plugins);
        self
    }

    /// The limits set by the `[sensors]` section of the agent's config,
    /// with log positions saved under `data_dir` (ADR-0085).
    pub fn from_config(
        config: &AgentSensorsConfig,
        data_dir: &Path,
    ) -> Result<Self, PortTargetsError> {
        Ok(Self::new(Local {
            log_positions: Some(data_dir.join(LOG_POSITIONS_DIR)),
            ..local(config)?
        }))
    }
}

/// Where, under `data_dir`, the `log` sensor saves how far it read.
pub const LOG_POSITIONS_DIR: &str = "log-positions";

/// The registry's [`Local`] limits from the agent's configuration, without
/// saved log positions; an error for an unreadable `port_targets` entry.
pub fn local(config: &AgentSensorsConfig) -> Result<Local, PortTargetsError> {
    Ok(Local {
        script_dir: config.script_dir.clone(),
        script_args: config.script_args == ScriptArgs::Any,
        log_dirs: config.log_dirs.clone(),
        log_positions: None,
        event_channels: config.event_channels.clone(),
        port_targets: config
            .port_targets
            .as_deref()
            .map(PortTargets::parse)
            .transpose()?,
    })
}

impl SensorFactory for Builtin {
    fn prepare(&self, config: &SensorConfig) {
        if let Some(plugins) = &self.plugins {
            plugins.prepare(&config.plugins, config.plugin_set.as_ref());
        }
    }

    fn build(
        &self,
        kind: &str,
        config: &sensors::SensorConfig,
    ) -> Result<Arc<dyn Sensor>, FactoryError> {
        if kind == CHECK_KIND {
            return match &self.plugins {
                Some(plugins) => plugins.build(config),
                None => Err(FactoryError::Refused(
                    "this agent runs no plugin checks".into(),
                )),
            };
        }
        let built = if kind == monitorflow_webcheck::KIND {
            // Website checks within the same limits as port checks
            // (ADR-0111, ADR-0150).
            monitorflow_webcheck::build(&config.params, self.local.port_targets.as_ref())
        } else if monitorflow_apps::is_kind(kind) {
            // Application checks within the same limits (ADR-0183).
            let place = monitorflow_apps::Place::Agent(self.local.port_targets.as_ref());
            monitorflow_apps::build(kind, &config.params, place)
        } else {
            sensors::registry::build_local(kind, &config.params, &self.local)
        };
        built.map_err(|error| match error {
            sensors::BuildError::UnknownKind(kind) => FactoryError::UnknownKind(kind),
            refused @ sensors::BuildError::Refused { .. } => {
                FactoryError::Refused(refused.to_string())
            }
            other => FactoryError::Invalid(other.to_string()),
        })
    }
}

/// The scheduling part of a spec.
pub fn sensor_config(spec: &SensorSpec) -> sensors::SensorConfig {
    sensors::SensorConfig {
        name: spec.name.clone(),
        instance: spec.instance.clone(),
        interval: Duration::from_millis(spec.interval_ms),
        timeout: (spec.timeout_ms > 0).then(|| Duration::from_millis(spec.timeout_ms)),
        params: spec.params.clone().into_iter().collect(),
    }
}

/// Why a spec of the configuration is not running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownKind {
    /// Invalid on any host (name, interval, kind, parameters, duplicate):
    /// trying again cannot help.
    Invalid,
    /// Refused by this host's limits, which can change.
    Refused,
    /// Started, then stopped by a permanent error.
    Failed,
}

/// A spec that is not running, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Down {
    pub spec: SensorSpec,
    pub kind: DownKind,
    pub message: String,
}

impl Down {
    fn new(spec: &SensorSpec, kind: DownKind, message: String) -> Self {
        Self {
            spec: spec.clone(),
            kind,
            message,
        }
    }

    /// The factory's refusal of `spec`.
    pub fn refused(spec: &SensorSpec, error: FactoryError) -> Self {
        Self::new(spec, error.down_kind(), error.to_string())
    }

    /// `spec` stopped by the permanent error `message`.
    pub fn failed(spec: &SensorSpec, message: &str) -> Self {
        Self::new(
            spec,
            DownKind::Failed,
            format!("stopped by a permanent error: {message}"),
        )
    }

    /// Whether the host may now accept it.
    pub fn retryable(&self) -> bool {
        self.kind != DownKind::Invalid
    }

    /// As reported in the acknowledgement.
    pub fn error(&self) -> SensorSpecError {
        SensorSpecError {
            name: self.spec.name.clone(),
            instance: self.spec.instance.clone(),
            message: self.message.clone(),
        }
    }
}

/// What changed for a running sensor: the spec's name and instance, and
/// how it does now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub name: String,
    pub instance: String,
    pub health: Health,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Health {
    /// Stopped by a permanent error: the scheduler calls it no more.
    Stopped(String),
    /// Still running, but its collections keep failing, with this error.
    Failing(String),
    /// Its collections work again.
    Working,
}

/// Where [`watch`]ed sensors [`Report`]. Unbounded, but a sensor reports
/// at most once per collection, and only a change.
pub type Reports = mpsc::UnboundedSender<Report>;

/// Collections in a row that must fail before a sensor that worked is
/// reported: one busy file or slow answer is no news. One that never
/// worked is reported at once, as nothing else says why it has no value.
pub const FAILING_AFTER: u32 = 3;
/// With this interval or a longer one, a single failure is reported:
/// waiting for three would take a quarter of an hour, or days.
const SLOW_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// `sensor`, reporting to `reports` when it stops working and when it
/// works again.
pub fn watch(
    sensor: Arc<dyn Sensor>,
    config: &sensors::SensorConfig,
    reports: &Reports,
) -> Arc<dyn Sensor> {
    Arc::new(Watched {
        sensor,
        history: Arc::new(History {
            name: config.name.clone(),
            instance: config.instance.clone(),
            after: if config.interval >= SLOW_INTERVAL {
                1
            } else {
                FAILING_AFTER
            },
            reports: reports.clone(),
            state: Mutex::default(),
        }),
    })
}

struct Watched {
    sensor: Arc<dyn Sensor>,
    history: Arc<History>,
}

/// How the collections of one sensor went.
struct History {
    name: String,
    instance: String,
    after: u32,
    reports: Reports,
    state: Mutex<HistoryState>,
}

#[derive(Default)]
struct HistoryState {
    worked: bool,
    /// Failures in a row.
    failures: u32,
    /// The error last reported, until the sensor works.
    reported: Option<String>,
}

impl History {
    fn send(&self, health: Health) {
        // Closed only once the configuration was replaced.
        let _ = self.reports.send(Report {
            name: self.name.clone(),
            instance: self.instance.clone(),
            health,
        });
    }

    fn state(&self) -> std::sync::MutexGuard<'_, HistoryState> {
        // Plain assignments only: a panic leaves the state consistent.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn worked(&self) {
        let mut state = self.state();
        state.worked = true;
        state.failures = 0;
        if state.reported.take().is_some() {
            self.send(Health::Working);
        }
    }

    /// A new error replaces the reported one only every `after` failures,
    /// so a message that changes each time is not sent each time.
    fn failed(&self, message: String) {
        let mut state = self.state();
        state.failures = state.failures.saturating_add(1);
        let first = !state.worked && state.reported.is_none();
        if (first || state.failures.is_multiple_of(self.after))
            && state.reported.as_ref() != Some(&message)
        {
            state.reported = Some(message.clone());
            self.send(Health::Failing(message));
        }
    }
}

/// Reports a collection dropped before it ended: past its deadline when
/// the scheduler gave up on it, or by a panic. Dropped earlier, the
/// sensors are only being stopped.
struct Unfinished<'a> {
    history: &'a History,
    started: tokio::time::Instant,
    deadline: tokio::time::Instant,
    done: bool,
}

impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        if std::thread::panicking() {
            self.history
                .failed("the check failed unexpectedly; the agent's log has more".into());
        } else if tokio::time::Instant::now() >= self.deadline {
            let allowed = self.deadline.duration_since(self.started);
            self.history.failed(format!(
                "no answer within {} s",
                allowed.as_secs_f64().ceil()
            ));
        }
    }
}

#[async_trait::async_trait]
impl Sensor for Watched {
    async fn collect(&self, deadline: tokio::time::Instant) -> Result<Vec<Sample>, SensorError> {
        let mut unfinished = Unfinished {
            history: &self.history,
            started: tokio::time::Instant::now(),
            deadline,
            done: false,
        };
        let result = self.sensor.collect(deadline).await;
        unfinished.done = true;
        match &result {
            Ok(_) => self.history.worked(),
            Err(SensorError::Transient(message)) => self.history.failed(message.clone()),
            Err(error @ SensorError::Permanent(_)) => {
                self.history.send(Health::Stopped(error.to_string()));
            }
        }
        result
    }
}

/// `factory.build`, with a panic turned into an invalid spec: the specs
/// come from the server, and one that trips a bug must not take down the
/// sensors task and every other sensor with it.
pub fn guarded_build(
    factory: &dyn SensorFactory,
    kind: &str,
    config: &sensors::SensorConfig,
) -> Result<Arc<dyn Sensor>, FactoryError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| factory.build(kind, config)))
        .unwrap_or_else(|_| {
            tracing::error!(sensor = %config.name, kind, "building the sensor panicked");
            Err(FactoryError::Invalid(format!(
                "building a `{kind}` sensor failed unexpectedly"
            )))
        })
}

/// A scheduler for the specs that can run, reporting to `reports` when one
/// stops working, and why the others cannot.
pub fn build(
    config: &SensorConfig,
    factory: &dyn SensorFactory,
    options: SchedulerOptions,
    reports: &Reports,
) -> (Scheduler, Vec<Down>) {
    let mut scheduler = Scheduler::new(options);
    let mut down = Vec::new();
    factory.prepare(config);
    for spec in &config.sensors {
        let sensor_config = sensor_config(spec);
        // Validate before the factory sees it; `add` checks duplicates.
        let added = sensor_config
            .validate()
            .map_err(|e| (DownKind::Invalid, e.to_string()))
            .and_then(|()| {
                guarded_build(factory, &spec.kind, &sensor_config)
                    .map_err(|e| (e.down_kind(), e.to_string()))
            })
            .and_then(|sensor| {
                let sensor = watch(sensor, &sensor_config, reports);
                scheduler
                    .add(sensor_config, sensor)
                    .map_err(|e| (DownKind::Invalid, e.to_string()))
            });
        if let Err((kind, message)) = added {
            down.push(Down::new(spec, kind, message));
        }
    }
    (scheduler, down)
}

/// The stream's side: configurations go down, acknowledgements come up.
pub struct StreamEnd {
    pub configs: watch::Sender<Option<SensorConfig>>,
    pub acks: mpsc::Receiver<SensorConfigAck>,
}

/// The sensors task's side. Only the latest configuration matters, hence
/// a watch channel.
pub struct SensorsEnd {
    pub configs: watch::Receiver<Option<SensorConfig>>,
    pub acks: mpsc::Sender<SensorConfigAck>,
}

pub fn link() -> (StreamEnd, SensorsEnd) {
    let (configs_tx, configs_rx) = watch::channel(None);
    let (acks_tx, acks_rx) = mpsc::channel(ACK_QUEUE);
    (
        StreamEnd {
            configs: configs_tx,
            acks: acks_rx,
        },
        SensorsEnd {
            configs: configs_rx,
            acks: acks_tx,
        },
    )
}

/// The last configuration received, kept so the agent monitors from
/// start-up even when the upstream is unreachable. Stored as the protobuf
/// message itself.
#[derive(Debug, Clone)]
pub struct ConfigFile {
    path: PathBuf,
}

impl ConfigFile {
    pub fn in_dir(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join(FILE_NAME),
        }
    }

    /// `None` when missing or unreadable; an unreadable file is logged and
    /// replaced by the next configuration.
    pub async fn load(&self) -> Option<SensorConfig> {
        let bytes = match tokio::fs::read(&self.path).await {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
            Err(error) => {
                tracing::warn!(path = %self.path.display(), %error, "cannot read the saved sensor configuration");
                return None;
            }
        };
        match SensorConfig::decode(bytes.as_slice()) {
            Ok(config) => Some(config),
            Err(error) => {
                tracing::warn!(path = %self.path.display(), %error, "ignoring a corrupt saved sensor configuration");
                None
            }
        }
    }

    /// Writes a temporary file and renames it, so a crash leaves the old
    /// or the new configuration, never half of one. Readable by the
    /// agent's user only on Unix: a website check may carry a password
    /// (ADR-0150).
    pub async fn save(&self, config: &SensorConfig) -> io::Result<()> {
        use tokio::io::AsyncWriteExt;
        if let Some(dir) = self.path.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        let tmp = self.path.with_extension("pb.tmp");
        let _ = tokio::fs::remove_file(&tmp).await;
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&tmp).await?;
        file.write_all(&config.encode_to_vec()).await?;
        file.flush().await?;
        drop(file);
        tokio::fs::rename(&tmp, &self.path).await
    }
}

#[cfg(test)]
mod tests {
    use monitorflow_sensors::testing::FakeSensor;

    use super::*;

    /// Knows the kind `fake`; refuses a `fail` param.
    struct Fakes;

    impl SensorFactory for Fakes {
        fn build(
            &self,
            kind: &str,
            config: &sensors::SensorConfig,
        ) -> Result<Arc<dyn Sensor>, FactoryError> {
            match kind {
                "fake" if config.params.contains_key("fail") => {
                    Err(FactoryError::Invalid("told to fail".into()))
                }
                "fake" if config.params.contains_key("panic") => panic!("told to panic"),
                "fake" => Ok(Arc::new(FakeSensor::new())),
                other => Err(FactoryError::UnknownKind(other.into())),
            }
        }
    }

    fn spec(kind: &str, name: &str, interval_ms: u64) -> SensorSpec {
        SensorSpec {
            kind: kind.into(),
            name: name.into(),
            interval_ms,
            ..SensorSpec::default()
        }
    }

    #[test]
    fn specs_become_scheduler_configs() {
        let mut spec = spec("port", "port", 10_000);
        spec.params.insert("port".into(), "22".into());
        let config = sensor_config(&spec);
        assert_eq!(config.interval, Duration::from_secs(10));
        assert_eq!(config.timeout, None);
        assert_eq!(config.params["port"], "22");
        spec.timeout_ms = 2_000;
        assert_eq!(sensor_config(&spec).timeout, Some(Duration::from_secs(2)));
    }

    #[test]
    fn invalid_specs_are_reported_and_the_others_run() {
        let mut bad_param = spec("fake", "bad_param", 10_000);
        bad_param.params.insert("fail".into(), "1".into());
        let config = SensorConfig {
            plugins: Vec::new(),
            plugin_set: None,
            revision: 3,
            sensors: vec![
                spec("fake", "good", 10_000),
                spec("cpu", "cpu", 60_000),
                spec("fake", "Bad-Name", 10_000),
                spec("fake", "too_fast", 10),
                bad_param,
                spec("fake", "good", 20_000),
            ],
        };
        let (failures, _) = mpsc::unbounded_channel();
        let (scheduler, errors) = build(&config, &Fakes, SchedulerOptions::default(), &failures);
        assert_eq!(scheduler.len(), 1);
        let refused: Vec<_> = errors.iter().map(|e| e.spec.name.as_str()).collect();
        assert_eq!(
            refused,
            ["cpu", "Bad-Name", "too_fast", "bad_param", "good"]
        );
        assert!(errors.iter().all(|e| e.kind == DownKind::Invalid));
        assert!(
            errors[0].message.contains("unknown sensor kind `cpu`"),
            "{errors:?}"
        );
        assert!(errors[3].message.contains("told to fail"), "{errors:?}");
        assert!(errors[4].message.contains("twice"), "{errors:?}");
    }

    #[test]
    fn a_panicking_build_is_reported_and_the_others_run() {
        let mut panics = spec("fake", "panics", 10_000);
        panics.params.insert("panic".into(), "1".into());
        let config = SensorConfig {
            plugins: Vec::new(),
            plugin_set: None,
            revision: 1,
            sensors: vec![panics, spec("fake", "good", 10_000)],
        };
        let (failures, _) = mpsc::unbounded_channel();
        let (scheduler, errors) = build(&config, &Fakes, SchedulerOptions::default(), &failures);
        assert_eq!(scheduler.len(), 1);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].spec.name, "panics");
        assert_eq!(errors[0].kind, DownKind::Invalid);
        assert!(errors[0].message.contains("unexpectedly"), "{errors:?}");
    }

    // The Linux kinds; Windows refuses them until it has its own.
    #[cfg(unix)]
    #[test]
    fn builtin_builds_the_registry_kinds() {
        let mut config = sensors::SensorConfig::new("cpu", Duration::from_secs(60));
        // Every parameter a kind requires; the others ignore none of them.
        let scripts = tempfile::tempdir().unwrap();
        std::fs::write(scripts.path().join("check"), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(
            scripts.path().join("check"),
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        let builtin = Builtin::from_config(
            &AgentSensorsConfig {
                script_dir: scripts.path().into(),
                log_dirs: vec![scripts.path().into()],
                ..AgentSensorsConfig::default()
            },
            scripts.path(),
        )
        .unwrap();
        let log = format!("{}/app.log", scripts.path().display());
        let required: [(&str, &[(&str, &str)]); 4] = [
            ("log", &[("path", &log), ("pattern", "error")]),
            ("port", &[("port", "22")]),
            ("script", &[("script", "check")]),
            ("systemd", &[("units", "ssh")]),
        ];
        // `eventlog` and `windows_service` are refused off Windows, probe
        // kinds everywhere (ADR-0148).
        let kinds = sensors::registry::KINDS.iter();
        let probe = |k: &&&str| sensors::registry::PROBE_KINDS.contains(k);
        for kind in kinds.filter(|k| sensors::registry::supported(k) && !probe(k)) {
            let mut config = config.clone();
            let pairs = required.iter().find(|(k, _)| k == kind);
            for (name, value) in pairs.map_or(&[][..], |(_, p)| p) {
                config.params.insert(name.to_string(), value.to_string());
            }
            assert!(builtin.build(kind, &config).is_ok(), "{kind}");
        }
        // Application checks run here, within the port targets.
        // Kubernetes and Proxmox Backup Server are a probe's alone; restic and borg need their
        // repository, Veeam its account; Windows Server Backup is on Windows only, Veeam
        // Agent for Linux on Unix only.
        let here = |k: &&&str| {
            (cfg!(unix) || **k != monitorflow_apps::DOCKER)
                && (cfg!(unix) || **k != monitorflow_apps::VEEAM_AGENT)
                && (cfg!(windows) || **k != monitorflow_apps::WINDOWS_BACKUP)
                && **k != monitorflow_apps::KUBERNETES
                && **k != monitorflow_apps::RESTIC
                && **k != monitorflow_apps::BORG
                && **k != monitorflow_apps::PBS
                && **k != monitorflow_apps::VEEAM
        };
        for kind in monitorflow_apps::KINDS.iter().filter(here) {
            assert!(builtin.build(kind, &config).is_ok(), "{kind}");
        }
        let mut restic = config.clone();
        restic
            .params
            .insert("repository".into(), "/srv/restic".into());
        restic.params.insert("password".into(), "secret".into());
        assert_eq!(
            builtin.build(monitorflow_apps::RESTIC, &restic).is_ok(),
            cfg!(unix)
        );
        let mut borg = config.clone();
        borg.params.insert("repository".into(), "/srv/borg".into());
        assert_eq!(
            builtin.build(monitorflow_apps::BORG, &borg).is_ok(),
            cfg!(unix)
        );
        assert!(builtin
            .build(monitorflow_apps::KUBERNETES, &config)
            .is_err());
        assert!(builtin.build(monitorflow_apps::PBS, &config).is_err());
        let mut veeam = config.clone();
        veeam.params.insert("user".into(), "monitor".into());
        veeam.params.insert("password".into(), "secret".into());
        assert!(builtin.build(monitorflow_apps::VEEAM, &veeam).is_ok());
        let mut ping = config.clone();
        ping.params.insert("host".into(), "192.0.2.1".into());
        let error = builtin.build("ping", &ping).err().unwrap();
        assert!(
            matches!(&error, FactoryError::Refused(m) if m.contains("from a probe")),
            "{error}"
        );
        // Valid for the server, refused by this host's limits.
        let mut missing = config.clone();
        missing.params.insert("script".into(), "missing".into());
        let error = builtin.build("script", &missing).err().unwrap();
        assert!(
            matches!(&error, FactoryError::Refused(m) if m.contains("refused by this agent") && m.contains("not installed")),
            "{error}"
        );
        let mut website = config.clone();
        website
            .params
            .insert("url".into(), "https://example.com/".into());
        assert!(builtin.build("http", &website).is_ok());
        let limited = Builtin::new(
            local(&AgentSensorsConfig {
                port_targets: Some(vec!["10.0.0.0/8:22".into()]),
                ..AgentSensorsConfig::default()
            })
            .unwrap(),
        );
        let error = limited.build("http", &website).err().unwrap();
        assert!(
            matches!(&error, FactoryError::Refused(m) if m.contains("port_targets")),
            "{error}"
        );
        website.params.insert("url".into(), "ftp://x".into());
        assert!(matches!(
            builtin.build("http", &website),
            Err(FactoryError::Invalid(_))
        ));
        let builtin = Builtin::default();
        assert_eq!(
            builtin.build("gpu", &config).err(),
            Some(FactoryError::UnknownKind("gpu".into()))
        );
        config.params.insert("per_cores".into(), "true".into());
        let error = builtin.build("cpu", &config).err().unwrap();
        assert!(
            matches!(&error, FactoryError::Invalid(m) if m.contains("per_cores")),
            "{error}"
        );
    }

    #[test]
    fn port_targets_are_parsed_once_at_start_up() {
        let mut config = AgentSensorsConfig::default();
        assert_eq!(local(&config).unwrap().port_targets, None);
        config.port_targets = Some(vec!["10.0.0.0/8:22".into()]);
        let builtin = Builtin::new(local(&config).unwrap());
        let mut port = sensors::SensorConfig::new("port", Duration::from_secs(60));
        port.params.insert("host".into(), "10.0.0.5".into());
        port.params.insert("port".into(), "22".into());
        assert!(builtin.build("port", &port).is_ok());
        port.params.insert("host".into(), "169.254.169.254".into());
        let error = builtin.build("port", &port).err().unwrap();
        assert!(
            matches!(&error, FactoryError::Refused(m) if m.contains("sensors.port_targets")),
            "{error}"
        );
        config.port_targets = Some(vec!["10.0.0.1/8".into()]);
        let error = local(&config).unwrap_err().to_string();
        assert!(error.contains("10.0.0.0/8"), "{error}");
    }

    #[test]
    fn only_host_refusals_and_failures_are_retried() {
        let spec = spec("script", "backup", 60_000);
        let refused = Down::refused(&spec, FactoryError::Refused("not installed".into()));
        assert_eq!(refused.kind, DownKind::Refused);
        assert!(refused.retryable());
        let invalid = Down::refused(&spec, FactoryError::Invalid("bad".into()));
        assert!(!invalid.retryable());
        assert!(!Down::refused(&spec, FactoryError::UnknownKind("x".into())).retryable());
        let failed = Down::failed(&spec, "gone");
        assert!(failed.retryable());
        assert_eq!(failed.error().message, "stopped by a permanent error: gone");
        assert_eq!(failed.error().name, "backup");
    }

    /// A watched `fake` sensor every `interval` seconds, and its reports.
    fn watched(fake: FakeSensor, interval: u64) -> (Arc<dyn Sensor>, impl FnMut() -> Vec<Health>) {
        let (reports, mut reported) = mpsc::unbounded_channel();
        let mut config = sensors::SensorConfig::new("flaky", Duration::from_secs(interval));
        config.instance = "a".into();
        let sensor = watch(Arc::new(fake), &config, &reports);
        let take = move || {
            let mut all = Vec::new();
            while let Ok(report) = reported.try_recv() {
                assert_eq!((&*report.name, &*report.instance), ("flaky", "a"));
                all.push(report.health);
            }
            all
        };
        (sensor, take)
    }

    fn busy(why: &str) -> monitorflow_sensors::testing::Step {
        monitorflow_sensors::testing::Step::Fail(SensorError::Transient(why.into()))
    }

    async fn collect(sensor: &Arc<dyn Sensor>) {
        let _ = sensor
            .collect(tokio::time::Instant::now() + Duration::from_secs(1))
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_sensor_that_worked_is_reported_after_failures_in_a_row() {
        // Works, fails twice, works, fails four times, then works.
        let mut fake = FakeSensor::new();
        for call in [1, 2, 4, 5, 6, 7] {
            fake = fake.on_call(call, busy(&format!("busy {call}")));
        }
        let (sensor, mut reported) = watched(fake, 10);
        for _ in 0..6 {
            collect(&sensor).await;
        }
        assert!(reported().is_empty());
        collect(&sensor).await;
        assert_eq!(reported(), [Health::Failing("busy 6".into())]);
        // Another message is not worth a report each time.
        collect(&sensor).await;
        assert!(reported().is_empty());
        collect(&sensor).await;
        assert_eq!(reported(), [Health::Working]);
        collect(&sensor).await;
        assert!(reported().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_sensor_that_never_worked_or_runs_rarely_is_reported_at_once() {
        let (sensor, mut reported) = watched(FakeSensor::new().always(busy("odd output")), 10);
        for _ in 0..4 {
            collect(&sensor).await;
        }
        assert_eq!(reported(), [Health::Failing("odd output".into())]);

        let (sensor, mut reported) = watched(FakeSensor::new().on_call(1, busy("slow")), 3_600);
        collect(&sensor).await;
        assert!(reported().is_empty());
        collect(&sensor).await;
        assert_eq!(reported(), [Health::Failing("slow".into())]);
    }

    #[tokio::test(start_paused = true)]
    async fn permanent_errors_and_unfinished_collections_are_reported() {
        use monitorflow_sensors::testing::Step;
        let gone = Step::Fail(SensorError::Permanent("gone".into()));
        let (sensor, mut reported) = watched(FakeSensor::new().always(gone), 10);
        collect(&sensor).await;
        assert_eq!(reported(), [Health::Stopped("gone".into())]);

        let (sensor, mut reported) =
            watched(FakeSensor::new().with_delay(Duration::from_secs(9)), 10);
        // Stopped before its deadline, like on a new configuration.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        let early = tokio::time::timeout(Duration::from_secs(1), sensor.collect(deadline));
        assert!(early.await.is_err());
        assert!(reported().is_empty());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        assert!(tokio::time::timeout_at(deadline, sensor.collect(deadline))
            .await
            .is_err());
        assert_eq!(reported(), [Health::Failing("no answer within 2 s".into())]);

        let (sensor, mut reported) = watched(FakeSensor::new().always(Step::Panic), 10);
        let run = sensor.clone();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        assert!(tokio::spawn(async move { run.collect(deadline).await })
            .await
            .is_err());
        assert!(matches!(&reported()[..], [Health::Failing(why)] if why.contains("unexpectedly")));
    }

    #[tokio::test]
    async fn the_file_round_trips_and_tolerates_garbage() {
        let dir = tempfile::tempdir().unwrap();
        let file = ConfigFile::in_dir(&dir.path().join("sub"));
        assert_eq!(file.load().await, None);
        let config = SensorConfig {
            plugins: Vec::new(),
            plugin_set: None,
            revision: 9,
            sensors: vec![spec("fake", "good", 10_000)],
        };
        file.save(&config).await.unwrap();
        file.save(&config).await.unwrap();
        assert_eq!(file.load().await, Some(config));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.path().join("sub").join(FILE_NAME);
            let mode = std::fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::write(dir.path().join("sub").join(FILE_NAME), b"\xff\xff\xff").unwrap();
        assert_eq!(file.load().await, None);
    }
}
