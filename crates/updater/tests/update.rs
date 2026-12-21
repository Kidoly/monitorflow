//! The updater's flow (ADR-0056) against a fake Docker host and real
//! signed release directories, served from disk or over HTTP.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use jiff::SignedDuration;
use monitorflow_common::release::{sha256, PublicKey, Version};
use monitorflow_common::server_update::backup::{
    file_name, BackupKind, BackupState, Manifest, BACKUP_REQUEST_FILE, DATABASE, FORMAT, KEEP,
    MANIFEST,
};
use monitorflow_common::server_update::database::{DatabaseUpgrade, DatabaseUpgradeState};
use monitorflow_common::server_update::retention::RetentionRequest;
use monitorflow_common::server_update::{
    ImageRef, Request, Status, UpdateRun, UpdateState, REQUEST_FILE, STATUS_FILE,
};
use monitorflow_common::time::Timestamp;
use monitorflow_updater::backup::Owner;
use monitorflow_updater::compose_file;
use monitorflow_updater::database::{Current, Location, Planned};
use monitorflow_updater::env_file::{EnvFile, Pins};
use monitorflow_updater::host::{Host, HostError};
use monitorflow_updater::source::{self, Source};
use monitorflow_updater::update::{Reporter, Updater, COMMAND_LINE};
use monitorflow_updater::{restore, take_backup_request, take_request, INBOX};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use tempfile::TempDir;

const BROKEN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn digest(version: &str) -> String {
    let hex: String = sha256(version.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    hex
}

fn image(name: &str, version: &str) -> String {
    format!(
        "registry.test/monitorflow-{name}@sha256:{}",
        digest(version)
    )
}

fn v(text: &str) -> Version {
    text.parse().unwrap()
}

struct Signer(Ed25519KeyPair);

impl Signer {
    fn new() -> Self {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        Self(Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap())
    }

    fn public(&self) -> PublicKey {
        let mut der = vec![
            0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
        ];
        der.extend_from_slice(self.0.public_key().as_ref());
        PublicKey::from_spki(&der).unwrap()
    }

    /// A release directory of `version`; `server` overrides its server
    /// image.
    fn release(&self, version: &str, server: Option<String>) -> TempDir {
        let dir = TempDir::new().unwrap();
        let images = format!(
            r#"{{"version": "{version}", "images": {{"server": "{}", "web": "{}", "updater": "{}", "mirror": "{}"}}}}"#,
            server.unwrap_or(image("server", version)),
            image("web", version),
            image("updater", version),
            image("mirror", version)
        );
        let files: [(&str, Vec<u8>); 4] = [
            ("VERSION", format!("{version}\n").into_bytes()),
            ("images.json", images.into_bytes()),
            ("monitorflow-agent-linux-x86_64", b"agent".to_vec()),
            ("install.sh", b"#!/bin/sh\n".to_vec()),
        ];
        let mut sums = String::new();
        for (name, bytes) in &files {
            std::fs::write(dir.path().join(name), bytes).unwrap();
            let hex: String = sha256(bytes).iter().map(|b| format!("{b:02x}")).collect();
            sums.push_str(&format!("{hex}  {name}\n"));
        }
        std::fs::write(dir.path().join("SHA256SUMS"), &sums).unwrap();
        std::fs::write(
            dir.path().join("SHA256SUMS.sig"),
            self.0.sign(sums.as_bytes()).as_ref(),
        )
        .unwrap();
        dir
    }
}

/// A Docker host in memory: the server's version follows the image pinned
/// in `.env` when it is recreated.
struct FakeHost {
    env: PathBuf,
    state: Mutex<HostState>,
}

#[derive(Default)]
struct HostState {
    version: String,
    migration: i64,
    pulled: Vec<String>,
    imported: Vec<PathBuf>,
    replaced: bool,
    /// The new server applies a migration when it starts.
    migrates: bool,
    /// The new server starts but reports this version.
    reports: Option<String>,
    /// The running server answers this version, whatever its image is.
    claims: Option<String>,
    /// Recreation never returns, as when the updater is killed.
    hangs: bool,
    /// `pg_dump` fails.
    dump_fails: bool,
    /// The migration step of the new image fails.
    migrate_fails: bool,
    /// The next recreation of the stores fails.
    stores_fail: bool,
    /// The next check of the stores fails.
    check_fails: bool,
    /// What a restore loaded, and what it stopped and started.
    restored: Option<Vec<u8>>,
    calls: Vec<&'static str>,
    /// The PostgreSQL that runs (ADR-0196).
    pg: Option<Pg>,
    /// What the release's compose file runs, and the previous one.
    pg_of_release: Option<Pg>,
    pg_of_previous: Option<Pg>,
    /// The rows of each table, in each volume's database.
    volumes: BTreeMap<String, Rows>,
    /// Free disk bytes and the size of the databases.
    space: (u64, u64),
    /// The restore fails, or loses one row.
    restore_fails: bool,
    restore_loses_a_row: bool,
    /// The restore never returns, as when the updater is killed.
    restore_hangs: bool,
    /// The server's role may log in.
    app_login: bool,
}

type Rows = BTreeMap<String, u64>;

/// A PostgreSQL major version on a volume.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pg {
    major: u32,
    volume: String,
}

fn pg(major: u32, volume: &str) -> Pg {
    Pg {
        major,
        volume: volume.into(),
    }
}

impl FakeHost {
    fn new(env: &Path, version: &str) -> Self {
        Self {
            env: env.to_owned(),
            state: Mutex::new(HostState {
                version: version.into(),
                migration: 20261031090000,
                space: (100_000_000_000, 1_000_000_000),
                app_login: true,
                ..HostState::default()
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, HostState> {
        self.state.lock().unwrap()
    }

    /// PostgreSQL `from` runs on a volume holding `rows`; the release's
    /// compose file runs `to`.
    fn postgres(&self, from: Pg, rows: &[(&str, u64)], to: Pg) {
        let mut state = self.state();
        state.volumes.insert(
            from.volume.clone(),
            rows.iter().map(|(t, n)| ((*t).to_owned(), *n)).collect(),
        );
        state.pg_of_previous = Some(from.clone());
        state.pg = Some(from);
        state.pg_of_release = Some(to);
    }

    /// What the compose file in place runs: ComposeDirs writes the
    /// release's with "tls" in it.
    fn planned(&self, state: &HostState) -> Option<Pg> {
        let deploy = self.env.parent().unwrap().join("docker-compose.yml");
        let release = std::fs::read_to_string(deploy).is_ok_and(|text| text.contains("tls"));
        if release {
            state.pg_of_release.clone()
        } else {
            state.pg_of_previous.clone()
        }
    }

    /// `up` of PostgreSQL with the compose file in place.
    fn start_planned(&self, state: &mut HostState) {
        if let Some(planned) = self.planned(state) {
            state.volumes.entry(planned.volume.clone()).or_default();
            state.pg = Some(planned);
        }
    }
}

#[async_trait]
impl Host for FakeHost {
    async fn server_version(&self) -> Result<Version, HostError> {
        let state = self.state();
        Ok(v(state.claims.as_ref().unwrap_or(&state.version)))
    }

    async fn pull(&self, image: &ImageRef) -> Result<(), HostError> {
        self.state().pulled.push(image.to_string());
        Ok(())
    }

    async fn latest_migration(&self) -> Result<i64, HostError> {
        Ok(self.state().migration)
    }

    async fn dump_database(&self, dest: &Path) -> Result<(), HostError> {
        let state = self.state();
        if state.dump_fails {
            return Err(HostError("pg_dump: connection refused".into()));
        }
        // The rows, after the magic, when a PostgreSQL is modelled.
        let mut bytes = b"PGDMP".to_vec();
        if let Some(pg) = &state.pg {
            bytes.extend(serde_json::to_vec(&state.volumes[&pg.volume]).unwrap());
        }
        std::fs::write(dest, bytes).map_err(|e| HostError(e.to_string()))
    }

    async fn migrate(&self) -> Result<(), HostError> {
        let mut state = self.state();
        state.calls.push("migrate");
        if state.migrate_fails {
            return Err(HostError("db-migrate exited with code 1".into()));
        }
        Ok(())
    }

    async fn recreate(&self) -> Result<(), HostError> {
        self.state().calls.push("recreate");
        if self.state().hangs {
            std::future::pending::<()>().await;
        }
        let pins = EnvFile::new(self.env.clone()).pins().unwrap();
        let mut state = self.state();
        match pins.server {
            None => state.version = "0.1.0".into(),
            Some(server) if server.ends_with(BROKEN) => {
                if state.migrates {
                    state.migration += 1;
                }
                return Err(HostError("server is unhealthy".into()));
            }
            Some(server) => {
                let version = ["0.2.0", "0.3.0"]
                    .into_iter()
                    .find(|v| server == image("server", v))
                    .expect("a known image");
                if state.migrates && version != "0.1.0" {
                    state.migration += 1;
                }
                state.version = state.reports.clone().unwrap_or(version.into());
            }
        }
        Ok(())
    }

    async fn import_agent_release(&self, dir: &Path) -> Result<(), HostError> {
        self.state().imported.push(dir.to_owned());
        Ok(())
    }

    async fn replace_updater(&self) -> Result<(), HostError> {
        self.state().replaced = true;
        Ok(())
    }

    async fn image_version(&self) -> Result<Version, HostError> {
        Ok(v(&self.state().version))
    }

    async fn stop_server(&self) -> Result<(), HostError> {
        self.state().calls.push("stop");
        Ok(())
    }

    async fn restore_database(&self, dump: &Path) -> Result<(), HostError> {
        let bytes = std::fs::read(dump).map_err(|e| HostError(e.to_string()))?;
        let hangs = {
            let mut state = self.state();
            state.calls.push("restore");
            self.start_planned(&mut state);
            state.restore_hangs
        };
        if hangs {
            std::future::pending::<()>().await;
        }
        let mut state = self.state();
        if state.restore_fails {
            return Err(HostError(
                "pg_restore: error: relation \"sites\" does not exist".into(),
            ));
        }
        if let (Some(pg), Some(rows)) = (state.pg.clone(), bytes.get(5..).filter(|r| !r.is_empty()))
        {
            let mut rows: Rows = serde_json::from_slice(rows).unwrap();
            if state.restore_loses_a_row {
                *rows.values_mut().next().unwrap() -= 1;
            }
            state.volumes.insert(pg.volume, rows);
        }
        state.restored = Some(bytes);
        Ok(())
    }

    async fn start_all(&self) -> Result<(), HostError> {
        self.state().calls.push("start");
        Ok(())
    }

    async fn recreate_stores(&self) -> Result<(), HostError> {
        let mut state = self.state();
        state.calls.push("stores");
        if std::mem::take(&mut state.stores_fail) {
            return Err(HostError("the stores did not start".into()));
        }
        Ok(())
    }

    async fn apply_compose(&self) -> Result<(), HostError> {
        let mut state = self.state();
        state.calls.push("apply");
        self.start_planned(&mut state);
        Ok(())
    }

    async fn check_stores(&self) -> Result<(), HostError> {
        let mut state = self.state();
        state.calls.push("check");
        if std::mem::take(&mut state.check_fails) {
            return Err(HostError("VictoriaMetrics does not answer".into()));
        }
        Ok(())
    }

    async fn postgres_current(&self) -> Result<Option<Current>, HostError> {
        Ok(self.state().pg.clone().map(|pg| Current {
            major: pg.major,
            location: Location::Volume(pg.volume),
        }))
    }

    async fn postgres_planned(&self) -> Result<Option<Planned>, HostError> {
        let state = self.state();
        Ok(self.planned(&state).map(|pg| Planned {
            major: pg.major,
            location: Location::Volume(pg.volume),
        }))
    }

    async fn volume_exists(&self, name: &str) -> Result<bool, HostError> {
        Ok(self.state().volumes.contains_key(name))
    }

    async fn remove_volume(&self, name: &str) -> Result<(), HostError> {
        let mut state = self.state();
        state.calls.push("remove volume");
        if state.pg.as_ref().is_some_and(|pg| pg.volume == name) {
            return Err(HostError("volume is in use".into()));
        }
        state.volumes.remove(name);
        Ok(())
    }

    async fn database_space(&self) -> Result<(u64, u64), HostError> {
        Ok(self.state().space)
    }

    async fn table_rows(&self) -> Result<BTreeMap<String, u64>, HostError> {
        let state = self.state();
        let pg = state
            .pg
            .as_ref()
            .ok_or(HostError("PostgreSQL does not run".into()))?;
        Ok(state.volumes[&pg.volume].clone())
    }

    async fn server_role_login(&self, allowed: bool) -> Result<(), HostError> {
        let mut state = self.state();
        state.calls.push(if allowed { "login" } else { "no login" });
        state.app_login = allowed;
        Ok(())
    }

    async fn remove_postgres(&self) -> Result<(), HostError> {
        let mut state = self.state();
        state.calls.push("remove postgres");
        state.pg = None;
        Ok(())
    }

    async fn start_postgres(&self) -> Result<(), HostError> {
        let mut state = self.state();
        state.calls.push("start postgres");
        self.start_planned(&mut state);
        Ok(())
    }

    async fn database_version(&self) -> Result<String, HostError> {
        let state = self.state();
        let pg = state
            .pg
            .as_ref()
            .ok_or(HostError("PostgreSQL does not run".into()))?;
        Ok(format!("{}.0", pg.major))
    }
}

/// The volumes and the project's `.env`.
struct Volumes {
    _root: TempDir,
    update: PathBuf,
    state: PathBuf,
    backups: PathBuf,
    serverdata: PathBuf,
    env: PathBuf,
}

impl Volumes {
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        let dir = |name: &str| {
            let path = root.path().join(name);
            std::fs::create_dir_all(&path).unwrap();
            path
        };
        let (update, state, backups, deploy) =
            (dir("update"), dir("state"), dir("backups"), dir("deploy"));
        let serverdata = dir("serverdata");
        std::fs::create_dir_all(serverdata.join("ca")).unwrap();
        std::fs::write(serverdata.join("ca/ca-key.pem"), "secret").unwrap();
        // The key of the secrets stored in the database (ADR-0125).
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::create_dir_all(serverdata.join("secrets")).unwrap();
            let keys = serverdata.join("secrets/keys");
            std::fs::write(&keys, "key").unwrap();
            std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        std::fs::create_dir_all(serverdata.join("mirrors/aptly/pool")).unwrap();
        std::fs::write(serverdata.join("mirrors/aptly/pool/big.deb"), "deb").unwrap();
        std::fs::create_dir_all(serverdata.join("mirrors/gnupg")).unwrap();
        std::fs::write(serverdata.join("mirrors/gnupg/key"), "gpg").unwrap();
        let env = deploy.join(".env");
        std::fs::write(&env, "DOMAIN=mf.test\nPOSTGRES_PASSWORD=x\n").unwrap();
        Self {
            update,
            state,
            backups,
            serverdata,
            env,
            _root: root,
        }
    }

    fn updater<'a>(&self, host: &'a FakeHost, source: &'a dyn Source) -> Updater<'a> {
        Updater {
            host,
            source,
            env: EnvFile::new(self.env.clone()),
            update_dir: self.update.clone(),
            server_update_dir: "/var/lib/monitorflow/update".into(),
            state_dir: self.state.clone(),
            backup_dir: self.backups.clone(),
            serverdata_dir: self.serverdata.clone(),
            reporter: Reporter::open(&self.update),
        }
    }

    fn pins(&self) -> Pins {
        EnvFile::new(self.env.clone()).pins().unwrap()
    }

    fn status(&self) -> Status {
        serde_json::from_slice(&std::fs::read(self.update.join(STATUS_FILE)).unwrap()).unwrap()
    }

    /// Who owns the server data here: the user running the tests.
    fn owner(&self) -> Owner {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(&self.serverdata).unwrap();
        Owner {
            uid: meta.uid(),
            gid: meta.gid(),
        }
    }

    fn backups(&self) -> Vec<String> {
        std::fs::read_dir(&self.backups)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect()
    }
}

fn request(version: &str) -> Request {
    Request {
        id: "r1".into(),
        version: version.into(),
        requested_by: "admin".into(),
        requested_at: Timestamp::now(),
    }
}

fn dir_source(release: &TempDir, key: PublicKey) -> source::Dir {
    source::Dir {
        dir: release.path().to_owned(),
        keys: vec![key],
    }
}

#[tokio::test]
async fn updates_to_a_signed_release_after_a_backup() {
    let signer = Signer::new();
    let release = signer.release("0.2.0", None);
    let volumes = Volumes::new();
    let host = FakeHost::new(&volumes.env, "0.1.0");
    let source = dir_source(&release, signer.public());
    let mut updater = volumes.updater(&host, &source);

    assert_eq!(
        updater.update(&request("0.2.0"), &v("0.2.0")).await,
        UpdateState::Succeeded
    );

    assert_eq!(host.state().version, "0.2.0");
    let pins = volumes.pins();
    assert_eq!(
        pins.server.as_deref(),
        Some(image("server", "0.2.0").as_str())
    );
    assert_eq!(
        pins.updater.as_deref(),
        Some(image("updater", "0.2.0").as_str())
    );
    assert!(std::fs::read_to_string(&volumes.env)
        .unwrap()
        .starts_with("DOMAIN=mf.test\n"));
    assert_eq!(
        pins.mirror.as_deref(),
        Some(image("mirror", "0.2.0").as_str())
    );
    assert_eq!(host.state().pulled.len(), 4);
    // The agent release went through the server's import, from the path
    // the server container sees, then the staging copy was removed.
    assert_eq!(
        host.state().imported,
        [PathBuf::from("/var/lib/monitorflow/update/release/0.2.0")]
    );
    assert!(!volumes.update.join("release/0.2.0").exists());
    assert!(host.state().replaced, "the updater replaces itself");
    // The new image migrates as the owner before the server restarts on
    // its own role (ADR-0109).
    assert_eq!(host.state().calls, ["migrate", "recreate"]);

    let backups = volumes.backups();
    assert_eq!(backups.len(), 1, "{backups:?}");
    assert!(
        backups[0].starts_with("monitorflow-backup-") && backups[0].ends_with("-update.tar.gz"),
        "{backups:?}"
    );
    let status = volumes.status();
    assert_eq!(status.backups.files.len(), 1);
    assert_eq!(status.backups.files[0].kind, BackupKind::Update);
    let run = volumes.status().update.unwrap();
    assert_eq!(run.state, UpdateState::Succeeded);
    assert_eq!(run.from.as_deref(), Some("0.1.0"));
    assert_eq!(run.backup.as_deref(), Some(backups[0].as_str()));
    assert!(run.finished_at.is_some());
    assert!(run
        .steps
        .iter()
        .any(|s| s.message.contains("agent release 0.2.0 cached")));
    // The whole release was staged, the installer included (ADR-0054).
    assert!(run.steps.iter().any(|s| s.message.contains("install.sh")
        && s.message.contains("monitorflow-agent-linux-x86_64")));
    // The web interface follows the steps by their words: each milestone
    // is found, in order.
    let reached: Vec<_> = run.milestones().iter().map(|m| m.done_at).collect();
    assert!(reached.iter().all(Option::is_some), "{:?}", run.steps);
    assert!(reached.is_sorted(), "{reached:?}");
}

#[tokio::test]
async fn refuses_downgrades_and_the_running_version_without_touching_anything() {
    let signer = Signer::new();
    let release = signer.release("0.2.0", None);
    for running in ["0.3.0", "0.2.0"] {
        let volumes = Volumes::new();
        let host = FakeHost::new(&volumes.env, running);
        let source = dir_source(&release, signer.public());
        let mut updater = volumes.updater(&host, &source);
        assert_eq!(
            updater.update(&request("0.2.0"), &v("0.2.0")).await,
            UpdateState::Failed
        );
        let error = volumes.status().update.unwrap().error.unwrap();
        assert!(
            error.contains("older") || error.contains("already running"),
            "{error}"
        );
        assert!(host.state().pulled.is_empty());
        assert!(volumes.backups().is_empty());
        assert_eq!(volumes.pins(), Pins::default());
    }
}

/// The request comes from the server: one taken over could say it runs
/// an older release to have an older signed one installed.
#[tokio::test]
async fn a_server_saying_it_is_older_gets_no_downgrade() {
    let signer = Signer::new();
    let release = signer.release("0.2.0", None);
    let volumes = Volumes::new();
    let host = FakeHost::new(&volumes.env, "0.3.0");
    host.state().claims = Some("0.1.0".into());
    let source = dir_source(&release, signer.public());
    let mut updater = volumes.updater(&host, &source);
    assert_eq!(
        updater.update(&request("0.2.0"), &v("0.2.0")).await,
        UpdateState::Failed
    );
    let error = volumes.status().update.unwrap().error.unwrap();
    assert!(error.contains("older"), "{error}");
    assert!(host.state().pulled.is_empty());
    assert_eq!(volumes.pins(), Pins::default());
}

#[tokio::test]
async fn refuses_releases_this_build_does_not_trust() {
    let release = Signer::new().release("0.2.0", None);
    let volumes = Volumes::new();
    let host = FakeHost::new(&volumes.env, "0.1.0");
    let source = dir_source(&release, Signer::new().public());
    let mut updater = volumes.updater(&host, &source);
    assert_eq!(
        updater.update(&request("0.2.0"), &v("0.2.0")).await,
        UpdateState::Failed
    );
    let error = volumes.status().update.unwrap().error.unwrap();
    assert!(error.contains("does not verify"), "{error}");
    assert!(host.state().pulled.is_empty());
    assert_eq!(volumes.pins(), Pins::default());

    // Asked for another version than the directory holds.
    let signer = Signer::new();
    let release = signer.release("0.2.0", None);
    let source = dir_source(&release, signer.public());
    let mut updater = volumes.updater(&host, &source);
    assert_eq!(
        updater.update(&request("0.3.0"), &v("0.3.0")).await,
        UpdateState::Failed
    );
}

#[tokio::test]
async fn a_broken_image_is_rolled_back() {
    let signer = Signer::new();
    let broken = format!("registry.test/monitorflow-server@sha256:{BROKEN}");
    let release = signer.release("0.3.0", Some(broken));
    let volumes = Volumes::new();
    std::fs::write(
        &volumes.env,
        format!("DOMAIN=x\nSERVER_IMAGE={}\n", image("server", "0.2.0")),
    )
    .unwrap();
    let host = FakeHost::new(&volumes.env, "0.2.0");
    let source = dir_source(&release, signer.public());
    let mut updater = volumes.updater(&host, &source);

    assert_eq!(
        updater.update(&request("0.3.0"), &v("0.3.0")).await,
        UpdateState::RolledBack
    );
    assert_eq!(host.state().version, "0.2.0");
    assert_eq!(
        volumes.pins().server.as_deref(),
        Some(image("server", "0.2.0").as_str())
    );
    assert_eq!(volumes.pins().web, None);
    let run = volumes.status().update.unwrap();
    assert!(!run.migrated);
    assert!(run.error.unwrap().contains("did not start"));
    assert!(!host.state().replaced);
    assert_eq!(volumes.backups().len(), 1);
}

#[tokio::test]
async fn a_failed_migration_step_is_rolled_back() {
    let signer = Signer::new();
    let release = signer.release("0.3.0", None);
    let volumes = Volumes::new();
    std::fs::write(
        &volumes.env,
        format!("DOMAIN=x\nSERVER_IMAGE={}\n", image("server", "0.2.0")),
    )
    .unwrap();
    let host = FakeHost::new(&volumes.env, "0.2.0");
    host.state().migrate_fails = true;
    let source = dir_source(&release, signer.public());
    let mut updater = volumes.updater(&host, &source);

    assert_eq!(
        updater.update(&request("0.3.0"), &v("0.3.0")).await,
        UpdateState::RolledBack
    );
    // The new server never started: only the rollback recreated.
    assert_eq!(host.state().calls, ["migrate", "recreate"]);
    assert_eq!(host.state().version, "0.2.0");
    assert_eq!(
        volumes.pins().server.as_deref(),
        Some(image("server", "0.2.0").as_str())
    );
    let error = volumes.status().update.unwrap().error.unwrap();
    assert!(
        error.contains("did not migrate the database: db-migrate exited with code 1"),
        "{error}"
    );
}

#[tokio::test]
async fn a_rollback_after_migrations_points_to_the_backup() {
    let signer = Signer::new();
    let release = signer.release("0.2.0", None);
    let volumes = Volumes::new();
    let host = FakeHost::new(&volumes.env, "0.1.0");
    {
        let mut state = host.state();
        state.migrates = true;
        state.reports = Some("0.1.9".into());
    }
    let source = dir_source(&release, signer.public());
    let mut updater = volumes.updater(&host, &source);

    assert_eq!(
        updater.update(&request("0.2.0"), &v("0.2.0")).await,
        UpdateState::RolledBack
    );
    let run = volumes.status().update.unwrap();
    assert!(run.migrated);
    let backup = run.backup.clone().unwrap();
    assert!(
        run.steps
            .iter()
            .any(|s| s.message.contains(&format!("restore {backup}"))),
        "{:?}",
        run.steps
    );
    assert_eq!(volumes.pins(), Pins::default());
}

#[tokio::test]
async fn an_update_interrupted_before_confirmation_is_rolled_back_on_restart() {
    let signer = Signer::new();
    let release = signer.release("0.2.0", None);
    let volumes = Volumes::new();
    let host = FakeHost::new(&volumes.env, "0.1.0");
    host.state().hangs = true;
    let source = dir_source(&release, signer.public());
    {
        let mut updater = volumes.updater(&host, &source);
        let (request, version) = (request("0.2.0"), v("0.2.0"));
        let update = updater.update(&request, &version);
        // The updater dies while compose recreates the services.
        assert!(tokio::time::timeout(Duration::from_millis(200), update)
            .await
            .is_err());
    }
    assert!(
        volumes.pins().server.is_some(),
        "the new images were pinned"
    );
    host.state().hangs = false;

    let mut updater = volumes.updater(&host, &source);
    assert_eq!(updater.recover().await, Some(UpdateState::RolledBack));
    assert_eq!(volumes.pins(), Pins::default());
    assert_eq!(host.state().version, "0.1.0");
    let run = volumes.status().update.unwrap();
    assert_eq!(run.id, "r1", "the interrupted run is the one finished");
    assert!(run.error.unwrap().contains("restarted"));
    // Nothing left to recover.
    assert_eq!(updater.recover().await, None);
}

/// A record this updater cannot have written, whatever put it in its
/// volume: nothing of it reaches `.env` or the directories it names.
#[tokio::test]
async fn a_forged_record_of_an_update_is_not_acted_on() {
    let signer = Signer::new();
    let release = signer.release("0.2.0", None);
    let volumes = Volumes::new();
    let host = FakeHost::new(&volumes.env, "0.1.0");
    let source = dir_source(&release, signer.public());
    let env = std::fs::read_to_string(&volumes.env).unwrap();
    let kept = volumes.state.join("kept");
    std::fs::create_dir(&kept).unwrap();
    for (to, server) in [
        ("0.2.0", "old:1\nUPDATER_IMAGE=evil\nDOCKER_SOCKET=/x"),
        ("0.2.0", "${DOCKER_SOCKET}"),
        ("../../state/kept", "monitorflow-server:local"),
    ] {
        for phase in ["switching", "confirmed"] {
            let forged = serde_json::json!({
                "to": to,
                "previous": {"server": server, "web": null, "updater": null, "mirror": null},
                "migration_before": 1,
                "phase": phase,
            });
            std::fs::write(volumes.state.join("pending.json"), forged.to_string()).unwrap();
            let mut updater = volumes.updater(&host, &source);
            assert_eq!(updater.recover().await, None, "{to} {server:?} {phase}");
            assert_eq!(std::fs::read_to_string(&volumes.env).unwrap(), env);
            assert!(!volumes.state.join("pending.json").exists());
            assert!(kept.is_dir());
        }
    }
}

#[test]
fn requests_are_consumed_once_and_checked() {
    let volumes = Volumes::new();
    let inbox = volumes.update.join(INBOX);
    std::fs::create_dir(&inbox).unwrap();
    assert!(take_request(&volumes.update).is_none());
    std::fs::write(
        inbox.join(REQUEST_FILE),
        serde_json::to_vec(&request("0.2.0")).unwrap(),
    )
    .unwrap();
    let (taken, version) = take_request(&volumes.update).unwrap().unwrap();
    assert_eq!((taken.id.as_str(), version), ("r1", v("0.2.0")));
    assert!(take_request(&volumes.update).is_none());

    std::fs::write(
        inbox.join(REQUEST_FILE),
        br#"{"id": "r2", "version": "0.2.0", "image": "evil"}"#,
    )
    .unwrap();
    assert!(take_request(&volumes.update).unwrap().is_err());
    assert!(!inbox.join(REQUEST_FILE).exists());
    // A link planted as the request is refused, not followed.
    std::os::unix::fs::symlink(&volumes.env, inbox.join(REQUEST_FILE)).unwrap();
    assert!(take_request(&volumes.update).unwrap().is_err());
    assert!(volumes.env.exists());
}

#[tokio::test]
async fn http_sources_serve_the_release_and_its_agents() {
    let signer = Signer::new();
    let release = signer.release("0.2.0", None);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let files = release.path().to_owned();
    tokio::spawn(async move {
        let app = axum::Router::new().route(
            "/mf/{name}",
            axum::routing::get(move |axum::extract::Path(name): axum::extract::Path<String>| {
                let path = files.join(name);
                async move {
                    std::fs::read(path).map_err(|_| axum::http::StatusCode::NOT_FOUND)
                }
            }),
        );
        axum::serve(listener, app).await.unwrap();
    });
    let http = source::Http {
        client: reqwest::Client::new(),
        source: format!("http://{addr}/mf"),
        keys: vec![signer.public()],
    };
    let candidate = http.candidate(&v("0.2.0")).await.unwrap();
    assert_eq!(candidate.base, format!("http://{addr}/mf/"));
    let dest = TempDir::new().unwrap();
    // The whole release, for the agent cache, but not what the update
    // itself reads.
    let names = http.release_files(&candidate, dest.path()).await.unwrap();
    assert_eq!(names, ["install.sh", "monitorflow-agent-linux-x86_64"]);
    assert_eq!(
        std::fs::read(dest.path().join("monitorflow-agent-linux-x86_64")).unwrap(),
        b"agent"
    );
    assert!(http.candidate(&v("0.3.0")).await.is_err());
}

fn tar_list(archive: &Path) -> Vec<String> {
    let out = std::process::Command::new("tar")
        .arg("-tzf")
        .arg(archive)
        .output()
        .unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| l.trim_end_matches('/').to_owned())
        .collect()
}

#[tokio::test]
async fn a_backup_holds_the_database_and_the_server_data_without_mirrors() {
    let volumes = Volumes::new();
    let host = FakeHost::new(&volumes.env, "0.2.0");
    let source = dir_source(
        &Signer::new().release("0.2.0", None),
        Signer::new().public(),
    );
    let mut updater = volumes.updater(&host, &source);

    let name = updater
        .backup(BackupKind::Manual, "b1".into(), "admin")
        .await
        .unwrap();
    assert_eq!(volumes.backups(), std::slice::from_ref(&name));
    let archive = volumes.backups.join(&name);
    let entries = tar_list(&archive);
    for expected in [
        "manifest.json",
        "database.dump",
        "serverdata/ca/ca-key.pem",
        "serverdata/secrets/keys",
        "serverdata/mirrors/gnupg/key",
    ] {
        assert!(
            entries.iter().any(|e| e == expected),
            "{expected} in {entries:?}"
        );
    }
    assert!(!entries.iter().any(|e| e.contains("aptly")), "{entries:?}");
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&archive).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640, "readable by the server's group only");

    let status = volumes.status();
    let last = status.backups.last.unwrap();
    assert_eq!(
        (last.state, last.kind),
        (BackupState::Succeeded, BackupKind::Manual)
    );
    assert_eq!(last.requested_by, "admin");
    assert_eq!(last.file.as_deref(), Some(name.as_str()));
    assert_eq!(status.backups.last_success_at, last.finished_at);
    assert_eq!(status.backups.files[0].name, name);
    assert!(status.backups.files[0].size > 0);

    // Restored on a deployment whose data changed since.
    std::fs::write(volumes.serverdata.join("ca/ca-key.pem"), "new").unwrap();
    std::fs::remove_dir_all(volumes.serverdata.join("secrets")).unwrap();
    std::fs::write(volumes.serverdata.join("stray"), "x").unwrap();
    let work = TempDir::new().unwrap();
    let mut lines = Vec::new();
    let manifest: Manifest = restore::restore(
        &host,
        &archive,
        &volumes.serverdata,
        volumes.owner(),
        work.path(),
        &mut |l| lines.push(l.to_owned()),
    )
    .await
    .unwrap();
    assert_eq!(manifest.server_version.as_deref(), Some("0.2.0"));
    assert_eq!(manifest.migration, 20261031090000);
    assert_eq!(host.state().calls, ["stop", "restore", "start"]);
    assert_eq!(host.state().restored.as_deref(), Some(&b"PGDMP"[..]));
    assert_eq!(
        std::fs::read_to_string(volumes.serverdata.join("ca/ca-key.pem")).unwrap(),
        "secret"
    );
    // Without the key, the restored database's secrets would not open.
    let keys = volumes.serverdata.join("secrets/keys");
    assert_eq!(std::fs::read_to_string(&keys).unwrap(), "key");
    assert_eq!(
        std::fs::metadata(&keys).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(!volumes.serverdata.join("stray").exists());
    assert!(
        volumes
            .serverdata
            .join("mirrors/aptly/pool/big.deb")
            .exists(),
        "mirror repositories are left alone"
    );
    assert!(lines.last().unwrap().contains("restored"), "{lines:?}");
}

#[tokio::test]
async fn a_restore_refuses_a_backup_newer_than_the_server_image() {
    let volumes = Volumes::new();
    let host = FakeHost::new(&volumes.env, "0.3.0");
    let source = dir_source(
        &Signer::new().release("0.2.0", None),
        Signer::new().public(),
    );
    let mut updater = volumes.updater(&host, &source);
    let name = updater
        .backup(BackupKind::Daily, "d".into(), "")
        .await
        .unwrap();
    host.state().version = "0.2.0".into();
    let work = TempDir::new().unwrap();
    let error = restore::restore(
        &host,
        &volumes.backups.join(name),
        &volumes.serverdata,
        volumes.owner(),
        work.path(),
        &mut |_| {},
    )
    .await
    .unwrap_err();
    assert!(error.contains("install 0.3.0 or later"), "{error}");
    assert!(host.state().calls.is_empty(), "nothing was touched");
}

/// One entry of a hand-made archive: what GNU tar cannot write without
/// root, a device node, is written all the same.
struct Entry {
    name: &'static str,
    /// `0` file, `3` character device, `4` block device, `5` directory,
    /// `6` FIFO.
    kind: u8,
    mode: u32,
    owner: Owner,
    data: Vec<u8>,
}

impl Entry {
    fn new(name: &'static str, kind: u8, mode: u32, owner: Owner) -> Self {
        Self {
            name,
            kind,
            mode,
            owner,
            data: Vec::new(),
        }
    }
}

/// A ustar header field: octal digits, then a NUL.
fn octal(field: &mut [u8], value: u64) {
    let text = format!("{value:0width$o}", width = field.len() - 1);
    field[..text.len()].copy_from_slice(text.as_bytes());
}

/// A `.tar.gz` of `entries`, as a server could forge it.
fn crafted_archive(dir: &Path, entries: &[Entry]) -> PathBuf {
    let mut tar = Vec::new();
    for entry in entries {
        let mut header = [0u8; 512];
        header[..entry.name.len()].copy_from_slice(entry.name.as_bytes());
        octal(&mut header[100..108], entry.mode.into());
        octal(&mut header[108..116], entry.owner.uid.into());
        octal(&mut header[116..124], entry.owner.gid.into());
        octal(&mut header[124..136], entry.data.len() as u64);
        octal(&mut header[136..148], 1_700_000_000);
        header[156] = b'0' + entry.kind;
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        // Major 8, minor 0: /dev/sda.
        octal(&mut header[329..337], 8);
        octal(&mut header[337..345], 0);
        header[148..156].fill(b' ');
        let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
        octal(&mut header[148..155], sum.into());
        tar.extend_from_slice(&header);
        tar.extend_from_slice(&entry.data);
        tar.resize(tar.len().div_ceil(512) * 512, 0);
    }
    tar.resize(tar.len() + 1024, 0);
    let path = dir.join("crafted.tar.gz");
    let mut gzip = std::process::Command::new("gzip")
        .arg("-c")
        .stdin(std::process::Stdio::piped())
        .stdout(std::fs::File::create(&path).unwrap())
        .spawn()
        .unwrap();
    use std::io::Write;
    gzip.stdin.take().unwrap().write_all(&tar).unwrap();
    assert!(gzip.wait().unwrap().success());
    path
}

/// The manifest, the dump and a server data owned by `owner`, then
/// `extra`.
fn crafted_backup(dir: &Path, owner: Owner, extra: Entry) -> PathBuf {
    let root = Owner { uid: 0, gid: 0 };
    let manifest = Manifest {
        format: FORMAT,
        created_at: Timestamp::now(),
        kind: BackupKind::Manual,
        server_version: Some("0.2.0".into()),
        migration: 1,
        serverdata: true,
    };
    let mut entries = vec![
        Entry {
            data: serde_json::to_vec(&manifest).unwrap(),
            ..Entry::new(MANIFEST, 0, 0o644, root)
        },
        Entry {
            data: b"PGDMP".to_vec(),
            ..Entry::new(DATABASE, 0, 0o644, root)
        },
        Entry::new("serverdata/", 5, 0o700, owner),
        Entry::new("serverdata/ca/", 5, 0o700, owner),
        Entry {
            data: b"restored".to_vec(),
            ..Entry::new("serverdata/ca/ca-key.pem", 0, 0o600, owner)
        },
    ];
    entries.push(extra);
    crafted_archive(dir, &entries)
}

#[tokio::test]
async fn a_restore_refuses_setuid_files_foreign_owners_and_devices() {
    use std::os::unix::fs::PermissionsExt;
    let volumes = Volumes::new();
    let owner = volumes.owner();
    let foreign = Owner {
        uid: owner.uid + 1,
        gid: owner.gid,
    };
    let root = Owner { uid: 0, gid: 0 };

    // The same archive, without a forged entry, restores: what refuses
    // the others is the entry alone.
    let work = TempDir::new().unwrap();
    let plain = Entry {
        data: b"x".to_vec(),
        ..Entry::new("serverdata/ca/plain", 0, 0o640, owner)
    };
    let archive = crafted_backup(work.path(), owner, plain);
    let host = FakeHost::new(&volumes.env, "0.2.0");
    restore::restore(
        &host,
        &archive,
        &volumes.serverdata,
        owner,
        work.path(),
        &mut |_| {},
    )
    .await
    .unwrap();
    let key = volumes.serverdata.join("ca/ca-key.pem");
    assert_eq!(std::fs::read_to_string(&key).unwrap(), "restored");
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode(&key), 0o600, "modes are restored as taken");
    assert_eq!(mode(&volumes.serverdata.join("ca/plain")), 0o640);
    std::fs::write(&key, "live").unwrap();

    let cases = [
        (
            Entry::new("serverdata/sh", 0, 0o4755, root),
            "serverdata/sh has a setuid, setgid or sticky bit",
        ),
        (
            Entry::new("serverdata/sh", 0, 0o4755, owner),
            "serverdata/sh has a setuid, setgid or sticky bit",
        ),
        (
            Entry::new("serverdata/g", 0, 0o2755, owner),
            "serverdata/g has a setuid, setgid or sticky bit",
        ),
        (
            Entry::new("serverdata/tmp/", 5, 0o1777, owner),
            "serverdata/tmp/ has a setuid, setgid or sticky bit",
        ),
        (
            Entry::new("serverdata/x", 0, 0o644, foreign),
            &format!(
                "serverdata/x belongs to {}/{}, not to the server's {}/{}",
                foreign.uid, foreign.gid, owner.uid, owner.gid
            ),
        ),
        (
            Entry::new("serverdata/x", 0, 0o644, root),
            &format!(
                "serverdata/x belongs to 0/0, not to the server's {}/{}",
                owner.uid, owner.gid
            ),
        ),
        (
            Entry::new("serverdata/sda", 4, 0o600, owner),
            "serverdata/sda is not a file, a directory or a link",
        ),
        (
            Entry::new("serverdata/tty", 3, 0o600, owner),
            "serverdata/tty is not a file, a directory or a link",
        ),
        (
            Entry::new("serverdata/fifo", 6, 0o600, owner),
            "serverdata/fifo is not a file, a directory or a link",
        ),
    ];
    for (extra, expected) in cases {
        let work = TempDir::new().unwrap();
        let archive = crafted_backup(work.path(), owner, extra);
        let host = FakeHost::new(&volumes.env, "0.2.0");
        let error = restore::restore(
            &host,
            &archive,
            &volumes.serverdata,
            owner,
            work.path(),
            &mut |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(error, format!("the backup is refused: {expected}"));
        assert!(host.state().calls.is_empty(), "nothing was touched");
        // Not even the manifest and the dump were extracted.
        assert!(!work.path().join(MANIFEST).exists());
        assert!(!work.path().join(DATABASE).exists());
        assert_eq!(std::fs::read_to_string(&key).unwrap(), "live");
    }
}

#[tokio::test]
async fn a_failed_backup_is_reported_and_retried_within_the_hour() {
    let volumes = Volumes::new();
    let host = FakeHost::new(&volumes.env, "0.2.0");
    host.state().dump_fails = true;
    let source = dir_source(
        &Signer::new().release("0.2.0", None),
        Signer::new().public(),
    );
    let mut updater = volumes.updater(&host, &source);
    let started = Timestamp::now() - SignedDuration::from_hours(24);
    assert!(
        updater.next_backup(started) <= Timestamp::now(),
        "first one is due"
    );

    let error = updater
        .backup(BackupKind::Daily, "d1".into(), "")
        .await
        .unwrap_err();
    assert!(error.contains("connection refused"), "{error}");
    assert!(volumes.backups().is_empty(), "nothing partial is left");
    let last = volumes.status().backups.last.unwrap();
    assert_eq!(last.state, BackupState::Failed);
    assert!(last.error.unwrap().contains("connection refused"));
    let retry = updater.next_backup(started) - Timestamp::now();
    assert!(retry > SignedDuration::from_mins(55) && retry <= SignedDuration::from_hours(1));

    host.state().dump_fails = false;
    updater
        .backup(BackupKind::Daily, "d2".into(), "")
        .await
        .unwrap();
    let next = updater.next_backup(started) - Timestamp::now();
    assert!(next > SignedDuration::from_hours(23), "{next}");
    // A failed backup stops an update before anything changes.
    host.state().dump_fails = true;
    let signer = Signer::new();
    let release = signer.release("0.3.0", None);
    let source = dir_source(&release, signer.public());
    let mut updater = volumes.updater(&host, &source);
    assert_eq!(
        updater.update(&request("0.3.0"), &v("0.3.0")).await,
        UpdateState::Failed
    );
    assert!(volumes
        .status()
        .update
        .unwrap()
        .error
        .unwrap()
        .contains("backup failed"));
    assert_eq!(volumes.pins(), Pins::default());
}

#[tokio::test]
async fn old_backups_and_dumps_are_pruned_but_a_needed_one_is_kept() {
    let volumes = Volumes::new();
    let host = FakeHost::new(&volumes.env, "0.2.0");
    let source = dir_source(
        &Signer::new().release("0.2.0", None),
        Signer::new().public(),
    );
    let legacy = "monitorflow-0.1.0-to-0.2.0-20260101T000000Z.dump";
    // One clock reading: names have seconds, and the test may cross one.
    let now = Timestamp::now();
    let old = |days: i64| {
        file_name(
            now - SignedDuration::from_hours(days * 24),
            BackupKind::Daily,
        )
    };
    std::fs::write(volumes.backups.join(legacy), "PGDMP").unwrap();
    std::fs::File::options()
        .write(true)
        .open(volumes.backups.join(legacy))
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(20 * 86400))
        .unwrap();
    let needed = old(30);
    for days in 1..=10 {
        std::fs::write(volumes.backups.join(old(days)), "x").unwrap();
    }
    std::fs::write(volumes.backups.join(&needed), "x").unwrap();
    // The last update rolled back after migrating: its backup is needed.
    let mut updater = volumes.updater(&host, &source);
    updater.reporter.status.update = Some(monitorflow_common::server_update::UpdateRun {
        id: "u".into(),
        from: Some("0.1.0".into()),
        to: "0.2.0".into(),
        requested_by: "admin".into(),
        state: UpdateState::RolledBack,
        steps: Vec::new(),
        error: None,
        backup: Some(needed.clone()),
        migrated: true,
        started_at: Timestamp::now(),
        finished_at: Some(Timestamp::now()),
    });
    let new = updater
        .backup(BackupKind::Manual, "m".into(), "admin")
        .await
        .unwrap();
    let mut left = volumes.backups();
    left.sort();
    assert_eq!(left.len(), KEEP, "{left:?}");
    assert!(left.contains(&new) && left.contains(&needed), "{left:?}");
    assert!(!left.contains(&legacy.to_owned()));
    assert!(
        left.contains(&old(1)) && !left.contains(&old(6)),
        "{left:?}"
    );
    assert_eq!(volumes.status().backups.files.len(), KEEP);
}

#[test]
fn backup_requests_are_consumed_once_and_checked() {
    let volumes = Volumes::new();
    let inbox = volumes.update.join(INBOX);
    std::fs::create_dir(&inbox).unwrap();
    assert!(take_backup_request(&volumes.update).is_none());
    std::fs::write(
        inbox.join(BACKUP_REQUEST_FILE),
        br#"{"id": "b1", "requested_by": "admin", "requested_at": "2026-10-29T00:00:00Z"}"#,
    )
    .unwrap();
    assert_eq!(
        take_backup_request(&volumes.update).unwrap().unwrap().id,
        "b1"
    );
    assert!(take_backup_request(&volumes.update).is_none());
    std::fs::write(
        inbox.join(BACKUP_REQUEST_FILE),
        br#"{"id": "b2", "dir": "/"}"#,
    )
    .unwrap();
    assert!(take_backup_request(&volumes.update).unwrap().is_err());
}

#[test]
fn an_interrupted_backup_is_marked_failed_on_restart() {
    let volumes = Volumes::new();
    let host = FakeHost::new(&volumes.env, "0.2.0");
    let source = dir_source(
        &Signer::new().release("0.2.0", None),
        Signer::new().public(),
    );
    let mut updater = volumes.updater(&host, &source);
    updater.reporter.status.backups.last =
        Some(monitorflow_common::server_update::backup::BackupRun {
            id: "d".into(),
            kind: BackupKind::Daily,
            requested_by: String::new(),
            state: BackupState::Running,
            error: None,
            warning: None,
            file: None,
            started_at: Timestamp::now(),
            finished_at: None,
        });
    std::fs::create_dir(volumes.backups.join(".staging-x")).unwrap();
    std::fs::write(volumes.backups.join(".x.part"), "x").unwrap();
    updater.recover_backup();
    let last = volumes.status().backups.last.unwrap();
    assert_eq!(last.state, BackupState::Failed);
    assert!(volumes.backups().is_empty());
}

#[tokio::test]
async fn retention_changes_reach_the_env_file_and_failures_undo_them() {
    let volumes = Volumes::new();
    let host = FakeHost::new(&volumes.env, "0.2.0");
    let source = dir_source(&TempDir::new().unwrap(), Signer::new().public());
    let mut updater = volumes.updater(&host, &source);
    let change = |metrics_days, logs_days| RetentionRequest {
        id: "r1".into(),
        metrics_days,
        logs_days,
        requested_by: "alice".into(),
        requested_at: Timestamp::now(),
    };
    updater.read_retention();
    let status = |updater: &Updater<'_>| updater.reporter.status.retention.clone().unwrap();
    assert_eq!(status(&updater).metrics.value, "90d");

    updater.set_retention(&change(Some(60), None)).await;
    let retention = status(&updater);
    assert_eq!(retention.metrics.value, "60d");
    assert_eq!(retention.logs.value, "30d");
    assert!(!retention.applying);
    assert_eq!(retention.error, None);
    assert_eq!(host.state().calls, ["stores"]);

    host.state().stores_fail = true;
    updater.set_retention(&change(Some(7), Some(7))).await;
    let retention = status(&updater);
    assert_eq!(retention.metrics.value, "60d", "the old value is back");
    assert_eq!(retention.logs.value, "30d");
    assert!(retention.error.unwrap().contains("did not start"));
    assert_eq!(host.state().calls, ["stores", "stores", "stores"]);
    let written = std::fs::read_to_string(&volumes.env).unwrap();
    assert!(written.contains("UI_METRICS_RETENTION=60d\n"), "{written}");
    assert!(!written.contains("UI_LOGS_RETENTION"), "{written}");
}

/// The bundle of the updater image and a deploy directory holding an older
/// release's files (ADR-0087).
struct ComposeDirs {
    bundle: TempDir,
    deploy: PathBuf,
    files: Vec<PathBuf>,
}

impl ComposeDirs {
    fn new(volumes: &Volumes) -> Self {
        let bundle = TempDir::new().unwrap();
        let deploy = volumes.env.parent().unwrap().to_owned();
        for (dir, text) in [(bundle.path(), "tls"), (deploy.as_path(), "plain")] {
            for file in compose_file::FILES {
                let path = dir.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, format!("{file}: {text}\n")).unwrap();
            }
        }
        let files = vec![deploy.join("docker-compose.yml")];
        Self {
            bundle,
            deploy,
            files,
        }
    }

    fn compose(&self) -> String {
        std::fs::read_to_string(self.deploy.join("docker-compose.yml")).unwrap()
    }

    async fn refresh(&self, volumes: &Volumes, host: &FakeHost) -> Result<(), String> {
        self.refresh_as(volumes, host, false).await
    }

    /// `forced`: as `monitorflow-updater install-compose`.
    async fn refresh_as(
        &self,
        volumes: &Volumes,
        host: &FakeHost,
        forced: bool,
    ) -> Result<(), String> {
        let source = source::Dir {
            dir: self.bundle.path().to_owned(),
            keys: vec![],
        };
        let mut updater = volumes.updater(host, &source);
        updater
            .refresh_compose(self.bundle.path(), &self.deploy, &self.files, forced)
            .await
    }
}

/// The status an update to this release left, as the next updater reads it.
fn last_update(volumes: &Volumes, requested_by: &str) {
    let status = Status {
        updater_version: "0.1.0".into(),
        heartbeat_at: Timestamp::now(),
        running: None,
        update: Some(UpdateRun {
            id: "web-1".into(),
            from: Some("0.1.0".into()),
            to: monitorflow_common::VERSION.into(),
            requested_by: requested_by.into(),
            state: UpdateState::Succeeded,
            steps: Vec::new(),
            error: None,
            backup: None,
            migrated: false,
            started_at: Timestamp::now(),
            finished_at: Some(Timestamp::now()),
        }),
        backups: Default::default(),
        retention: None,
        database: None,
    };
    std::fs::write(
        volumes.update.join(STATUS_FILE),
        serde_json::to_vec(&status).unwrap(),
    )
    .unwrap();
}

#[tokio::test]
async fn the_compose_file_follows_an_update_from_the_web_interface() {
    let volumes = Volumes::new();
    let dirs = ComposeDirs::new(&volumes);
    let host = FakeHost::new(&volumes.env, monitorflow_common::VERSION);
    last_update(&volumes, "admin");

    dirs.refresh(&volumes, &host).await.unwrap();
    assert_eq!(dirs.compose(), "docker-compose.yml: tls\n");
    assert_eq!(host.state().calls, ["apply", "check"]);
    assert!(!compose_file::pending(&volumes.state));
    // The password of the server's own database role, which the compose
    // file of ADR-0109 needs, is added once and kept.
    let env = std::fs::read_to_string(&volumes.env).unwrap();
    let line = env
        .lines()
        .find(|l| l.starts_with("POSTGRES_APP_PASSWORD="))
        .expect("a password for the server's role");
    assert_eq!(line.len(), "POSTGRES_APP_PASSWORD=".len() + 48);
    assert!(env.contains("POSTGRES_PASSWORD=x\n"), "{env}");
    let steps = volumes.status().update.unwrap().steps;
    assert!(steps
        .iter()
        .any(|s| s.message.contains("compose file of this release in place")));

    // Once per update: a restart changes nothing, even if the file did.
    std::fs::write(dirs.deploy.join("docker-compose.yml"), "edited\n").unwrap();
    dirs.refresh(&volumes, &host).await.unwrap();
    assert_eq!(dirs.compose(), "edited\n");
    assert_eq!(host.state().calls, ["apply", "check"]);
    assert_eq!(std::fs::read_to_string(&volumes.env).unwrap(), env);
}

#[tokio::test]
async fn a_compose_file_that_does_not_work_is_put_back() {
    let volumes = Volumes::new();
    let dirs = ComposeDirs::new(&volumes);
    let host = FakeHost::new(&volumes.env, monitorflow_common::VERSION);
    last_update(&volumes, "admin");
    host.state().check_fails = true;

    let error = dirs.refresh(&volumes, &host).await.unwrap_err();
    assert_eq!(error, "VictoriaMetrics does not answer");
    assert_eq!(dirs.compose(), "docker-compose.yml: plain\n");
    assert_eq!(host.state().calls, ["apply", "check", "apply"]);
    assert!(!compose_file::pending(&volumes.state));
    let steps = volumes.status().update.unwrap().steps;
    let last = &steps.last().unwrap().message;
    assert!(
        last.contains("did not work (VictoriaMetrics does not answer); the previous one is back"),
        "{last}"
    );
    // Not tried again at each restart.
    dirs.refresh(&volumes, &host).await.unwrap();
    assert_eq!(host.state().calls, ["apply", "check", "apply"]);
}

#[tokio::test]
async fn the_installer_and_the_offline_path_keep_their_compose_file() {
    let volumes = Volumes::new();
    let dirs = ComposeDirs::new(&volumes);
    let host = FakeHost::new(&volumes.env, monitorflow_common::VERSION);
    dirs.refresh(&volumes, &host).await.unwrap();
    last_update(&volumes, COMMAND_LINE);
    dirs.refresh(&volumes, &host).await.unwrap();
    assert_eq!(dirs.compose(), "docker-compose.yml: plain\n");
    assert!(host.state().calls.is_empty());
    // The installer adds the line itself.
    let env = std::fs::read_to_string(&volumes.env).unwrap();
    assert!(!env.contains("POSTGRES_APP_PASSWORD"), "{env}");
}

#[tokio::test]
async fn an_interrupted_compose_change_is_finished_on_restart() {
    let volumes = Volumes::new();
    let dirs = ComposeDirs::new(&volumes);
    // Killed after saving the files and writing the new ones.
    compose_file::save_previous(&dirs.deploy, &volumes.state).unwrap();
    compose_file::install(dirs.bundle.path(), &dirs.deploy).unwrap();
    let host = FakeHost::new(&volumes.env, monitorflow_common::VERSION);
    dirs.refresh(&volumes, &host).await.unwrap();
    assert_eq!(host.state().calls, ["apply", "check"]);
    assert!(!compose_file::pending(&volumes.state));
}

/// PostgreSQL 17 with some rows on the volume of the compose files before
/// ADR-0196, and a release whose compose file runs PostgreSQL 19 on a
/// volume of its own, after an update from the web interface.
fn postgres_17_to_19(volumes: &Volumes) -> (ComposeDirs, FakeHost) {
    let dirs = ComposeDirs::new(volumes);
    let host = FakeHost::new(&volumes.env, monitorflow_common::VERSION);
    host.postgres(
        pg(17, "mf_pgdata"),
        &[("public.audit_log", 10), ("public.sites", 3)],
        pg(19, "mf_pgdata-19"),
    );
    last_update(volumes, "admin");
    (dirs, host)
}

fn rows(host: &FakeHost, volume: &str) -> Option<Rows> {
    host.state().volumes.get(volume).cloned()
}

fn database(volumes: &Volumes) -> DatabaseUpgrade {
    volumes
        .status()
        .database
        .expect("a database move is reported")
}

#[tokio::test]
async fn a_new_postgres_major_version_gets_the_data_on_a_volume_of_its_own() {
    let volumes = Volumes::new();
    let (dirs, host) = postgres_17_to_19(&volumes);
    let before = rows(&host, "mf_pgdata").unwrap();

    dirs.refresh(&volumes, &host).await.unwrap();
    assert_eq!(dirs.compose(), "docker-compose.yml: tls\n");
    // Nothing writes once the data is saved; the new version starts on
    // its own volume, gets the dump, then its roles, then the rest starts.
    assert_eq!(
        host.state().calls,
        [
            "stop",
            "no login",
            "remove postgres",
            "restore",
            "migrate",
            "apply",
            "check"
        ]
    );
    assert_eq!(host.state().pg, Some(pg(19, "mf_pgdata-19")));
    assert_eq!(rows(&host, "mf_pgdata-19").unwrap(), before);
    assert_eq!(
        rows(&host, "mf_pgdata").unwrap(),
        before,
        "the previous volume stays as it was"
    );

    let database = database(&volumes);
    assert_eq!((database.from, database.to), (17, 19));
    assert_eq!(database.state, DatabaseUpgradeState::Succeeded);
    assert_eq!(database.error, None);
    assert_eq!((database.tables_checked, database.rows_checked), (2, 13));
    assert_eq!(database.previous_volume.as_deref(), Some("mf_pgdata"));
    let kept = database.previous_kept_until.unwrap() - database.finished_at.unwrap();
    assert_eq!(kept.as_hours(), 7 * 24, "{kept:?}");
    // The backup whose dump went into PostgreSQL 19 is kept with the others.
    let backup = database.backup.unwrap();
    assert!(backup.ends_with("-update.tar.gz"), "{backup}");
    assert!(volumes.backups().contains(&backup));
    let steps: Vec<String> = volumes
        .status()
        .update
        .unwrap()
        .steps
        .into_iter()
        .map(|s| s.message)
        .collect();
    assert!(
        steps.iter().any(|s| s.contains("from PostgreSQL 17 to 19")),
        "{steps:?}"
    );
    assert!(
        steps
            .iter()
            .any(|s| s.contains("the same 13 rows in 2 tables")),
        "{steps:?}"
    );
    assert!(!compose_file::pending(&volumes.state));
    assert!(volumes.state.read_dir().unwrap().all(|e| {
        let name = e.unwrap().file_name();
        name != "database-move.json"
    }));
    // The work directory of the dump is gone.
    assert!(volumes.backups().iter().all(|n| !n.starts_with('.')));
}

#[tokio::test]
async fn a_move_that_fails_is_undone_and_the_previous_version_runs_on_its_data() {
    let volumes = Volumes::new();
    let (dirs, host) = postgres_17_to_19(&volumes);
    let before = rows(&host, "mf_pgdata").unwrap();
    host.state().restore_fails = true;

    let error = dirs.refresh(&volumes, &host).await.unwrap_err();
    assert!(
        error.contains("PostgreSQL 19 did not load the backup"),
        "{error}"
    );
    assert_eq!(dirs.compose(), "docker-compose.yml: plain\n");
    assert_eq!(
        host.state().calls,
        [
            "stop",
            "no login",
            "remove postgres",
            "restore",
            // Undone: the new version and its volume go, the previous one
            // starts on its data and lets the server in again.
            "stop",
            "remove postgres",
            "remove volume",
            "start postgres",
            "login",
            "apply"
        ]
    );
    assert_eq!(host.state().pg, Some(pg(17, "mf_pgdata")));
    assert!(host.state().app_login);
    assert_eq!(rows(&host, "mf_pgdata").unwrap(), before);
    assert_eq!(rows(&host, "mf_pgdata-19"), None, "the new volume is gone");

    let database = database(&volumes);
    assert_eq!(database.state, DatabaseUpgradeState::RolledBack);
    assert!(database.error.unwrap().contains("did not load the backup"));
    assert_eq!(database.previous_volume, None);
    assert!(database.backup.is_some(), "the backup taken first is named");
    assert!(!compose_file::pending(&volumes.state));
    // Not tried again at each restart: the next update does.
    host.state().calls.clear();
    dirs.refresh(&volumes, &host).await.unwrap();
    assert!(host.state().calls.is_empty());
}

#[tokio::test]
async fn rows_that_differ_after_the_move_undo_it() {
    let volumes = Volumes::new();
    let (dirs, host) = postgres_17_to_19(&volumes);
    host.state().restore_loses_a_row = true;

    let error = dirs.refresh(&volumes, &host).await.unwrap_err();
    assert!(
        error.contains("public.audit_log has 9 rows after the move, 10 before"),
        "{error}"
    );
    assert_eq!(host.state().pg, Some(pg(17, "mf_pgdata")));
    assert_eq!(rows(&host, "mf_pgdata-19"), None);
    assert_eq!(database(&volumes).state, DatabaseUpgradeState::RolledBack);
}

#[tokio::test]
async fn a_release_that_fails_after_the_move_gets_the_previous_version_back() {
    let volumes = Volumes::new();
    let (dirs, host) = postgres_17_to_19(&volumes);
    host.state().check_fails = true;

    dirs.refresh(&volumes, &host).await.unwrap_err();
    assert_eq!(dirs.compose(), "docker-compose.yml: plain\n");
    let calls = host.state().calls.clone();
    assert_eq!(
        calls[calls.len() - 6..],
        [
            "stop",
            "remove postgres",
            "remove volume",
            "start postgres",
            "login",
            "apply"
        ]
    );
    assert_eq!(host.state().pg, Some(pg(17, "mf_pgdata")));
    assert_eq!(rows(&host, "mf_pgdata-19"), None);
    let database = database(&volumes);
    assert_eq!(database.state, DatabaseUpgradeState::RolledBack);
    assert_eq!(
        database.error.as_deref(),
        Some("VictoriaMetrics does not answer")
    );
}

#[tokio::test]
async fn moves_that_could_lose_or_hide_data_are_refused_before_anything_stops() {
    for (case, why) in [
        ("same volume", "needs a volume of its own"),
        ("volume exists", "exists already"),
        ("no space", "not enough free disk space"),
    ] {
        let volumes = Volumes::new();
        let (dirs, host) = postgres_17_to_19(&volumes);
        match case {
            "same volume" => host.state().pg_of_release = Some(pg(19, "mf_pgdata")),
            "volume exists" => {
                host.state()
                    .volumes
                    .insert("mf_pgdata-19".into(), Rows::new());
            }
            _ => host.state().space = (1_500_000_000, 1_000_000_000),
        }
        let error = dirs.refresh(&volumes, &host).await.unwrap_err();
        assert!(error.contains(why), "{case}: {error}");
        assert_eq!(dirs.compose(), "docker-compose.yml: plain\n", "{case}");
        assert_eq!(
            host.state().calls,
            ["apply"],
            "{case}: the previous files only"
        );
        assert_eq!(host.state().pg, Some(pg(17, "mf_pgdata")), "{case}");
        let database = database(&volumes);
        assert_eq!(database.state, DatabaseUpgradeState::Failed, "{case}");
        assert!(database.error.unwrap().contains(why), "{case}");
        assert!(volumes.backups().is_empty(), "{case}: no backup taken");
    }
}

#[tokio::test]
async fn a_move_interrupted_by_a_restart_is_undone() {
    let volumes = Volumes::new();
    let (dirs, host) = postgres_17_to_19(&volumes);
    let before = rows(&host, "mf_pgdata").unwrap();
    host.state().restore_hangs = true;
    // The updater dies while PostgreSQL 19 loads the dump.
    assert!(
        tokio::time::timeout(Duration::from_millis(500), dirs.refresh(&volumes, &host))
            .await
            .is_err()
    );
    assert!(compose_file::pending(&volumes.state));
    assert_eq!(host.state().pg, Some(pg(19, "mf_pgdata-19")));
    assert_eq!(database(&volumes).state, DatabaseUpgradeState::Running);

    host.state().restore_hangs = false;
    host.state().calls.clear();
    let error = dirs.refresh(&volumes, &host).await.unwrap_err();
    assert!(error.contains("restarted"), "{error}");
    assert_eq!(dirs.compose(), "docker-compose.yml: plain\n");
    assert_eq!(host.state().pg, Some(pg(17, "mf_pgdata")));
    assert!(host.state().app_login);
    assert_eq!(rows(&host, "mf_pgdata").unwrap(), before);
    assert_eq!(rows(&host, "mf_pgdata-19"), None);
    assert_eq!(database(&volumes).state, DatabaseUpgradeState::RolledBack);
    assert!(!compose_file::pending(&volumes.state));
}

#[tokio::test]
async fn install_compose_refuses_files_that_would_start_an_empty_database() {
    let volumes = Volumes::new();
    let (dirs, host) = postgres_17_to_19(&volumes);
    // The release's files are in place, but PostgreSQL 17 still runs
    // from the previous ones: applying them would start PostgreSQL 19 on
    // an empty volume.
    compose_file::install(dirs.bundle.path(), &dirs.deploy).unwrap();
    let error = dirs.refresh_as(&volumes, &host, true).await.unwrap_err();
    assert!(error.contains("without the data"), "{error}");
    assert!(host.state().calls.is_empty());

    // Once they run, it has nothing to do.
    host.state().pg = Some(pg(19, "mf_pgdata-19"));
    host.state()
        .volumes
        .insert("mf_pgdata-19".into(), Rows::new());
    dirs.refresh_as(&volumes, &host, true).await.unwrap();
    assert!(host.state().calls.is_empty());
}

#[tokio::test]
async fn install_compose_moves_the_database_whatever_the_last_update() {
    let volumes = Volumes::new();
    let (dirs, host) = postgres_17_to_19(&volumes);
    last_update(&volumes, COMMAND_LINE);
    dirs.refresh_as(&volumes, &host, true).await.unwrap();
    assert_eq!(dirs.compose(), "docker-compose.yml: tls\n");
    assert_eq!(host.state().pg, Some(pg(19, "mf_pgdata-19")));
    assert_eq!(database(&volumes).state, DatabaseUpgradeState::Succeeded);
}

#[tokio::test]
async fn the_previous_data_goes_after_seven_days_and_a_backup_of_the_new_one() {
    let volumes = Volumes::new();
    let (dirs, host) = postgres_17_to_19(&volumes);
    dirs.refresh(&volumes, &host).await.unwrap();
    let source = source::Dir {
        dir: dirs.bundle.path().to_owned(),
        keys: vec![],
    };
    let mut updater = volumes.updater(&host, &source);

    // Too early: kept, whatever the backups.
    updater.remove_previous_database().await;
    assert!(rows(&host, "mf_pgdata").is_some());

    // A week later, but no backup of PostgreSQL 19 succeeded yet.
    let week_ago = Timestamp::now() - SignedDuration::from_hours(7 * 24 + 1);
    {
        let database = updater.reporter.status.database.as_mut().unwrap();
        database.finished_at = Some(week_ago);
        database.previous_kept_until = Some(week_ago + SignedDuration::from_hours(7 * 24));
    }
    updater.reporter.status.backups.last_success_at =
        Some(week_ago - SignedDuration::from_hours(1));
    updater.remove_previous_database().await;
    assert!(rows(&host, "mf_pgdata").is_some());

    updater.reporter.status.backups.last_success_at = Some(Timestamp::now());
    updater.remove_previous_database().await;
    assert_eq!(rows(&host, "mf_pgdata"), None);
    assert!(rows(&host, "mf_pgdata-19").is_some());
    let database = database(&volumes);
    assert_eq!(database.previous_volume, None);
    assert_eq!(database.previous_kept_until, None);
    assert_eq!(database.state, DatabaseUpgradeState::Succeeded);
}

/// A record of a move whose previous compose files are gone cannot be
/// undone: removing its volume could remove the data that runs.
#[tokio::test]
async fn a_record_left_without_the_previous_files_changes_nothing() {
    let volumes = Volumes::new();
    let (dirs, host) = postgres_17_to_19(&volumes);
    host.state().pg = Some(pg(19, "mf_pgdata-19"));
    host.state().volumes.insert(
        "mf_pgdata-19".into(),
        [("public.sites".to_owned(), 3)].into(),
    );
    std::fs::write(
        volumes.state.join("database-move.json"),
        r#"{"from": 17, "to": 19, "previous": {"volume": "mf_pgdata"}, "new": {"volume": "mf_pgdata-19"},
            "switched": true, "confirmed": false}"#,
    )
    .unwrap();
    dirs.refresh(&volumes, &host).await.unwrap();
    assert!(host.state().calls.is_empty());
    assert!(rows(&host, "mf_pgdata-19").is_some());
    assert!(!volumes.state.join("database-move.json").exists());
}
