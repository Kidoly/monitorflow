//! What the updater does to the Docker host, behind [`Host`] so the update
//! logic is tested without Docker. [`Compose`] runs the Docker CLI with
//! fixed arguments: image references are checked digests and paths are
//! the updater's own.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use monitorflow_common::release::Version;
use monitorflow_common::server_update::ImageRef;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::database::{self, Current, Location, Planned};
use crate::project::Project;

/// The PostgreSQL role and database of the compose file (ADR-0051): the
/// role that owns the schema, through the container's local socket.
const DB: &str = "monitorflow";
/// The server's own role (ADR-0109), which other central servers use too
/// (ADR-0100).
const APP_ROLE: &str = "monitorflow_app";
/// The PostgreSQL service of the compose file.
const POSTGRES: &str = "postgres";
/// Where the official image keeps its data when `PGDATA` says nothing.
const DEFAULT_PGDATA: &str = "/var/lib/postgresql/data";
/// The rows of every table, one `schema.table|count` line each: what a
/// database move compares on both versions (ADR-0196). `FROM ONLY` counts
/// a partition's rows once, in the partition.
const TABLE_ROWS: &str = "SELECT format('%I.%I', n.nspname, c.relname) || '|' || \
     (xpath('/row/n/text()', query_to_xml(format('SELECT count(*) AS n FROM ONLY %I.%I', \
     n.nspname, c.relname), false, true, '')))[1]::text \
     FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE c.relkind = 'r' AND n.nspname <> 'information_schema' \
     AND n.nspname NOT LIKE 'pg\\_%' ORDER BY 1";
/// The one-shot service that migrates the database as that role and gives
/// the server's own role its rights (ADR-0109).
pub const MIGRATE_SERVICE: &str = "db-migrate";
/// Services an update recreates.
pub const SERVICES: [&str; 2] = ["server", "web"];
/// Recreated with them when the compose file has it: one from before
/// ADR-0067 does not.
pub const MIRROR_SERVICE: &str = "mirror";
/// The services holding metrics and logs.
const STORES: [&str; 2] = ["victoriametrics", "victorialogs"];
/// Where the update volume is mounted in the server container too.
pub const SERVER_UPDATE_DIR: &str = "/var/lib/monitorflow/update";

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct HostError(pub String);

#[async_trait]
pub trait Host: Send + Sync {
    /// What `monitorflow-server --version` prints in the running server.
    async fn server_version(&self) -> Result<Version, HostError>;
    /// Pulls `image` unless it is already there, as after `docker load`.
    async fn pull(&self, image: &ImageRef) -> Result<(), HostError>;
    /// The latest migration applied to the database, 0 for none.
    async fn latest_migration(&self) -> Result<i64, HostError>;
    /// Writes a `pg_dump -Fc` of the database to `dest`.
    async fn dump_database(&self, dest: &Path) -> Result<(), HostError>;
    /// Runs the database migrations of the server image of `.env` as the
    /// role that owns the schema, when the compose file has a service for
    /// it; without one the server migrates when it starts.
    async fn migrate(&self) -> Result<(), HostError>;
    /// Recreates `server`, `web` and `mirror` with the images of `.env` and waits
    /// until they are healthy.
    async fn recreate(&self) -> Result<(), HostError>;
    /// `monitorflow-server agent-release import` of `dir`, a path of the
    /// update volume as the server container sees it.
    async fn import_agent_release(&self, dir: &Path) -> Result<(), HostError>;
    /// Recreates the `updater` service from a one-off container of its new
    /// image, which outlives this one.
    async fn replace_updater(&self) -> Result<(), HostError>;
    /// What `monitorflow-server --version` prints in the server image of
    /// `.env`, whether the server runs or not.
    async fn image_version(&self) -> Result<Version, HostError>;
    /// Stops `server`, `web` and the mirror tools, which all write in
    /// what a restore replaces.
    async fn stop_server(&self) -> Result<(), HostError>;
    /// Starts PostgreSQL if needed, creates the database again and loads
    /// the `pg_dump -Fc` at `dump` into it.
    async fn restore_database(&self, dump: &Path) -> Result<(), HostError>;
    /// Starts every service and waits until they are healthy.
    async fn start_all(&self) -> Result<(), HostError>;
    /// Recreates the metrics and log stores whose settings in `.env`
    /// changed; their data stays in their volumes (ADR-0069).
    async fn recreate_stores(&self) -> Result<(), HostError>;
    /// Brings every service but the updater to the compose file, pulling
    /// images it does not have, and waits until they are healthy
    /// (ADR-0087). Data stays in the volumes.
    async fn apply_compose(&self) -> Result<(), HostError>;
    /// `monitorflow-server storage-check` in the server: it reaches the
    /// metrics and log stores as it is configured to.
    async fn check_stores(&self) -> Result<(), HostError>;
    /// The PostgreSQL that runs, `None` when none does: its major version,
    /// from `PG_VERSION` in its data, and where that data is (ADR-0196).
    async fn postgres_current(&self) -> Result<Option<Current>, HostError>;
    /// The PostgreSQL the compose files in place would run, its image
    /// pulled; `None` without a `postgres` service.
    async fn postgres_planned(&self) -> Result<Option<Planned>, HostError>;
    async fn volume_exists(&self, name: &str) -> Result<bool, HostError>;
    async fn remove_volume(&self, name: &str) -> Result<(), HostError>;
    /// Bytes free where PostgreSQL keeps its data, and the size of its
    /// databases.
    async fn database_space(&self) -> Result<(u64, u64), HostError>;
    /// The rows of each table of the database, by `schema.table`.
    async fn table_rows(&self) -> Result<BTreeMap<String, u64>, HostError>;
    /// Lets the server's role log in, or keeps it out and ends its
    /// sessions; nothing when the role does not exist.
    async fn server_role_login(&self, allowed: bool) -> Result<(), HostError>;
    /// Stops PostgreSQL, giving it time to shut down cleanly, and removes
    /// its container; the data stays.
    async fn remove_postgres(&self) -> Result<(), HostError>;
    /// Starts PostgreSQL and waits until it is healthy.
    async fn start_postgres(&self) -> Result<(), HostError>;
    /// PostgreSQL's version, like `19.0`.
    async fn database_version(&self) -> Result<String, HostError>;
}

/// The Docker CLI and its compose plugin, on the project of [`Project`].
#[derive(Debug, Clone)]
pub struct Compose {
    pub docker: PathBuf,
    pub project: Project,
    /// `--wait-timeout` of the recreation.
    pub timeout: Duration,
}

impl Compose {
    fn command(&self, compose: bool, args: &[&str]) -> Command {
        let mut command = Command::new(&self.docker);
        // Compose interpolates the shell's variables before `.env`: only
        // `.env` must decide the images.
        command.env_clear();
        for key in ["PATH", "HOME", "DOCKER_HOST", "DOCKER_CONFIG"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        if compose {
            command.args(self.project.compose_args());
        }
        command.args(args).stdin(Stdio::null()).kill_on_drop(true);
        command
    }

    async fn output(&self, compose: bool, args: &[&str]) -> Result<String, HostError> {
        let output = self
            .command(compose, args)
            .output()
            .await
            .map_err(|e| HostError(format!("cannot run docker: {e}")))?;
        if !output.status.success() {
            return Err(HostError(failure(args, &output.stderr)));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// `compose exec -T` in `service`.
    async fn exec(&self, service: &str, args: &[&str]) -> Result<String, HostError> {
        let mut all = vec!["exec", "-T", service];
        all.extend_from_slice(args);
        self.output(true, &all).await
    }

    /// `psql -tAc` of `statements` in the database, as its owner.
    async fn psql(&self, statements: &[&str]) -> Result<String, HostError> {
        let mut args = vec!["psql", "-U", DB, "-d", DB, "-v", "ON_ERROR_STOP=1", "-tA"];
        for statement in statements {
            args.extend(["-c", statement]);
        }
        self.exec(POSTGRES, &args).await
    }

    /// `compose exec -T postgres` of `args`, with `stdin` from a file.
    async fn exec_with_input(&self, args: &[&str], stdin: &Path) -> Result<(), HostError> {
        let file = std::fs::File::open(stdin)
            .map_err(|e| HostError(format!("{}: {e}", stdin.display())))?;
        let mut all = vec!["exec", "-T", "postgres"];
        all.extend_from_slice(args);
        let output = self
            .command(true, &all)
            .stdin(file)
            .output()
            .await
            .map_err(|e| HostError(format!("cannot run docker: {e}")))?;
        if !output.status.success() {
            return Err(HostError(failure(&all, &output.stderr)));
        }
        Ok(())
    }

    fn up_args(&self, mirror: bool) -> Vec<String> {
        let mut args: Vec<String> = [
            "up",
            "--detach",
            "--no-deps",
            "--no-build",
            "--pull",
            "never",
            "--wait",
            "--wait-timeout",
        ]
        .map(String::from)
        .into();
        args.push(self.timeout.as_secs().to_string());
        args.extend(SERVICES.map(String::from));
        if mirror {
            args.push(MIRROR_SERVICE.into());
        }
        args
    }
}

/// The end of a failed command's error output, for the status.
fn failure(args: &[&str], stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let tail = lines[lines.len().saturating_sub(5)..].join(" / ");
    let what = args.iter().take(3).copied().collect::<Vec<_>>().join(" ");
    format!("docker {what} failed: {tail}")
}

/// The version in `monitorflow-server 0.2.0`.
pub fn parse_version(output: &str) -> Result<Version, HostError> {
    output
        .trim()
        .strip_prefix("monitorflow-server ")
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| HostError(format!("unexpected version output `{}`", output.trim())))
}

#[async_trait]
impl Host for Compose {
    async fn server_version(&self) -> Result<Version, HostError> {
        parse_version(
            &self
                .exec("server", &["monitorflow-server", "--version"])
                .await?,
        )
    }

    async fn pull(&self, image: &ImageRef) -> Result<(), HostError> {
        let present = self
            .output(
                false,
                &["image", "inspect", "--format", "{{.Id}}", image.as_str()],
            )
            .await
            .is_ok();
        if !present {
            self.output(false, &["pull", "--quiet", image.as_str()])
                .await?;
        }
        Ok(())
    }

    async fn migrate(&self) -> Result<(), HostError> {
        let services = self.output(true, &["config", "--services"]).await?;
        if !services.lines().any(|s| s == MIGRATE_SERVICE) {
            return Ok(());
        }
        self.output(true, &["run", "--rm", "--no-deps", "-T", MIGRATE_SERVICE])
            .await
            .map(drop)
    }

    async fn latest_migration(&self) -> Result<i64, HostError> {
        let out = self
            .exec(
                "postgres",
                &[
                    "psql",
                    "-U",
                    DB,
                    "-d",
                    DB,
                    "-tAc",
                    "SELECT coalesce(max(version), 0) FROM _sqlx_migrations",
                ],
            )
            .await?;
        out.trim()
            .parse()
            .map_err(|_| HostError(format!("unexpected migration `{}`", out.trim())))
    }

    async fn dump_database(&self, dest: &Path) -> Result<(), HostError> {
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest)
            .await
            .map_err(|e| HostError(format!("{}: {e}", dest.display())))?;
        let args = [
            "exec", "-T", "postgres", "pg_dump", "-U", DB, "-d", DB, "-Fc",
        ];
        let mut child = self
            .command(true, &args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| HostError(format!("cannot run docker: {e}")))?;
        let mut stdout = child.stdout.take().expect("piped");
        let copied = tokio::io::copy(&mut stdout, &mut file).await;
        let output = child
            .wait_with_output()
            .await
            .map_err(|e| HostError(e.to_string()))?;
        let copied = copied.map_err(|e| HostError(format!("{}: {e}", dest.display())))?;
        if !output.status.success() {
            return Err(HostError(failure(&args, &output.stderr)));
        }
        if copied == 0 {
            return Err(HostError("pg_dump wrote nothing".into()));
        }
        file.flush().await.map_err(|e| HostError(e.to_string()))?;
        file.sync_all().await.map_err(|e| HostError(e.to_string()))
    }

    async fn recreate(&self) -> Result<(), HostError> {
        let services = self.output(true, &["config", "--services"]).await?;
        let args = self.up_args(services.lines().any(|s| s == MIRROR_SERVICE));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        self.output(true, &args).await.map(drop)
    }

    async fn import_agent_release(&self, dir: &Path) -> Result<(), HostError> {
        let dir = dir.display().to_string();
        self.exec(
            "server",
            &[
                "monitorflow-server",
                "agent-release",
                "import",
                "--dir",
                &dir,
            ],
        )
        .await
        .map(drop)
    }

    async fn replace_updater(&self) -> Result<(), HostError> {
        self.output(
            true,
            &[
                "run",
                "--detach",
                "--rm",
                "--no-deps",
                "updater",
                "replace-self",
            ],
        )
        .await
        .map(drop)
    }

    async fn image_version(&self) -> Result<Version, HostError> {
        parse_version(
            &self
                .output(
                    true,
                    &[
                        "run",
                        "--rm",
                        "--no-deps",
                        "-T",
                        "--pull",
                        "never",
                        "--entrypoint",
                        "monitorflow-server",
                        "server",
                        "--version",
                    ],
                )
                .await?,
        )
    }

    async fn stop_server(&self) -> Result<(), HostError> {
        let services = self.output(true, &["config", "--services"]).await?;
        let mut args = vec!["stop"];
        args.extend(SERVICES);
        // The mirror tools write in the mirrors volume, which a restore
        // extracts into as root: nothing may move its directories then.
        if services.lines().any(|s| s == MIRROR_SERVICE) {
            args.push(MIRROR_SERVICE);
        }
        self.output(true, &args).await.map(drop)
    }

    async fn restore_database(&self, dump: &Path) -> Result<(), HostError> {
        self.start_postgres().await?;
        // Before the database is dropped: a dump pg_restore cannot read
        // must not cost the current one.
        self.exec_with_input(&pg_restore_list_args(), dump)
            .await
            .map_err(|e| HostError(format!("the dump cannot be read, nothing was changed: {e}")))?;
        let recreate = [
            "psql",
            "-U",
            DB,
            "-d",
            "postgres",
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            "DROP DATABASE IF EXISTS monitorflow WITH (FORCE)",
            "-c",
            "CREATE DATABASE monitorflow OWNER monitorflow",
        ];
        self.exec("postgres", &recreate).await?;
        self.exec_with_input(
            &[
                "pg_restore",
                "-U",
                DB,
                "-d",
                DB,
                "--no-owner",
                // Rights name roles, which a dump does not hold: db-migrate
                // gives them again when everything starts (ADR-0109).
                "--no-acl",
                "--exit-on-error",
                "--single-transaction",
            ],
            dump,
        )
        .await
    }

    async fn start_all(&self) -> Result<(), HostError> {
        let timeout = self.timeout.as_secs().to_string();
        self.output(
            true,
            &[
                "up",
                "--detach",
                "--no-build",
                "--pull",
                "never",
                "--wait",
                "--wait-timeout",
                &timeout,
            ],
        )
        .await
        .map(drop)
    }

    async fn recreate_stores(&self) -> Result<(), HostError> {
        let timeout = self.timeout.as_secs().to_string();
        let args = stores_up_args(&timeout);
        self.output(true, &args).await.map(drop)
    }

    async fn apply_compose(&self) -> Result<(), HostError> {
        let services = self.output(true, &["config", "--services"]).await?;
        let timeout = self.timeout.as_secs().to_string();
        let mut args = vec![
            "up",
            "--detach",
            "--no-build",
            "--pull",
            "missing",
            "--wait",
            "--wait-timeout",
            &timeout,
        ];
        // A process cannot recreate its own container: the next update
        // replaces the updater with the file in place.
        args.extend(
            services
                .lines()
                .filter(|s| !s.is_empty() && *s != "updater"),
        );
        self.output(true, &args).await.map(drop)
    }

    async fn check_stores(&self) -> Result<(), HostError> {
        self.exec("server", &["monitorflow-server", "storage-check"])
            .await
            .map(drop)
    }

    async fn postgres_current(&self) -> Result<Option<Current>, HostError> {
        let ids = self
            .output(true, &["ps", "--quiet", "--status", "running", POSTGRES])
            .await?;
        let Some(id) = ids.lines().map(str::trim).find(|l| !l.is_empty()) else {
            return Ok(None);
        };
        let inspected = self.output(false, &["container", "inspect", id]).await?;
        let (pgdata, mounts) = container_data(&inspected)?;
        let location = database::data_location(&mounts, &pgdata).ok_or_else(|| {
            HostError(format!(
                "no volume holds {pgdata} in PostgreSQL's container"
            ))
        })?;
        let file = format!("{}/PG_VERSION", pgdata.trim_end_matches('/'));
        let text = self.output(false, &["exec", id, "cat", &file]).await?;
        let major = database::parse_pg_version(&text)
            .ok_or_else(|| HostError(format!("unexpected PG_VERSION `{}`", text.trim())))?;
        Ok(Some(Current { major, location }))
    }

    async fn postgres_planned(&self) -> Result<Option<Planned>, HostError> {
        let config = self.output(true, &["config", "--format", "json"]).await?;
        let Some(service) = planned_service(&config)? else {
            return Ok(None);
        };
        let image = ImageRef::parse(&service.image).map_err(|_| {
            HostError(format!(
                "the PostgreSQL image `{}` is not pinned by digest",
                service.image
            ))
        })?;
        self.pull(&image).await?;
        let pgdata = match service.pgdata {
            Some(pgdata) => pgdata,
            None => {
                let env = self
                    .output(
                        false,
                        &[
                            "image",
                            "inspect",
                            "--format",
                            "{{json .Config.Env}}",
                            image.as_str(),
                        ],
                    )
                    .await?;
                let env: Vec<String> = serde_json::from_str(env.trim())
                    .map_err(|e| HostError(format!("unexpected image environment: {e}")))?;
                pgdata_of(&env)
            }
        };
        let version = self
            .output(
                false,
                &[
                    "run",
                    "--rm",
                    "--pull",
                    "never",
                    "--network",
                    "none",
                    "--entrypoint",
                    "postgres",
                    image.as_str(),
                    "--version",
                ],
            )
            .await?;
        let major = database::parse_version_output(&version).ok_or_else(|| {
            HostError(format!(
                "unexpected `postgres --version`: {}",
                version.trim()
            ))
        })?;
        let location = database::data_location(&service.mounts, &pgdata).ok_or_else(|| {
            HostError(format!(
                "the compose file mounts no volume at {pgdata}: PostgreSQL would keep its data \
                 in its container"
            ))
        })?;
        Ok(Some(Planned { major, location }))
    }

    async fn volume_exists(&self, name: &str) -> Result<bool, HostError> {
        let filter = format!("name={name}");
        let names = self
            .output(false, &["volume", "ls", "--quiet", "--filter", &filter])
            .await?;
        Ok(names.lines().any(|line| line.trim() == name))
    }

    async fn remove_volume(&self, name: &str) -> Result<(), HostError> {
        self.output(false, &["volume", "rm", name]).await.map(drop)
    }

    async fn database_space(&self) -> Result<(u64, u64), HostError> {
        let df = self
            .exec(POSTGRES, &["sh", "-c", "df -Pk \"$PGDATA\""])
            .await?;
        let free = database::parse_df(&df)
            .ok_or_else(|| HostError(format!("unexpected df output `{}`", df.trim())))?;
        let size = self
            .psql(&["SELECT sum(pg_database_size(oid)) FROM pg_database"])
            .await?;
        let size = size
            .trim()
            .parse()
            .map_err(|_| HostError(format!("unexpected database size `{}`", size.trim())))?;
        Ok((free, size))
    }

    async fn table_rows(&self) -> Result<BTreeMap<String, u64>, HostError> {
        let output = self.psql(&[TABLE_ROWS]).await?;
        database::parse_rows(&output).map_err(HostError)
    }

    async fn server_role_login(&self, allowed: bool) -> Result<(), HostError> {
        let login = if allowed { "LOGIN" } else { "NOLOGIN" };
        let alter = format!(
            "DO $$ BEGIN IF EXISTS (SELECT FROM pg_roles WHERE rolname = '{APP_ROLE}') THEN \
             ALTER ROLE {APP_ROLE} {login}; END IF; END $$"
        );
        let end = format!(
            "SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity WHERE usename = '{APP_ROLE}'"
        );
        let mut statements = vec![alter.as_str()];
        if !allowed {
            statements.push(&end);
        }
        self.psql(&statements).await.map(drop)
    }

    async fn remove_postgres(&self) -> Result<(), HostError> {
        // The image stops PostgreSQL with SIGINT, a fast shutdown, which
        // still writes a checkpoint: time for that before compose kills it.
        self.output(true, &["stop", "--timeout", "300", POSTGRES])
            .await?;
        self.output(true, &["rm", "--force", POSTGRES])
            .await
            .map(drop)
    }

    async fn start_postgres(&self) -> Result<(), HostError> {
        let timeout = self.timeout.as_secs().to_string();
        self.output(
            true,
            &[
                "up",
                "--detach",
                "--no-build",
                "--pull",
                "never",
                "--wait",
                "--wait-timeout",
                &timeout,
                POSTGRES,
            ],
        )
        .await
        .map(drop)
    }

    async fn database_version(&self) -> Result<String, HostError> {
        let output = self.psql(&["SHOW server_version"]).await?;
        output
            .split_whitespace()
            .next()
            .map(str::to_owned)
            .ok_or_else(|| HostError("PostgreSQL gave no version".into()))
    }
}

/// `PGDATA` in an environment, or the image's default.
/// `pg_restore --list` of a dump on stdin: reads its table of contents
/// and restores nothing.
fn pg_restore_list_args() -> [&'static str; 2] {
    ["pg_restore", "--list"]
}

fn pgdata_of(env: &[String]) -> String {
    env.iter()
        .find_map(|v| v.strip_prefix("PGDATA="))
        .filter(|v| !v.is_empty())
        .unwrap_or(DEFAULT_PGDATA)
        .to_owned()
}

/// `PGDATA` and the mounts of the container `docker container inspect`
/// describes.
fn container_data(json: &str) -> Result<(String, Vec<(String, Location)>), HostError> {
    let bad =
        |e: &dyn std::fmt::Display| HostError(format!("unexpected docker inspect output: {e}"));
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| bad(&e))?;
    let container = value.get(0).ok_or_else(|| bad(&"no container"))?;
    let env: Vec<String> = container["Config"]["Env"]
        .as_array()
        .map(|vars| {
            vars.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let mounts = container["Mounts"]
        .as_array()
        .map(|mounts| {
            mounts
                .iter()
                .filter_map(|m| {
                    let target = m["Destination"].as_str()?.to_owned();
                    let location = match m["Type"].as_str()? {
                        "volume" => Location::Volume(m["Name"].as_str()?.to_owned()),
                        "bind" => Location::Directory(m["Source"].as_str()?.to_owned()),
                        _ => return None,
                    };
                    Some((target, location))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok((pgdata_of(&env), mounts))
}

/// The `postgres` service of `docker compose config --format json`.
#[derive(Debug, PartialEq, Eq)]
struct PlannedService {
    image: String,
    /// Set by the compose file.
    pgdata: Option<String>,
    mounts: Vec<(String, Location)>,
}

fn planned_service(json: &str) -> Result<Option<PlannedService>, HostError> {
    let bad = |e: &dyn std::fmt::Display| HostError(format!("unexpected compose config: {e}"));
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| bad(&e))?;
    let Some(service) = value["services"].get(POSTGRES) else {
        return Ok(None);
    };
    let image = service["image"]
        .as_str()
        .ok_or_else(|| bad(&"the postgres service has no image"))?
        .to_owned();
    let pgdata = service["environment"]["PGDATA"]
        .as_str()
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let mounts = service["volumes"]
        .as_array()
        .map(|volumes| {
            volumes
                .iter()
                .filter_map(|v| {
                    let target = v["target"].as_str()?.to_owned();
                    let source = v["source"].as_str()?;
                    let location = match v["type"].as_str()? {
                        // The full name, as compose gives the volume.
                        "volume" => Location::Volume(
                            value["volumes"][source]["name"]
                                .as_str()
                                .unwrap_or(source)
                                .to_owned(),
                        ),
                        "bind" => Location::Directory(source.to_owned()),
                        _ => return None,
                    };
                    Some((target, location))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Some(PlannedService {
        image,
        pgdata,
        mounts,
    }))
}

fn stores_up_args(timeout: &str) -> Vec<&str> {
    let mut args = vec![
        "up",
        "--detach",
        "--no-deps",
        "--no-build",
        "--pull",
        "never",
        "--wait",
        "--wait-timeout",
        timeout,
    ];
    args.extend(STORES);
    args
}

/// What `replace-self` runs, from the one-off container.
pub async fn recreate_updater(compose: &Compose) -> Result<(), HostError> {
    compose
        .output(
            true,
            &[
                "up",
                "--detach",
                "--no-deps",
                "--no-build",
                "--pull",
                "never",
                "updater",
            ],
        )
        .await
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_failures_are_read() {
        assert_eq!(
            parse_version("monitorflow-server 0.2.0-rc.1\n")
                .unwrap()
                .to_string(),
            "0.2.0-rc.1"
        );
        assert!(parse_version("bash: not found").is_err());
        let message = failure(&["up", "--detach", "--no-deps", "x"], b"a\n\nb\nc\n");
        assert_eq!(message, "docker up --detach --no-deps failed: a / b / c");
    }

    /// What `docker container inspect` says of PostgreSQL 17 as the
    /// compose files before ADR-0196 ran it.
    #[test]
    fn the_running_data_is_read_from_the_container() {
        let json = r#"[{"Config": {"Env": ["PATH=/usr/bin", "PG_MAJOR=17", "PGDATA=/var/lib/postgresql/data"]},
            "Mounts": [
                {"Type": "volume", "Name": "monitorflow_dbcerts", "Source": "/var/lib/docker/volumes/monitorflow_dbcerts/_data", "Destination": "/certs"},
                {"Type": "bind", "Source": "/opt/monitorflow/deploy/docker/pg_hba.conf", "Destination": "/etc/postgresql/pg_hba.conf"},
                {"Type": "volume", "Name": "monitorflow_pgdata", "Source": "/var/lib/docker/volumes/monitorflow_pgdata/_data", "Destination": "/var/lib/postgresql/data"},
                {"Type": "tmpfs", "Destination": "/tmp"}
            ]}]"#;
        let (pgdata, mounts) = container_data(json).unwrap();
        assert_eq!(pgdata, "/var/lib/postgresql/data");
        assert_eq!(mounts.len(), 3);
        assert_eq!(
            database::data_location(&mounts, &pgdata),
            Some(Location::Volume("monitorflow_pgdata".into()))
        );
        let (pgdata, _) = container_data(r#"[{"Config": {"Env": null}, "Mounts": []}]"#).unwrap();
        assert_eq!(pgdata, DEFAULT_PGDATA);
        assert!(container_data("[]").is_err());
    }

    /// What `docker compose config --format json` says of the compose file
    /// of ADR-0196.
    #[test]
    fn the_planned_data_is_read_from_the_compose_config() {
        let json = r#"{"name": "monitorflow", "services": {
            "postgres": {"image": "postgres:19@sha256:4ea94de574c17f0372722806c949757050fbb1cd7648410fe45d6bba275cc00e",
                "environment": {"POSTGRES_USER": "monitorflow"},
                "volumes": [
                    {"type": "volume", "source": "pgdata-19", "target": "/var/lib/postgresql", "volume": {}},
                    {"type": "volume", "source": "dbcerts", "target": "/certs", "read_only": true},
                    {"type": "bind", "source": "/opt/monitorflow/deploy/docker/pg_hba.conf", "target": "/etc/postgresql/pg_hba.conf"}
                ]},
            "server": {"image": "monitorflow-server:local"}},
            "volumes": {"pgdata-19": {"name": "monitorflow_pgdata-19"}, "dbcerts": {"name": "monitorflow_dbcerts"}}}"#;
        let service = planned_service(json).unwrap().unwrap();
        assert!(service.image.starts_with("postgres:19@sha256:"));
        assert_eq!(service.pgdata, None);
        assert_eq!(
            database::data_location(&service.mounts, "/var/lib/postgresql/19/docker"),
            Some(Location::Volume("monitorflow_pgdata-19".into()))
        );
        let env = [
            "PG_MAJOR=19".to_owned(),
            "PGDATA=/var/lib/postgresql/19/docker".to_owned(),
        ];
        assert_eq!(pgdata_of(&env), "/var/lib/postgresql/19/docker");
        // An added central server runs no PostgreSQL.
        assert_eq!(
            planned_service(r#"{"services": {"server": {}}}"#).unwrap(),
            None
        );
    }

    #[test]
    fn a_dump_is_listed_without_restoring_anything() {
        let args = pg_restore_list_args();
        assert_eq!(args, ["pg_restore", "--list"]);
        // Reading the table of contents needs no database.
        assert!(!args.contains(&"-d"));
    }

    #[test]
    fn only_the_stores_are_recreated_for_retention() {
        let args = stores_up_args("300");
        assert_eq!(&args[..3], ["up", "--detach", "--no-deps"]);
        assert_eq!(&args[args.len() - 2..], STORES);
        assert!(args.contains(&"--no-build"));
    }

    #[test]
    fn recreation_waits_for_server_and_web_without_building_or_pulling() {
        let compose = Compose {
            docker: "docker".into(),
            project: crate::project::Project {
                name: "p".into(),
                working_dir: "/d".into(),
                config_files: vec!["/d/c.yml".into()],
                env_file: "/d/.env".into(),
                mount: "/deploy".into(),
            },
            timeout: Duration::from_secs(300),
        };
        assert_eq!(
            compose.up_args(false).join(" "),
            "up --detach --no-deps --no-build --pull never --wait --wait-timeout 300 server web"
        );
        assert!(compose
            .up_args(true)
            .join(" ")
            .ends_with(" server web mirror"));
    }
}
