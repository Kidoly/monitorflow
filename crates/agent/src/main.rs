//! MonitorFlow agent entry point.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use clap::{Parser, Subcommand};
use monitorflow_agent::backoff::Backoff;
use monitorflow_agent::commands::ai_switch::AiSwitch;
use monitorflow_agent::commands::{self, Dispatcher, DispatcherSettings, Handlers, Journal};
use monitorflow_agent::enroll::{self, EnrollError};
use monitorflow_agent::init_config;
use monitorflow_agent::os::HostInfo;
use monitorflow_agent::plugins::PluginChecks;
use monitorflow_agent::renew::{Renewal, RenewalSettings};
#[cfg(unix)]
use monitorflow_agent::self_update;
use monitorflow_agent::self_update::{Connected, StatusResumer};
use monitorflow_agent::sensor_config::{self, Builtin, ConfigFile};
use monitorflow_agent::sensors::Sensors;
use monitorflow_agent::shutdown::Shutdown;
use monitorflow_agent::stream::{Agent, StreamSettings};
use monitorflow_agent::upload::{Uplink, UploadSettings};
use monitorflow_agent::{os, shutdown};
use monitorflow_common::config::{self, AgentConfig};
use monitorflow_common::remote_tools::Tool;
use monitorflow_common::{logging, tls};
use monitorflow_sensors::{metric_name, registry, Sample};

#[derive(Parser, Debug)]
#[command(name = "monitorflow-agent", version = monitorflow_common::VERSION, about = "MonitorFlow agent")]
struct Cli {
    /// Path to the TOML configuration file.
    #[arg(long, env = "MONITORFLOW_CONFIG", default_value_os_t = default_config())]
    config: PathBuf,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Debug helpers for the built-in sensors.
    #[command(subcommand)]
    Sensors(SensorsCommand),
    /// Package source configuration, run as root through sudo by the
    /// agent (ADR-0032). Always works on `/`.
    #[cfg(unix)]
    #[command(subcommand)]
    Sources(SourcesCommand),
    /// Package updates, run as root through sudo by the agent (ADR-0036).
    #[cfg(unix)]
    #[command(subcommand)]
    Packages(PackagesCommand),
    /// Local snapshots of the system volumes on LVM or ZFS, run as root
    /// through sudo by the agent (ADR-0094).
    #[cfg(unix)]
    #[command(subcommand)]
    Snapshots(SnapshotsCommand),
    /// Run one AI root action, as root through sudo by the agent
    /// (ADR-0181): reads a `root_action` command the central server signed
    /// on stdin and runs it if `commands.root_actions` is set in the
    /// configuration file.
    #[cfg(unix)]
    RootAction,
    /// Install a signed agent release, run as root through sudo by the
    /// agent (ADR-0053): reads a header line and the binary on stdin,
    /// verifies them, replaces /usr/bin/monitorflow-agent and starts the
    /// watchdog that restarts the agent and rolls back if it does not
    /// connect.
    #[cfg(unix)]
    SelfUpdate {
        #[command(subcommand)]
        step: Option<SelfUpdateStep>,
    },
    /// Start a major upgrade of the distribution, run as root through sudo
    /// by the agent (ADR-0182): reads a `major_upgrade` command the central
    /// server signed on stdin, checks `packages.major_upgrades` in the
    /// configuration file and the server, then starts the upgrade in the
    /// transient unit monitorflow-major-upgrade.
    #[cfg(unix)]
    MajorUpgrade {
        #[command(subcommand)]
        step: Option<MajorUpgradeStep>,
    },
    /// `on` allows major upgrades of the distribution from the web
    /// interface (ADR-0182), `off` refuses them: sets
    /// `packages.major_upgrades` in `--config`. Run it as root, then
    /// restart the agent for the web interface to see it.
    #[cfg(unix)]
    MajorUpgrades {
        #[command(subcommand)]
        state: Toggle,
    },
    /// Start a remote terminal's shell as `remote.terminal_user`, run as
    /// root through sudo by the agent (ADR-0190): reads a signed
    /// `remote_session` command on stdin, checks it, then becomes that
    /// account's login shell on the terminal of its stdout.
    #[cfg(unix)]
    #[command(hide = true)]
    RemoteShell,
    /// Start a files session's worker as `remote.terminal_user`, run as
    /// root through sudo by the agent (ADR-0198): reads a signed
    /// `remote_files` command on stdin, checks it, then becomes the worker
    /// as that account, the session's requests following on stdin.
    #[cfg(unix)]
    #[command(hide = true)]
    RemoteFiles,
    /// Apply a change of the Processes or Services tab, run as root
    /// through sudo by the agent (ADR-0241): reads a signed
    /// `process_change` or `service_change` command on stdin, checks it
    /// and the host's consent, and prints the encoded answer.
    #[cfg(unix)]
    #[command(hide = true)]
    RemoteChange,
    /// The worker of a files session (ADR-0198), started by the agent as
    /// its own user, or by `remote-files` as the chosen account: answers
    /// the session's requests on stdin, on stdout.
    #[command(hide = true)]
    RemoteFilesWorker {
        /// The session's largest transfer, from the signed command.
        #[arg(long)]
        max_transfer_bytes: u64,
    },
    /// Records the certificate authority of the install command as the one
    /// the root helpers trust (ADR-0108). Run as root by the installer,
    /// with the token in MONITORFLOW_ENROLLMENT_TOKEN.
    #[cfg(unix)]
    #[command(hide = true)]
    PinCa,
    /// Run as the Windows service `MonitorFlowAgent`; only the service
    /// control manager starts the agent this way (ADR-0047).
    #[cfg(windows)]
    Service,
    /// Run as the Windows service `MonitorFlowUpdate` under LocalSystem,
    /// installing Windows updates for the agent (ADR-0049); only the
    /// service control manager starts it this way.
    #[cfg(windows)]
    UpdateService,
    /// Let this agent run the commands AI remediation sends, or stop it
    /// (ADR-0084), or let the web interface turn them on (ADR-0098): sets
    /// `commands.shell` or `commands.from_web` in `--config`, keeping the
    /// rest of the file. Restart the MonitorFlowAgent service afterwards.
    /// On Linux, `root-actions on|off` allows or refuses the AI root
    /// actions of ADR-0181 (`commands.root_actions`); run it as root.
    AiCommands {
        #[command(subcommand)]
        action: AiCommandsAction,
    },
    /// Let this agent run scripts of the central server's script library,
    /// or stop it (ADR-0189): sets `commands.scripts` in `--config`,
    /// keeping the rest of the file. The web interface cannot turn it on.
    /// Restart the MonitorFlowAgent service afterwards.
    #[cfg(windows)]
    Scripts {
        #[arg(value_enum)]
        state: OnOff,
    },
    /// Allow or refuse remote terminals opened from the web interface on
    /// this host (ADR-0190): sets `remote.terminal` in `--config`, keeping
    /// the rest of the file. Restart the agent afterwards.
    RemoteAccess {
        #[command(subcommand)]
        what: RemoteAccessWhat,
    },
    /// Let the central server install and remove software from its
    /// catalogue on this host, or stop it (ADR-0188): sets
    /// `commands.software` in `--config` and forgets a "turn off" from the
    /// web interface. The update service on Windows, and the root helper
    /// on Linux, read it at each request; restart the agent for its
    /// report. On Linux, run it as root.
    Software {
        #[arg(value_enum)]
        state: OnOff,
    },
    /// Check that only administrators and the agent's service own the
    /// folder of `--config` and what it holds, and may write there; the MSI
    /// package runs this before it writes the configuration (ADR-0050).
    #[cfg(windows)]
    CheckDataFolder,
    /// Write the configuration file `--config` with these keys, unless it
    /// already exists; the MSI package runs this (ADR-0050). Empty values
    /// count as unset. On Windows, a token also pins its certificate
    /// authority for the update service (ADR-0108).
    InitConfig {
        #[arg(long)]
        upstream_url: String,
        #[arg(long, default_value = "")]
        enroll_url: String,
        #[arg(long, default_value = "")]
        enrollment_token: String,
    },
}

#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
enum OnOff {
    On,
    Off,
}

#[derive(Subcommand, Debug, Clone, Copy)]
enum AiCommandsAction {
    /// Run AI commands here, whatever the web interface last said.
    #[cfg(windows)]
    On,
    /// Refuse AI commands here, whatever the web interface last said.
    #[cfg(windows)]
    Off,
    /// `on` lets the web interface turn AI commands on and off; `off`
    /// lets it only turn them off.
    #[cfg(windows)]
    FromWeb {
        #[arg(value_enum)]
        state: OnOff,
    },
    /// `on` lets AI commands ask for the root actions of ADR-0181
    /// (clearing the package cache, vacuuming the journal, pruning unused
    /// Docker images, restarting a service); `off` refuses them. The root
    /// helper applies it at once; restart the agent for its report.
    #[cfg(unix)]
    RootActions {
        #[arg(value_enum)]
        state: OnOff,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum RemoteAccessWhat {
    /// `on` lets people of the roles the central server allows open a
    /// terminal here, as the agent's user; `off` refuses it.
    Terminal {
        #[arg(value_enum)]
        state: OnOff,
    },
    /// The account terminals run as, on Linux, through a root helper that
    /// checks each signed command; `none` goes back to the agent's user.
    /// Never root unless named here.
    TerminalUser { account: String },
    /// Windows: `on` lets people of the roles the central server allows
    /// open a remote desktop here, through the host's own RDP service on
    /// 127.0.0.1:3389; `off` refuses it. A consent of its own, off by
    /// default (ADR-0190).
    #[cfg(windows)]
    Desktop {
        #[arg(value_enum)]
        state: OnOff,
    },
    /// `on` lets people of the roles the central server allows browse,
    /// download, send, rename, move and delete files here, as the account
    /// terminals run as; `off` refuses it. A consent of its own, off by
    /// default (ADR-0198).
    Files {
        #[arg(value_enum)]
        state: OnOff,
    },
    /// The Processes tab (ADR-0241): `read` lets people of the roles the
    /// central server allows see the processes here, their command lines
    /// included, `change` also end them as root; `off` refuses both.
    Processes {
        #[arg(value_enum)]
        access: Access,
    },
    /// The Services tab (ADR-0241): `read` shows the services, `change`
    /// also starts, stops and restarts them and sets their start at boot,
    /// never the agent's, Defender's or the firewall's; `off` refuses
    /// both.
    Services {
        #[arg(value_enum)]
        access: Access,
    },
    /// Windows: the Registry tab (ADR-0241): `read` lets people browse the
    /// registry as the agent's account, `change` also write it as
    /// LocalSystem; `off` refuses both.
    #[cfg(windows)]
    Registry {
        #[arg(value_enum)]
        access: Access,
    },
}

/// How far a tool of the server's page reaches here (ADR-0241).
#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    Off,
    Read,
    Change,
}

impl From<Access> for config::ToolAccess {
    fn from(access: Access) -> Self {
        match access {
            Access::Off => config::ToolAccess::Off,
            Access::Read => config::ToolAccess::Read,
            Access::Change => config::ToolAccess::Change,
        }
    }
}

#[cfg(unix)]
fn default_config() -> PathBuf {
    "/etc/monitorflow/agent.toml".into()
}

#[cfg(windows)]
fn default_config() -> PathBuf {
    config::windows_base_dir().join("agent.toml")
}

#[cfg(unix)]
#[derive(Subcommand, Debug, Clone, Copy)]
enum PackagesCommand {
    /// Read an `apply_updates` command the central server signed on stdin,
    /// check it, then refresh and upgrade with the host's apt or dnf the
    /// packages it names (all, security only or named). Exits with the
    /// package manager's code when it fails.
    Update,
    /// Read a `software` command the central server signed on stdin, check
    /// it and `commands.software`, then install or remove its packages
    /// with the host's apt or dnf (ADR-0188).
    Software,
}

#[cfg(unix)]
#[derive(Subcommand, Debug, Clone, Copy)]
enum SnapshotsCommand {
    /// Print the system volumes (/, /usr, /var, /opt, /boot) and
    /// MonitorFlow's snapshots of them, as JSON.
    Inspect,
    /// Read a `take_snapshot` command the central server signed on stdin
    /// and snapshot every system volume on LVM or ZFS under the name it
    /// gives, if there is room.
    Take,
    /// Read a `delete_snapshot` command the central server signed on stdin
    /// and delete MonitorFlow's snapshots of the name it gives.
    Delete,
}

#[cfg(unix)]
#[derive(Subcommand, Debug, Clone, Copy)]
enum SelfUpdateStep {
    /// The watchdog, started by `self-update` in a transient systemd unit.
    #[command(hide = true)]
    Watch,
}

#[cfg(unix)]
#[derive(Subcommand, Debug, Clone, Copy)]
enum MajorUpgradeStep {
    /// The upgrade's steps, started by `major-upgrade` in a transient
    /// systemd unit.
    #[command(hide = true)]
    Run,
    /// Print the checks before upgrading to the next release, as the
    /// server's page shows them; reads only, as any user.
    Checks,
}

#[cfg(unix)]
#[derive(Subcommand, Debug, Clone, Copy, PartialEq, Eq)]
enum Toggle {
    On,
    Off,
}

#[cfg(unix)]
#[derive(Subcommand, Debug, Clone, Copy)]
enum SourcesCommand {
    /// Read a `configure_sources` command the central server signed on
    /// stdin, point the package manager at the mirror it names and check
    /// it with `apt-get update` or `dnf makecache`; reverts on failure.
    Apply,
    /// Restore the sources `apply` changed, on a signed `revert_sources`
    /// command read on stdin.
    Revert,
}

#[derive(Subcommand, Debug)]
enum SensorsCommand {
    /// Collect each sensor twice, one second apart, and print the second
    /// round. Needs no configuration; when the agent's configuration file
    /// exists, its `[sensors]` limits apply (script and log directories).
    ///
    /// Examples: `sensors probe systemd --param units=ssh,cron`,
    /// `sensors probe script --param script=check_backup --param args=-w,2`,
    /// `sensors probe log --param path=/var/log/syslog --param pattern=error`
    /// (counts the lines written during the second between the rounds).
    Probe {
        /// Sensor kinds to run; when empty, every kind that needs no
        /// parameters.
        kinds: Vec<String>,
        /// A parameter as `name=value`, given to every kind listed.
        #[arg(long = "param", value_name = "NAME=VALUE", value_parser = parse_param)]
        params: Vec<(String, String)>,
    },
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    // A worker speaks on its stdout: nothing else may write there, and it
    // needs no runtime.
    if let Some(Command::RemoteFilesWorker { max_transfer_bytes }) = cli.command {
        return Ok(monitorflow_agent::remote::files::run(
            std::io::stdin().lock(),
            std::io::stdout(),
            max_transfer_bytes,
        )?);
    }
    // The service dispatcher blocks this thread; the runtime starts in
    // the service's own thread.
    #[cfg(windows)]
    match cli.command {
        Some(Command::Service) => return service::run(cli.config),
        Some(Command::UpdateService) => return update_service::run(),
        _ => {}
    }
    tokio::runtime::Runtime::new()?.block_on(console(cli))
}

/// Started from a shell, or by systemd: a subcommand, or the agent until
/// a signal.
async fn console(cli: Cli) -> anyhow::Result<()> {
    match cli.command {
        Some(Command::Sensors(SensorsCommand::Probe { kinds, params })) => {
            let local = probe_limits(&cli.config)?;
            return probe(kinds, params.into_iter().collect(), &local).await;
        }
        #[cfg(unix)]
        Some(Command::Sources(command)) => {
            let path = cli.config.clone();
            return tokio::task::spawn_blocking(move || sources(&path, command)).await?;
        }
        #[cfg(unix)]
        Some(Command::Packages(PackagesCommand::Update)) => {
            return packages_update(cli.config.clone()).await
        }
        #[cfg(unix)]
        Some(Command::Packages(PackagesCommand::Software)) => {
            return packages_software(cli.config.clone()).await
        }
        #[cfg(unix)]
        Some(Command::Snapshots(command)) => {
            let path = cli.config.clone();
            return tokio::task::spawn_blocking(move || snapshots(&path, command)).await?;
        }
        #[cfg(unix)]
        Some(Command::RootAction) => return root_action(cli.config.clone()).await,
        #[cfg(unix)]
        Some(Command::AiCommands { action }) => {
            let AiCommandsAction::RootActions { state } = action;
            return set_root_actions(&cli.config, state == OnOff::On).await;
        }
        #[cfg(unix)]
        Some(Command::MajorUpgrade { step }) => {
            return major_upgrade(cli.config.clone(), step).await
        }
        #[cfg(unix)]
        Some(Command::MajorUpgrades { state }) => {
            use monitorflow_agent::major_upgrade::helper;
            let on = state == Toggle::On;
            let path = cli.config.clone();
            let changed = tokio::task::spawn_blocking(move || helper::set_consent(&path, on))
                .await?
                .map_err(anyhow::Error::msg)?;
            let what = if on {
                "major upgrades from the web interface are allowed"
            } else {
                "major upgrades from the web interface are refused"
            };
            report(
                &cli.config,
                what,
                changed,
                "the web interface shows it once the agent restarts: systemctl restart monitorflow-agent",
            );
            return Ok(());
        }
        #[cfg(unix)]
        Some(Command::RemoteShell) => {
            let now = monitorflow_agent::self_update::unix_ms();
            let path = cli.config.clone();
            // Returns only when refused; the shell replaced it otherwise.
            let refused = tokio::task::spawn_blocking(move || {
                monitorflow_agent::remote::helper::run(&path, now)
            })
            .await?;
            let Err(error) = refused;
            eprintln!("monitorflow: remote terminal refused: {error}");
            std::process::exit(1);
        }
        #[cfg(unix)]
        Some(Command::RemoteFiles) => {
            let now = monitorflow_agent::self_update::unix_ms();
            let path = cli.config.clone();
            // Returns only when refused; the worker replaced it otherwise.
            let refused = tokio::task::spawn_blocking(move || {
                monitorflow_agent::remote::files::helper::run(&path, now)
            })
            .await?;
            let Err(error) = refused;
            eprintln!("monitorflow: file transfers refused: {error}");
            std::process::exit(1);
        }
        #[cfg(unix)]
        Some(Command::RemoteChange) => return remote_change(cli.config.clone()).await,
        #[cfg(unix)]
        Some(Command::PinCa) => {
            let config: AgentConfig = config::load(&cli.config)?;
            let place = monitorflow_agent::helper_trust::Place::agent(&config.tls_paths());
            let token = config.enrollment_token.as_ref().map(|t| t.expose());
            return pin_ca(&place, token);
        }
        #[cfg(unix)]
        Some(Command::SelfUpdate { step }) => {
            let path = cli.config.clone();
            return tokio::task::spawn_blocking(move || self_update(&path, step)).await?;
        }
        #[cfg(windows)]
        Some(Command::Service | Command::UpdateService) => {
            unreachable!("started before the runtime")
        }
        #[cfg(windows)]
        Some(Command::AiCommands { action }) => {
            return set_ai_commands(&cli.config, action).await;
        }
        Some(Command::RemoteAccess {
            what: RemoteAccessWhat::Terminal { state },
        }) => {
            return set_remote_terminal(&cli.config, state == OnOff::On).await;
        }
        Some(Command::RemoteAccess {
            what: RemoteAccessWhat::Files { state },
        }) => {
            return set_remote_files(&cli.config, state == OnOff::On).await;
        }
        Some(Command::RemoteAccess {
            what: RemoteAccessWhat::Processes { access },
        }) => {
            return set_remote_tool(&cli.config, Tool::Processes, access.into()).await;
        }
        Some(Command::RemoteAccess {
            what: RemoteAccessWhat::Services { access },
        }) => {
            return set_remote_tool(&cli.config, Tool::Services, access.into()).await;
        }
        #[cfg(windows)]
        Some(Command::RemoteAccess {
            what: RemoteAccessWhat::Registry { access },
        }) => {
            return set_remote_tool(&cli.config, Tool::Registry, access.into()).await;
        }
        Some(Command::RemoteAccess {
            what: RemoteAccessWhat::TerminalUser { account },
        }) => {
            return set_terminal_user(&cli.config, account).await;
        }
        #[cfg(windows)]
        Some(Command::RemoteAccess {
            what: RemoteAccessWhat::Desktop { state },
        }) => {
            return set_remote_desktop(&cli.config, state == OnOff::On).await;
        }
        #[cfg(windows)]
        Some(Command::Scripts { state }) => {
            return set_scripts(&cli.config, state == OnOff::On).await;
        }
        Some(Command::Software { state }) => {
            return set_software(&cli.config, state == OnOff::On).await;
        }
        #[cfg(windows)]
        Some(Command::CheckDataFolder) => {
            use monitorflow_agent::packages::windows_update::{service_sid, AGENT_SERVICE};

            let dir = cli.config.parent().unwrap_or(Path::new(".")).to_owned();
            let agent = service_sid(AGENT_SERVICE);
            return tokio::task::spawn_blocking(move || {
                monitorflow_agent::data_folder::check(&dir, &agent)
            })
            .await?
            .map_err(|reason| {
                anyhow::anyhow!(
                    "{reason}. Someone other than an administrator made or changed it: check what \
                     it holds, or remove it, then install again"
                )
            });
        }
        Some(Command::InitConfig {
            upstream_url,
            enroll_url,
            enrollment_token,
        }) => {
            let settings =
                init_config::Settings::from_args(upstream_url, enroll_url, enrollment_token);
            let path = cli.config.clone();
            let outcome = tokio::task::spawn_blocking(move || {
                let outcome = init_config::write_new(&path, &settings)?;
                #[cfg(windows)]
                pin_installed_token(&path, &settings)?;
                anyhow::Ok(outcome)
            })
            .await??;
            let done = match outcome {
                init_config::Outcome::Written => "wrote",
                init_config::Outcome::Kept => "kept the existing",
            };
            println!("{done} {}", cli.config.display());
            return Ok(());
        }
        // Answered in `main`, before any runtime.
        Some(Command::RemoteFilesWorker { .. }) => unreachable!("handled in main"),
        None => {}
    }
    let config = load(&cli.config, Logs::Stdout)?;
    let (trigger, stop) = shutdown::channel();
    shutdown::on_signals(trigger).context("cannot install signal handlers")?;
    run(config, stop).await
}

/// Where the tool sessions' changes run (ADR-0241), and whether it is
/// there: on Linux the root helper, which sudo must know (asked once, and
/// only when a tool may change); on Windows the update service.
async fn tools_privileged(
    allowed: &monitorflow_agent::remote::Allowed,
) -> (Arc<dyn monitorflow_agent::remote::tools::Privileged>, bool) {
    use monitorflow_agent::remote::tools;
    #[cfg(unix)]
    {
        let sudo = tools::Sudo {
            tools: monitorflow_agent::packages::Tools::default(),
        };
        let changes = allowed.processes.changes() || allowed.services.changes();
        let there = changes && sudo.tools.sudo_allows(&tools::HELPER_ARGS).await;
        if changes && !there {
            tracing::warn!("{}", tools::OLD_SUDO_RULES);
        }
        (Arc::new(sudo), there)
    }
    #[cfg(windows)]
    {
        use monitorflow_agent::packages::windows_update::{pipe::PipeClient, PIPE_NAME};
        let _ = allowed;
        let service = Arc::new(PipeClient::new(PIPE_NAME));
        (Arc::new(tools::UpdateServiceChange { service }), true)
    }
}

/// What applies a change on this platform.
#[cfg(unix)]
const APPLIES_AT_ONCE: &str = "it applies at once, and the web interface shows it once the agent restarts: systemctl restart monitorflow-agent";
#[cfg(unix)]
const RESTART: &str = "systemctl restart monitorflow-agent";
#[cfg(windows)]
const RESTART: &str = "Restart-Service MonitorFlowAgent";

/// Says what a setter left in the configuration file at `path`: `what`,
/// and `then` when the file changed.
fn report(path: &Path, what: &str, changed: bool, then: &str) {
    if changed {
        println!("{what} in {}; {then}", path.display());
    } else {
        println!("{what} already ({})", path.display());
    }
}

/// `ai-commands`: sets the key in the configuration file. `on` and `off`
/// also forget what the web interface last set, so they win over it.
#[cfg(windows)]
async fn set_ai_commands(path: &Path, action: AiCommandsAction) -> anyhow::Result<()> {
    use monitorflow_agent::ai_commands::Key;

    let (key, on) = match action {
        AiCommandsAction::On => (Key::Shell, true),
        AiCommandsAction::Off => (Key::Shell, false),
        AiCommandsAction::FromWeb { state } => (Key::FromWeb, state == OnOff::On),
    };
    set_key(path, key, on).await
}

/// `software on|off`: sets `commands.software` and forgets the web
/// interface's "off" (ADR-0188): a choice made on the host wins.
#[cfg(windows)]
async fn set_software(path: &Path, on: bool) -> anyhow::Result<()> {
    set_key(path, monitorflow_agent::ai_commands::Key::Software, on).await
}

/// `software on|off`, as root: sets `commands.software`, which the root
/// helper reads at each change, and forgets the web interface's "off".
#[cfg(unix)]
async fn set_software(path: &Path, on: bool) -> anyhow::Result<()> {
    use monitorflow_agent::ai_commands::{self, Key, Outcome};

    let file = path.to_owned();
    let (outcome, config) =
        tokio::task::spawn_blocking(move || ai_commands::set(&file, Key::Software, on)).await??;
    let data_dir = config.data_dir.clone();
    let forgot =
        tokio::task::spawn_blocking(move || monitorflow_agent::software::forget(&data_dir))
            .await?
            .with_context(|| {
                format!(
                    "cannot remove the web interface's choice in {}",
                    config.data_dir.display()
                )
            })?;
    let what = if on {
        "the central server may install and remove software"
    } else {
        "the central server may not install or remove software"
    };
    let changed = outcome == Outcome::Changed || forgot;
    report(path, what, changed, APPLIES_AT_ONCE);
    Ok(())
}

/// Sets `commands.<key>` in the configuration file and says so.
#[cfg(windows)]
async fn set_key(
    path: &Path,
    key: monitorflow_agent::ai_commands::Key,
    on: bool,
) -> anyhow::Result<()> {
    use monitorflow_agent::ai_commands::{self, Key, Outcome};
    use monitorflow_agent::commands::ai_switch;

    let file = path.to_owned();
    let (outcome, config) =
        tokio::task::spawn_blocking(move || ai_commands::set(&file, key, on)).await??;
    let forget: Option<fn(&Path) -> std::io::Result<bool>> = match key {
        Key::Shell => Some(ai_switch::forget),
        Key::Software => Some(monitorflow_agent::software::forget),
        Key::FromWeb | Key::RootActions | Key::Scripts => None,
    };
    let forgot = match forget {
        Some(forget) => {
            let data_dir = config.data_dir.clone();
            tokio::task::spawn_blocking(move || forget(&data_dir))
                .await?
                .with_context(|| {
                    format!(
                        "cannot remove the web interface's choice in {}",
                        config.data_dir.display()
                    )
                })?
        }
        None => false,
    };
    let what = match (key, on) {
        (Key::Shell, true) => "AI commands are on",
        (Key::Shell, false) => "AI commands are off",
        (Key::FromWeb, true) => "the web interface may turn AI commands on and off",
        (Key::FromWeb, false) => "the web interface may only turn AI commands off",
        (Key::RootActions, _) => unreachable!("root actions are Linux only"),
        (Key::Scripts, _) => unreachable!("set by `scripts`"),
        (Key::Software, true) => "the central server may install and remove software",
        (Key::Software, false) => "the central server may not install or remove software",
    };
    let changed = outcome == Outcome::Changed || forgot;
    report(
        path,
        what,
        changed,
        &format!("restart the agent to apply it: {RESTART}"),
    );
    Ok(())
}

/// `ai-commands root-actions on|off`, as root: sets the consent the root
/// helper reads at each action (ADR-0181).
#[cfg(unix)]
async fn set_root_actions(path: &Path, on: bool) -> anyhow::Result<()> {
    use monitorflow_agent::ai_commands::{self, Key, Outcome};

    let file = path.to_owned();
    let (outcome, _) =
        tokio::task::spawn_blocking(move || ai_commands::set(&file, Key::RootActions, on))
            .await??;
    let what = if on {
        "AI commands may ask for root actions"
    } else {
        "AI root actions are refused"
    };
    report(path, what, outcome == Outcome::Changed, APPLIES_AT_ONCE);
    Ok(())
}

/// The root actions helper (ADR-0181), as root: checks the consent, the
/// signed command and the action before anything else, then prints each
/// run's command line and output, and the error last on stderr.
#[cfg(unix)]
async fn root_action(config: PathBuf) -> anyhow::Result<()> {
    use monitorflow_agent::helper_trust::Place;
    use monitorflow_agent::root_actions::helper::{self, Programs};

    let action = tokio::task::spawn_blocking(move || {
        let now = monitorflow_agent::self_update::unix_ms();
        helper::authorized(
            &config,
            &mut std::io::stdin().lock(),
            |config| Place::agent(&config.tls_paths()),
            now,
        )
    })
    .await??;
    let outcome = helper::execute(&action, &Programs::default()).await;
    let mut out = Printer::new();
    for run in &outcome.runs {
        out.run(&run.line, run.stdout.as_bytes(), run.stderr.as_bytes())?;
    }
    out.finish(outcome.error.as_ref(), 1)
}

/// The root side of the Processes and Services tabs' changes (ADR-0241),
/// as root: checks the consent and the signed command, applies it, and
/// prints the encoded answer on stdout, a refusal included.
#[cfg(unix)]
async fn remote_change(config: PathBuf) -> anyhow::Result<()> {
    use monitorflow_agent::helper_trust::Place;
    use monitorflow_agent::remote::tools::{self, helper};
    use prost::Message;
    use std::io::Write;

    let answer = tokio::task::spawn_blocking(move || {
        let now = monitorflow_agent::self_update::unix_ms();
        let place = |config: &AgentConfig| Place::agent(&config.tls_paths());
        match helper::authorized(&config, &mut std::io::stdin().lock(), place, now) {
            Ok((tool, command)) => tools::apply(tool, &command.payload),
            Err(refused) => refused,
        }
    })
    .await?;
    let mut out = std::io::stdout().lock();
    out.write_all(&answer.encode_to_vec())?;
    out.flush()?;
    Ok(())
}

/// What a root helper prints: each run's command line and output, its
/// notes, and its error last on stderr.
#[cfg(unix)]
struct Printer(std::io::StdoutLock<'static>, std::io::StderrLock<'static>);

#[cfg(unix)]
impl Printer {
    fn new() -> Self {
        Self(std::io::stdout().lock(), std::io::stderr().lock())
    }

    fn line(&mut self, line: impl std::fmt::Display) -> std::io::Result<()> {
        use std::io::Write;
        writeln!(self.0, "{line}")
    }

    fn run(&mut self, line: &str, stdout: &[u8], stderr: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        self.line(format_args!("$ {line}"))?;
        self.0.write_all(stdout)?;
        self.1.write_all(stderr)
    }

    /// Ends with `error` and exit code `code`, or with success.
    fn finish(mut self, error: Option<&impl std::fmt::Display>, code: i32) -> anyhow::Result<()> {
        use std::io::Write;
        self.0.flush()?;
        if let Some(error) = error {
            writeln!(self.1, "Error: {error}")?;
            self.1.flush()?;
            std::process::exit(code);
        }
        Ok(())
    }
}

/// `scripts on|off`: sets `commands.scripts` in the configuration file.
#[cfg(windows)]
async fn set_scripts(path: &Path, on: bool) -> anyhow::Result<()> {
    use monitorflow_agent::ai_commands::{self, Key, Outcome};

    let file = path.to_owned();
    let (outcome, _) =
        tokio::task::spawn_blocking(move || ai_commands::set(&file, Key::Scripts, on)).await??;
    let what = if on {
        "library scripts are allowed"
    } else {
        "library scripts are refused"
    };
    let then = format!("restart the agent to apply it: {RESTART}");
    report(path, what, outcome == Outcome::Changed, &then);
    Ok(())
}

/// `remote-access terminal on|off`: sets `remote.terminal`.
async fn set_remote_terminal(path: &Path, on: bool) -> anyhow::Result<()> {
    use monitorflow_agent::remote_access::{self, Outcome};

    let file = path.to_owned();
    let (outcome, _) = tokio::task::spawn_blocking(move || remote_access::set(&file, on)).await??;
    let what = if on {
        "remote terminals are allowed"
    } else {
        "remote terminals are refused"
    };
    let then = format!("restart the agent to apply it: {RESTART}");
    report(path, what, outcome == Outcome::Changed, &then);
    Ok(())
}

/// `remote-access files on|off`: sets `remote.files`.
async fn set_remote_files(path: &Path, on: bool) -> anyhow::Result<()> {
    use monitorflow_agent::remote_access::{self, Outcome};

    let file = path.to_owned();
    let (outcome, _) =
        tokio::task::spawn_blocking(move || remote_access::set_files(&file, on)).await??;
    let what = if on {
        "file transfers are allowed"
    } else {
        "file transfers are refused"
    };
    let then = format!("restart the agent to apply it: {RESTART}");
    report(path, what, outcome == Outcome::Changed, &then);
    Ok(())
}

/// `remote-access processes|services|registry off|read|change`: sets
/// the tool's key of `[remote]` (ADR-0241).
async fn set_remote_tool(
    path: &Path,
    tool: Tool,
    access: config::ToolAccess,
) -> anyhow::Result<()> {
    use monitorflow_agent::remote_access::{self, Outcome};

    let file = path.to_owned();
    let (outcome, _) =
        tokio::task::spawn_blocking(move || remote_access::set_tool(&file, tool, access)).await??;
    let what = match access {
        config::ToolAccess::Off => format!("the {} tab is refused", tool.name()),
        config::ToolAccess::Read => format!("the {} tab may read but not change", tool.name()),
        config::ToolAccess::Change => format!("the {} tab may read and change", tool.name()),
    };
    let then = format!("restart the agent to apply it: {RESTART}");
    report(path, &what, outcome == Outcome::Changed, &then);
    Ok(())
}

/// `remote-access desktop on|off`: sets `remote.desktop`, Windows only.
#[cfg(windows)]
async fn set_remote_desktop(path: &Path, on: bool) -> anyhow::Result<()> {
    use monitorflow_agent::remote_access::{self, Outcome};

    let file = path.to_owned();
    let (outcome, _) =
        tokio::task::spawn_blocking(move || remote_access::set_desktop(&file, on)).await??;
    let what = if on {
        "remote desktops are allowed"
    } else {
        "remote desktops are refused"
    };
    let then = format!("restart the agent to apply it: {RESTART}");
    report(path, what, outcome == Outcome::Changed, &then);
    Ok(())
}

/// `remote-access terminal-user <account>|none`: sets `remote.terminal_user`.
async fn set_terminal_user(path: &Path, account: String) -> anyhow::Result<()> {
    use monitorflow_agent::remote_access::{self, Outcome};

    let user = (account != "none").then_some(account);
    let file = path.to_owned();
    let chosen = user.clone();
    let (outcome, _) =
        tokio::task::spawn_blocking(move || remote_access::set_user(&file, chosen.as_deref()))
            .await??;
    let what = match &user {
        Some(user) if user == "root" => {
            "remote terminals run as root, with every right on this machine".to_owned()
        }
        Some(user) => format!("remote terminals run as {user}"),
        None => "remote terminals run as the agent's user".to_owned(),
    };
    report(
        path,
        &what,
        outcome == Outcome::Changed,
        "restart the agent to apply it",
    );
    Ok(())
}

/// Where the agent's logs go.
#[derive(Debug, Clone, Copy)]
enum Logs {
    Stdout,
    /// `<data_dir>/logs/agent.log`, for a Windows service.
    #[cfg(windows)]
    File,
}

/// Loads the configuration and starts logging.
fn load(path: &Path, logs: Logs) -> anyhow::Result<AgentConfig> {
    let config: AgentConfig = config::load(path)?;
    // Before enrolling, like the configuration's own checks.
    sensor_config::local(&config.sensors)?;
    match logs {
        Logs::Stdout => logging::init(&config.log),
        #[cfg(windows)]
        Logs::File => {
            let file = config.data_dir.join("logs").join("agent.log");
            logging::init_file(&config.log, &file)
                .with_context(|| format!("cannot open the log file {}", file.display()))?;
        }
    }
    tracing::info!(config = %path.display(), protocol = monitorflow_common::PROTOCOL_VERSION, "starting agent");
    // Secrets are redacted by their Debug impls.
    tracing::info!(effective = ?config, "configuration loaded");
    Ok(config)
}

/// The agent, until `stop` fires.
async fn run(config: AgentConfig, stop: Shutdown) -> anyhow::Result<()> {
    // Before enrolling: Windows fails here without spending a token.
    let host = os::detect().context("cannot start on this host")?;
    tracing::info!(hostname = %host.hostname, os_family = %host.os_family, os_version = %host.os_version, "host detected");
    if !host.package_manager {
        tracing::info!("no package manager to drive on this host: package updates are unavailable, monitoring works normally");
    }

    let identity = match enroll::ensure_identity(&config, Backoff::default(), stop.clone()).await {
        Ok(identity) => identity,
        Err(EnrollError::Shutdown) => return Ok(()),
        Err(error) => return Err(error).context("no usable agent identity"),
    };
    tracing::info!(peer = %identity.id, not_after = ?identity.not_after, "identity loaded");
    // The renewal task logs an expired certificate with the steps to enroll
    // again; the stream keeps retrying in case the operator does.
    let (renewal, updates) = Renewal::new(
        RenewalSettings::from_config(&config),
        config.tls_paths(),
        identity.clone(),
    );
    tokio::spawn(renewal.run(stop.clone()));
    let (stream_end, sensors_end) = sensor_config::link();
    let uplink = Uplink::new(UploadSettings::default());
    let following = updates.clone();
    let builtin = Builtin::from_config(&config.sensors, &config.data_dir)?;
    let plugin_checks = PluginChecks::new(
        identity.peer_id(),
        Arc::new(move || following.borrow().tls.ca_certs().to_vec()),
        config.plugins.clone(),
        builtin.port_targets().cloned(),
    )
    .with_state(config.data_dir.join("plugin-grants"));
    let plugin_checks = Arc::new(plugin_checks);
    let sensors = Sensors::new(
        Arc::new(builtin.with_plugins(plugin_checks)),
        ConfigFile::in_dir(&config.data_dir),
        uplink.clone(),
    );
    let sensors = tokio::spawn(sensors.run(sensors_end, stop.clone()));
    // System logs (ADR-0091); the Windows Event Log is a follow-up.
    #[cfg(unix)]
    let logs = {
        use monitorflow_agent::journald;
        let logs = Uplink::new(journald::upload_settings());
        journald::start(&config.data_dir, logs.clone(), stop.clone());
        logs
    };
    let mut handlers = Handlers::default();
    let software = software_handlers(&config, &mut handlers).await;
    let latest_report = platform_handlers(&config, &host, &software, &mut handlers, &stop);
    let ai_switch = ai_handlers(&config, &mut handlers);
    #[cfg(unix)]
    root_action_handler(&config, &ai_switch, &mut handlers).await;
    handlers.register(
        monitorflow_common::command::RUN_SCRIPT,
        Arc::new(monitorflow_agent::commands::script::ScriptHandler::new(
            config.commands.scripts,
        )),
    );
    // Remote terminals and desktops (ADR-0190), only where the host
    // allowed each.
    use monitorflow_agent::remote::{self, Allowed, RemoteSessionHandler, Spawners};
    use monitorflow_common::remote_tools::Tool;
    // The registry is Windows' only.
    let tool = |tool: Tool| match tool.on_linux() || cfg!(windows) {
        true => tool.access(&config.remote),
        false => monitorflow_common::config::ToolAccess::Off,
    };
    let allowed = Allowed {
        terminal: config.remote.terminal,
        desktop: config.remote.desktop && cfg!(windows),
        files: config.remote.files,
        processes: tool(Tool::Processes),
        services: tool(Tool::Services),
        registry: tool(Tool::Registry),
    };
    let (privileged, privileged_there) = tools_privileged(&allowed).await;
    let (remote, remote_end) = remote::link(
        allowed,
        Box::new(updates.clone()),
        Spawners {
            terminal: remote::platform_spawner(config.remote.terminal_user.clone()),
            desktop: remote::desktop::spawner(),
            files: remote::files::spawner(config.remote.terminal_user.clone()),
            tools: remote::tools::spawner(privileged),
        },
        remote::platform_announce(),
    );
    // The Processes, Services and Registry tabs (ADR-0241), each where
    // the host allowed it; their changes run inside their sessions only.
    for tool in Tool::ALL {
        if !tool.on_linux() && cfg!(unix) {
            for kind in [tool.session_kind(), tool.change_kind()] {
                handlers.register(
                    kind,
                    Arc::new(monitorflow_agent::commands::unsupported::Unsupported::new(
                        "the registry",
                        "Linux",
                    )),
                );
            }
            continue;
        }
        handlers.register(
            tool.session_kind(),
            Arc::new(RemoteSessionHandler::tool(remote.clone(), tool)),
        );
        handlers.register(
            tool.change_kind(),
            Arc::new(remote::tools::ChangeHandler::new(
                tool,
                allowed.tool(tool).changes(),
                privileged_there,
            )),
        );
    }
    #[cfg(windows)]
    handlers.register(
        monitorflow_common::command::REMOTE_DESKTOP,
        Arc::new(RemoteSessionHandler::desktop(remote.clone())),
    );
    #[cfg(not(windows))]
    handlers.register(
        monitorflow_common::command::REMOTE_DESKTOP,
        Arc::new(monitorflow_agent::commands::unsupported::Unsupported::new(
            "remote desktops",
            "Linux",
        )),
    );
    // Files sessions (ADR-0198), only where the host allowed them.
    handlers.register(
        monitorflow_common::command::REMOTE_FILES,
        Arc::new(RemoteSessionHandler::files(remote.clone())),
    );
    handlers.register(
        monitorflow_common::command::REMOTE_SESSION,
        Arc::new(RemoteSessionHandler::new(remote)),
    );
    let reporting = handlers.clone();
    let (commands_stream, commands_end) = commands::link();
    let ca_certs =
        tls::load_certs(&config.tls_paths().ca_cert).context("loading the CA certificate")?;
    let dispatcher = Dispatcher::new(
        identity.peer_id(),
        ca_certs,
        handlers,
        Journal::in_dir(&config.data_dir),
        DispatcherSettings::default(),
    )
    .following(updates.clone());
    // Answers a self_update the restart interrupted (ADR-0053).
    let dispatcher = dispatcher.with_resumer(Arc::new(StatusResumer::new(
        &monitorflow_agent::self_update::state_dir(),
    )));
    tokio::spawn(dispatcher.run(commands_end, stop.clone()));
    // The stream only returns on shutdown or a local error.
    let data_dir = config.data_dir.clone();
    let record_connected = Arc::new(move || {
        let data_dir = data_dir.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(error) = Connected::record(&data_dir) {
                tracing::warn!(%error, "cannot record the connection for self-updates");
            }
        });
    });
    let hostname = os::watch_hostname(host.hostname.clone(), stop.clone());
    let mut agent = Agent::new(StreamSettings::from_config(&config), identity, host)
        .on_open(record_connected)
        .follow(updates)
        .with_hostname(hostname)
        .with_sensors(stream_end)
        .with_upload(uplink)
        .with_commands(commands_stream)
        .with_remote(remote_end)
        .with_command_handlers(
            reporting,
            either_changed(ai_switch.subscribe(), software.switch.subscribe()),
        );
    if let Some(reports) = latest_report {
        agent = agent.with_reports(reports);
    }
    #[cfg(unix)]
    {
        agent = agent.with_logs(logs);
    }
    // What runs here, for check recommendations (ADR-0134, ADR-0231).
    let (discovery, reports) = monitorflow_agent::discovery::Discovery::new();
    let schedule = discovery.schedule();
    tokio::spawn(discovery.run(stop.clone()));
    agent = agent
        .with_discovery(reports)
        .with_discovery_settings(schedule);
    // What the machine is made of and runs (ADR-0187).
    let (inventory, snapshots) = monitorflow_agent::inventory::Collector::new();
    tokio::spawn(inventory.run(stop.clone()));
    agent = agent.with_inventory(snapshots);
    let result = agent.run(stop).await.context("cannot connect upstream");
    if result.is_ok() {
        let _ = sensors.await;
    }
    result
}

/// Fires each time `a` or `b` does, so a new `Hello` reports either change.
fn either_changed(
    mut a: tokio::sync::watch::Receiver<()>,
    mut b: tokio::sync::watch::Receiver<()>,
) -> tokio::sync::watch::Receiver<()> {
    let (sender, receiver) = tokio::sync::watch::channel(());
    tokio::spawn(async move {
        loop {
            let open = tokio::select! {
                changed = a.changed() => changed.is_ok(),
                changed = b.changed() => changed.is_ok(),
            };
            if !open || sender.send(()).is_err() {
                break;
            }
        }
    });
    receiver
}

/// Whether software installs are allowed (ADR-0188), and whether sudo
/// knows the Linux helper.
struct Software {
    switch: Arc<monitorflow_agent::software::SoftwareSwitch>,
    #[cfg_attr(windows, allow(dead_code))]
    sudo_rule: bool,
}

/// `software_off`, and the state the `software` handlers read: the
/// host's consent and the web interface's "off".
async fn software_handlers(config: &AgentConfig, handlers: &mut Handlers) -> Software {
    use monitorflow_agent::software::{SoftwareOffHandler, SoftwareSwitch};

    let switch = Arc::new(SoftwareSwitch::load(
        config.commands.software,
        &config.data_dir,
    ));
    handlers.register(
        monitorflow_common::command::SOFTWARE_OFF,
        Arc::new(SoftwareOffHandler::new(switch.clone())),
    );
    #[cfg(unix)]
    let sudo_rule = {
        use monitorflow_agent::software::linux;
        let tools = monitorflow_agent::packages::Tools::default();
        let rule = switch.consent() && linux::sudo_rule(&tools).await;
        if switch.consent() && !rule {
            tracing::warn!("{}", linux::OLD_SUDO_RULES);
        }
        rule
    };
    #[cfg(windows)]
    let sudo_rule = false;
    Software { switch, sudo_rule }
}

/// `shell` and `ai_commands`, which share whether AI commands are on:
/// `commands.shell`, or what the server last set (ADR-0098).
fn ai_handlers(config: &AgentConfig, handlers: &mut Handlers) -> Arc<AiSwitch> {
    use monitorflow_agent::commands::ai_switch::AiSwitchHandler;
    use monitorflow_agent::commands::shell::ShellHandler;
    use monitorflow_common::command;

    let switch = Arc::new(AiSwitch::load(
        config.commands.shell,
        config.commands.from_web,
        &config.data_dir,
    ));
    handlers.register(
        command::SHELL,
        Arc::new(ShellHandler::switched(switch.clone())),
    );
    handlers.register(
        command::AI_COMMANDS,
        Arc::new(AiSwitchHandler::new(switch.clone())),
    );
    switch
}

/// `root_action` (ADR-0181), on while AI commands are and the host allowed
/// root actions; sudo is asked once whether its rules know the helper.
#[cfg(unix)]
async fn root_action_handler(
    config: &AgentConfig,
    switch: &Arc<AiSwitch>,
    handlers: &mut Handlers,
) {
    use monitorflow_agent::packages::Tools;
    use monitorflow_agent::root_actions::{self, RootActionHandler};
    use monitorflow_common::command;

    let tools = Tools::default();
    let allowed = config.commands.root_actions;
    let sudo_rule = allowed && root_actions::sudo_rule(&tools).await;
    if allowed && !sudo_rule {
        tracing::warn!("{}", root_actions::OLD_SUDO_RULES);
    }
    handlers.register(
        command::ROOT_ACTION,
        Arc::new(RootActionHandler::new(
            switch.clone(),
            allowed,
            sudo_rule,
            tools,
        )),
    );
}

/// Package reports every `packages.report_interval`, and the handlers of
/// `apply_updates` and the source commands; returns the reports
/// for the stream. Without a package manager there are no reports, and
/// the package commands are refused as unsupported (ADR-0063).
#[cfg(unix)]
fn platform_handlers(
    config: &AgentConfig,
    host: &HostInfo,
    software: &Software,
    handlers: &mut Handlers,
    stop: &Shutdown,
) -> Option<tokio::sync::watch::Receiver<Option<monitorflow_common::proto::v1::PackageReport>>> {
    use monitorflow_agent::commands::unsupported::Unsupported;
    use monitorflow_agent::packages::{
        self, ApplyUpdatesHandler, Reports, SourcesAction, SourcesHandler, Tools,
    };
    use monitorflow_agent::snapshots::{SnapshotAction, SnapshotHandler};
    use monitorflow_common::command;

    let tools = Tools::default();
    let manager =
        packages::for_family(host.os_family, tools.clone()).filter(|_| host.package_manager);
    let latest_report = manager.map(|manager| {
        let (reports, latest_report) = Reports::new(manager.clone());
        let report_every = Duration::from_secs(config.packages.report_interval);
        tokio::spawn(reports.clone().run(report_every, stop.clone()));
        handlers.register(
            command::APPLY_UPDATES,
            Arc::new(ApplyUpdatesHandler::new(
                manager.clone(),
                reports.clone(),
                tools.clone(),
            )),
        );
        for (kind, action) in [
            (command::CONFIGURE_SOURCES, SourcesAction::Apply),
            (command::REVERT_SOURCES, SourcesAction::Revert),
        ] {
            let handler = SourcesHandler::new(action, host.os_family, tools.clone())
                .with_reports(reports.clone());
            handlers.register(kind, Arc::new(handler));
        }
        for (kind, action) in [
            (command::TAKE_SNAPSHOT, SnapshotAction::Take),
            (command::DELETE_SNAPSHOT, SnapshotAction::Delete),
        ] {
            let handler = SnapshotHandler::new(action, tools.clone(), reports.clone());
            handlers.register(kind, Arc::new(handler));
        }
        major_upgrade_handler(config, host, &tools, &reports, handlers, stop);
        handlers.register(
            command::SOFTWARE,
            Arc::new(
                monitorflow_agent::software::linux::LinuxSoftwareHandler::new(
                    software.switch.clone(),
                    host.os_family,
                    software.sudo_rule,
                    manager,
                    reports,
                    tools.clone(),
                ),
            ),
        );
        latest_report
    });
    if latest_report.is_none() {
        for (kind, what) in [
            (command::MAJOR_UPGRADE, "major upgrades"),
            (command::LEAPP_PREUPGRADE, "leapp preupgrade"),
            (command::APPLY_UPDATES, "package updates"),
            (command::CONFIGURE_SOURCES, "package sources"),
            (command::REVERT_SOURCES, "package sources"),
            (command::TAKE_SNAPSHOT, "snapshots"),
            (command::DELETE_SNAPSHOT, "snapshots"),
            (command::SOFTWARE, "software installs"),
        ] {
            handlers.register(kind, Arc::new(Unsupported::new(what, "this system")));
        }
    }
    handlers.register(
        command::SELF_UPDATE,
        Arc::new(self_update::handler::SelfUpdateHandler::new(
            self_update::handler::SudoHelper {
                tools,
                product: self_update::AGENT,
            },
        )),
    );
    latest_report
}

/// `major_upgrade` (ADR-0182) on the Debian and RHEL families, accepted where the host allowed
/// it and sudo knows the helper, and the watch that reports each phase of
/// an upgrade; refused as unsupported on other families.
#[cfg(unix)]
fn major_upgrade_handler(
    config: &AgentConfig,
    host: &HostInfo,
    tools: &monitorflow_agent::packages::Tools,
    reports: &monitorflow_agent::packages::Reports,
    handlers: &mut Handlers,
    stop: &Shutdown,
) {
    use monitorflow_agent::commands::unsupported::Unsupported;
    use monitorflow_agent::major_upgrade::handler::{self, MajorUpgradeHandler};
    use monitorflow_agent::major_upgrade::state::STATE_DIR;
    use monitorflow_common::command;

    if !matches!(host.os_family, os::OsFamily::Debian | os::OsFamily::Rhel) {
        handlers.register(
            command::MAJOR_UPGRADE,
            Arc::new(Unsupported::new("major upgrades", "this distribution yet")),
        );
    }
    // leapp is the RHEL family's only.
    if host.os_family != os::OsFamily::Rhel {
        handlers.register(
            command::LEAPP_PREUPGRADE,
            Arc::new(Unsupported::new("leapp preupgrade", "this distribution")),
        );
    }
    if !matches!(host.os_family, os::OsFamily::Debian | os::OsFamily::Rhel) {
        return;
    }
    let rhel = host.os_family == os::OsFamily::Rhel;
    tokio::spawn(handler::watch(
        reports.clone(),
        STATE_DIR.into(),
        stop.clone(),
    ));
    let allowed = config.packages.major_upgrades;
    let (tools, reports) = (tools.clone(), reports.clone());
    let slot = Arc::new(MajorUpgradeHandler::new(
        tools.clone(),
        reports.clone(),
        false,
    ));
    handlers.register(command::MAJOR_UPGRADE, slot);
    if rhel {
        handlers.register(
            command::LEAPP_PREUPGRADE,
            Arc::new(MajorUpgradeHandler::preupgrade(
                tools.clone(),
                reports.clone(),
                false,
            )),
        );
    }
    if allowed {
        // Asked once, like the root actions' rule: an old sudoers file
        // keeps the kind refused, with the reason in the log.
        let rule = tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(handler::sudo_rule(&tools))
        });
        if rule {
            if rhel {
                handlers.register(
                    command::LEAPP_PREUPGRADE,
                    Arc::new(MajorUpgradeHandler::preupgrade(
                        tools.clone(),
                        reports.clone(),
                        true,
                    )),
                );
            }
            handlers.register(
                command::MAJOR_UPGRADE,
                Arc::new(MajorUpgradeHandler::new(tools, reports, true)),
            );
        } else {
            tracing::warn!("{}", handler::OLD_SUDO_RULES);
        }
    }
}

/// Windows Update reports and `apply_updates` through the update service
/// (ADR-0049); the source commands are refused as unsupported (ADR-0047).
/// `shell` runs with Windows PowerShell (ADR-0084).
#[cfg(windows)]
fn platform_handlers(
    config: &AgentConfig,
    _host: &HostInfo,
    software: &Software,
    handlers: &mut Handlers,
    stop: &Shutdown,
) -> Option<tokio::sync::watch::Receiver<Option<monitorflow_common::proto::v1::PackageReport>>> {
    use monitorflow_agent::commands::unsupported::Unsupported;
    use monitorflow_agent::packages::windows_update::client::{
        MsiPackages, SoftwareHandler, WindowsApplyHandler, WindowsUpdates,
    };
    use monitorflow_agent::packages::windows_update::{pipe::PipeClient, PIPE_NAME};
    use monitorflow_agent::packages::Reports;
    use monitorflow_agent::self_update::handler::{SelfUpdateHandler, UpdateServiceInstaller};
    use monitorflow_common::command;

    let service = Arc::new(PipeClient::new(PIPE_NAME));
    let (reports, latest_report) = Reports::new(Arc::new(WindowsUpdates::new(service.clone())));
    let report_every = Duration::from_secs(config.packages.report_interval);
    tokio::spawn(reports.clone().run(report_every, stop.clone()));
    handlers.register(
        command::APPLY_UPDATES,
        Arc::new(WindowsApplyHandler::new(service.clone(), reports.clone())),
    );
    handlers.register(
        command::SOFTWARE,
        Arc::new(SoftwareHandler::new(
            service.clone(),
            reports,
            software.switch.clone(),
        )),
    );
    handlers.register(
        command::SOFTWARE_MSI,
        Arc::new(MsiPackages::new(software.switch.clone())),
    );
    handlers.register(
        command::SELF_UPDATE,
        Arc::new(SelfUpdateHandler::new(UpdateServiceInstaller {
            service,
            data_dir: config.data_dir.clone(),
        })),
    );
    for (kind, what) in [
        (command::CONFIGURE_SOURCES, "package sources"),
        (command::REVERT_SOURCES, "package sources"),
        (command::TAKE_SNAPSHOT, "snapshots"),
        (command::DELETE_SNAPSHOT, "snapshots"),
        (command::ROOT_ACTION, "AI root actions"),
    ] {
        handlers.register(kind, Arc::new(Unsupported::new(what, "Windows")));
    }
    Some(latest_report)
}

/// What every root helper does first (ADR-0108): reads the command the
/// central server signed from stdin and checks it against the helper's
/// own trust anchor, as a command of `kind` for this server, not expired
/// and not run before. The helper acts on the returned payload only.
#[cfg(unix)]
fn signed_command(
    config: &Path,
    kind: &str,
) -> anyhow::Result<monitorflow_common::proto::v1::Command> {
    signed_command_of(config, &[kind])
}

/// [`signed_command`] for a helper that serves several kinds: the kind
/// the request names, if it is one of `kinds`, which the check then
/// verifies with the rest of the signed command.
#[cfg(unix)]
fn signed_command_of(
    config: &Path,
    kinds: &[&str],
) -> anyhow::Result<monitorflow_common::proto::v1::Command> {
    use monitorflow_agent::helper_trust::{authorize, HelperRequest, Place};

    let request = HelperRequest::read(&mut std::io::stdin().lock())?;
    let named = request.command.as_ref().map(|c| c.kind.as_str());
    let kind = kinds
        .iter()
        .copied()
        .find(|k| Some(*k) == named)
        .unwrap_or(kinds[0]);
    let config: AgentConfig = config::load(config)?;
    let place = Place::agent(&config.tls_paths());
    let now = monitorflow_agent::self_update::unix_ms();
    Ok(authorize(&place, &request, kind, now)?)
}

/// The major upgrade helper (ADR-0182), as root. Without a step: checks
/// the signed command, the consent, the releases and the server, then
/// starts the unit, printing each check and the error last on stderr.
/// `run`: the unit's steps.
#[cfg(unix)]
async fn major_upgrade(config: PathBuf, step: Option<MajorUpgradeStep>) -> anyhow::Result<()> {
    use monitorflow_agent::major_upgrade::checks::Host;
    use monitorflow_agent::major_upgrade::helper::{self, Paths, System};
    use monitorflow_agent::major_upgrade::state::STATE_DIR;
    use monitorflow_common::command::{LEAPP_PREUPGRADE, MAJOR_UPGRADE};
    use monitorflow_common::major_upgrade::Method;

    if let Some(MajorUpgradeStep::Checks) = step {
        return tokio::task::spawn_blocking(|| -> anyhow::Result<()> {
            let release = os::detect_from(None).os_version;
            let Some(upgrade) = monitorflow_common::major_upgrade::next(&release) else {
                anyhow::bail!("this agent knows no next release for {release}");
            };
            let upgradable = match upgrade.method {
                Method::Leapp => dnf_upgradable(false)?,
                Method::Apt | Method::ReleaseUpgrade => apt_upgradable(false)?,
            };
            println!("{} to {}", upgrade.from_label(), upgrade.to_label());
            for line in monitorflow_agent::major_upgrade::handler::describe(upgrade, upgradable) {
                println!("{line}");
            }
            Ok(())
        })
        .await?;
    }
    if !rustix::process::geteuid().is_root() {
        anyhow::bail!("run as root, as the agent does through sudo");
    }
    let dir = Path::new(STATE_DIR);
    if let Some(MajorUpgradeStep::Run) = step {
        return tokio::task::spawn_blocking(move || {
            monitorflow_agent::major_upgrade::state::check_owned(dir)?;
            let mut system = System::new(dir)?;
            let paths = Paths {
                root: "/".into(),
                state_dir: dir.into(),
            };
            let state = helper::run(&paths, &mut system, monitorflow_agent::self_update::unix_ms)
                .map_err(anyhow::Error::msg)?;
            if !state.error.is_empty() {
                anyhow::bail!("{}", state.error);
            }
            Ok(())
        })
        .await?;
    }
    let outcome = tokio::task::spawn_blocking(move || -> anyhow::Result<helper::Started> {
        let command = signed_command_of(&config, &[MAJOR_UPGRADE, LEAPP_PREUPGRADE])?;
        if !helper::consent(&config).map_err(anyhow::Error::msg)? {
            anyhow::bail!(
                "major upgrades are not allowed on this server: {}",
                helper::ALLOW_LINE
            );
        }
        let running = os::detect_from(None).os_version;
        let upgrade = helper::requested(&command.payload, &running).map_err(anyhow::Error::msg)?;
        let now = monitorflow_agent::self_update::unix_ms();
        if command.kind == LEAPP_PREUPGRADE {
            return helper::start_preupgrade(
                &command.command_id,
                upgrade,
                &Host::new(upgrade.method),
                dir,
                now,
            )
            .map_err(anyhow::Error::msg);
        }
        let upgradable = match upgrade.method {
            Method::Leapp => dnf_upgradable(true)?,
            Method::Apt | Method::ReleaseUpgrade => apt_upgradable(true)?,
        };
        helper::start(
            &command.command_id,
            upgrade,
            &Host::new(upgrade.method),
            upgradable,
            dir,
            now,
        )
        .map_err(anyhow::Error::msg)
    })
    .await?;
    match outcome {
        Ok(started) => {
            for line in started.lines {
                println!("{line}");
            }
            Ok(())
        }
        Err(error) => {
            eprintln!("Error: {error}");
            std::process::exit(1);
        }
    }
}

/// Updates of the current release apt would install, after a refresh of
/// its lists when `refresh` (as root): the helper's checks read fresh ones.
#[cfg(unix)]
fn apt_upgradable(refresh: bool) -> anyhow::Result<usize> {
    use monitorflow_agent::packages::apt::parse_simulation;

    if refresh {
        refresh_apt()?;
    }
    let simulation = std::process::Command::new("/usr/bin/apt-get")
        .args(["-s", "-q", "dist-upgrade"])
        .env("LC_ALL", "C")
        .output()
        .context("cannot run apt-get -s dist-upgrade")?;
    Ok(
        parse_simulation(&String::from_utf8_lossy(&simulation.stdout))
            .iter()
            .filter(|c| c.installed.is_some())
            .count(),
    )
}

#[cfg(unix)]
fn refresh_apt() -> anyhow::Result<()> {
    let refresh = std::process::Command::new("/usr/bin/apt-get")
        .args(["-q", "update"])
        .env("LC_ALL", "C")
        .output()
        .context("cannot run apt-get update")?;
    if !refresh.status.success() {
        anyhow::bail!(
            "`apt-get update` failed: {}",
            String::from_utf8_lossy(&refresh.stderr).trim()
        );
    }
    Ok(())
}

/// Updates of the current release dnf would install, with fresh metadata
/// when `refresh` (as root), else the cached one. `dnf check-update`
/// exits 100 when there are some.
#[cfg(unix)]
fn dnf_upgradable(refresh: bool) -> anyhow::Result<usize> {
    use monitorflow_agent::packages::dnf::parse_check_update;

    let metadata = if refresh { "--refresh" } else { "-C" };
    let run = std::process::Command::new("/usr/bin/dnf")
        .args(["-q", metadata, "check-update"])
        .env("LC_ALL", "C")
        .output()
        .context("cannot run dnf check-update")?;
    match run.status.code() {
        Some(0) => Ok(0),
        Some(100) => Ok(parse_check_update(&String::from_utf8_lossy(&run.stdout)).len()),
        code => anyhow::bail!(
            "`dnf check-update` exited with {}: {}",
            code.unwrap_or(-1),
            String::from_utf8_lossy(&run.stderr).trim()
        ),
    }
}

/// Prints the changed paths and the backup directory, one per line.
#[cfg(unix)]
fn sources(config: &Path, command: SourcesCommand) -> anyhow::Result<()> {
    use monitorflow_agent::packages::sources::{self, SystemCheck};
    use monitorflow_common::command::{CONFIGURE_SOURCES, REVERT_SOURCES};
    use monitorflow_common::proto::v1::ConfigureSources;
    use prost::Message;

    let root = std::path::Path::new("/");
    let outcome = match command {
        SourcesCommand::Apply => {
            let command = signed_command(config, CONFIGURE_SOURCES)?;
            let spec = ConfigureSources::decode(command.payload.as_slice())
                .context("the payload is not a ConfigureSources message")?;
            sources::apply(&spec, root, &SystemCheck::default())?
        }
        SourcesCommand::Revert => {
            signed_command(config, REVERT_SOURCES)?;
            sources::revert(root)?
        }
    };
    for path in &outcome.changed {
        println!("changed {}", path.display());
    }
    if let Some(dir) = &outcome.backup {
        println!("backup {}", dir.display());
    }
    Ok(())
}

/// The snapshots helper (ADR-0094), as root. `take` and `delete` check
/// the request before anything else, then print each run's command line
/// and output, and the error last on stderr, like `packages update`.
#[cfg(unix)]
fn snapshots(config: &Path, command: SnapshotsCommand) -> anyhow::Result<()> {
    use monitorflow_agent::snapshots::handler::SnapshotAction;
    use monitorflow_agent::snapshots::helper::{self, Host};
    use monitorflow_common::command::{DELETE_SNAPSHOT, TAKE_SNAPSHOT};

    let host = Host::default();
    let outcome = match command {
        SnapshotsCommand::Inspect => {
            let inventory = helper::inspect(&host)?;
            println!("{}", serde_json::to_string_pretty(&inventory)?);
            return Ok(());
        }
        SnapshotsCommand::Take => {
            let command = signed_command(config, TAKE_SNAPSHOT)?;
            let name = SnapshotAction::Take
                .name(&command.payload)
                .map_err(anyhow::Error::msg)?;
            helper::take(&host, &name)
        }
        SnapshotsCommand::Delete => {
            let command = signed_command(config, DELETE_SNAPSHOT)?;
            let name = SnapshotAction::Delete
                .name(&command.payload)
                .map_err(anyhow::Error::msg)?;
            helper::delete(&host, &name)
        }
    };
    let mut out = Printer::new();
    for run in &outcome.runs {
        out.run(&run.line, run.stdout.as_bytes(), run.stderr.as_bytes())?;
    }
    if let Some(note) = &outcome.note {
        out.line(note)?;
    }
    out.finish(outcome.error.as_ref(), 1)
}

/// Checks the signed command and the spec it gives before anything else,
/// then prints each run's command line and output, and the error last on
/// stderr.
#[cfg(unix)]
async fn packages_update(config: PathBuf) -> anyhow::Result<()> {
    use monitorflow_agent::packages::update::{self, UpdateSpec};
    use monitorflow_agent::packages::Tools;
    use monitorflow_common::command::APPLY_UPDATES;
    use monitorflow_common::proto::v1::ApplyUpdates;
    use prost::Message;

    let command =
        tokio::task::spawn_blocking(move || signed_command(&config, APPLY_UPDATES)).await??;
    let request = ApplyUpdates::decode(command.payload.as_slice())
        .context("the payload is not an ApplyUpdates message")?;
    let spec = UpdateSpec::from_request(&request);
    spec.validate()?;
    let family = os::detect()
        .context("cannot tell the package manager")?
        .os_family;
    let outcome = update::run(&spec, family, &Tools::default()).await;
    let mut out = Printer::new();
    let notes = |at: usize| outcome.notes.iter().filter(move |(i, _)| *i == at);
    for (i, run) in outcome.runs.iter().enumerate() {
        for (_, note) in notes(i) {
            out.line(note)?;
        }
        out.run(&run.line, &run.stdout, &run.stderr)?;
    }
    for (_, note) in notes(outcome.runs.len()) {
        out.line(note)?;
    }
    if !outcome.upgraded && outcome.error.is_none() {
        out.line("nothing to upgrade")?;
    }
    out.finish(outcome.error.as_ref(), outcome.exit_code())
}

/// The software helper (ADR-0188), as root: checks the consent, the web
/// interface's "off", the signed command and the change before anything
/// else, then prints what it skipped and ran, and the error last on
/// stderr.
#[cfg(unix)]
async fn packages_software(config: PathBuf) -> anyhow::Result<()> {
    use monitorflow_agent::helper_trust::Place;
    use monitorflow_agent::packages::Tools;
    use monitorflow_agent::software::helper;

    if !rustix::process::geteuid().is_root() {
        anyhow::bail!("run as root, as the agent does through sudo");
    }
    let family = os::detect()
        .context("cannot tell the package manager")?
        .os_family;
    let change = tokio::task::spawn_blocking(move || {
        let now = monitorflow_agent::self_update::unix_ms();
        helper::authorized(
            &config,
            &mut std::io::stdin().lock(),
            |config| Place::agent(&config.tls_paths()),
            family,
            now,
        )
    })
    .await??;
    let outcome = helper::execute(&change, family, &Tools::default()).await;
    let mut out = Printer::new();
    for note in &outcome.notes {
        out.line(note)?;
    }
    for run in &outcome.runs {
        out.run(&run.line, &run.stdout, &run.stderr)?;
    }
    out.finish(outcome.error.as_ref(), outcome.exit_code())
}

/// The MSI's pin, as LocalSystem, right after `init-config` and before
/// the agent runs: the CA of the token it was given is the one the update
/// service trusts (ADR-0108). Run again with a new token, it replaces the
/// pin, as `pin-ca` does on Linux.
#[cfg(windows)]
fn pin_installed_token(path: &Path, settings: &init_config::Settings) -> anyhow::Result<()> {
    let Some(token) = &settings.enrollment_token else {
        return Ok(());
    };
    let token = monitorflow_common::tls::EnrollmentToken::parse(token.expose())?;
    let config: AgentConfig = config::load(path)?;
    let place = monitorflow_agent::helper_trust::Place::agent(&config.tls_paths());
    monitorflow_agent::helper_trust::pin_token(&place, &token)?;
    Ok(())
}

/// The installer's `pin-ca`, as root: writes the CA of the token in
/// MONITORFLOW_ENROLLMENT_TOKEN where the root helpers read it (ADR-0108).
#[cfg(unix)]
fn pin_ca(
    place: &monitorflow_agent::helper_trust::Place,
    token: Option<&str>,
) -> anyhow::Result<()> {
    use monitorflow_agent::helper_trust::{write_pin, Pinned};

    let token = token.context("MONITORFLOW_ENROLLMENT_TOKEN is not set")?;
    let token = monitorflow_common::tls::EnrollmentToken::parse(token)?;
    match write_pin(place, &token)? {
        Pinned::Written => println!("certificate authority recorded for privileged commands"),
        Pinned::Stale => println!(
            "this machine is connected with another certificate authority than this install \
             command's, which is an old one: nothing changed"
        ),
    }
    Ok(())
}

/// The self-update helper (ADR-0053), as root: installs the release on
/// stdin, or watches the restart. Reads the configuration for the agent's
/// data directory, where the new agent proves it connected.
#[cfg(unix)]
fn self_update(config: &Path, step: Option<SelfUpdateStep>) -> anyhow::Result<()> {
    use std::str::FromStr;

    use monitorflow_agent::self_update::helper::{self, Installed, Paths, Systemd, Watched};
    use monitorflow_agent::self_update::AGENT;
    use monitorflow_common::release::{self, Platform, Version};

    let config: AgentConfig = config::load(config)?;
    let trust = monitorflow_agent::helper_trust::Place::agent(&config.tls_paths());
    let paths = Paths::system(config.data_dir);
    match step {
        None => {
            let keys = release::trusted_keys()?;
            let current = Version::from_str(monitorflow_common::VERSION)?;
            let platform =
                Platform::current().context("releases are not built for this platform")?;
            let mut stdin = std::io::stdin().lock();
            match helper::install(
                &mut stdin,
                &paths,
                &trust,
                keys,
                &current,
                platform,
                &Systemd(AGENT),
            )? {
                Installed::Current(version) => println!("already running {version}"),
                Installed::Restarting { from, to } => {
                    println!(
                        "installed {to} over {from}; {} {to}",
                        self_update::handler::RESTARTING
                    );
                }
            }
        }
        Some(SelfUpdateStep::Watch) => {
            match helper::watch(&paths, &Systemd(AGENT), Duration::from_secs(2))? {
                Watched::Succeeded => println!("the new agent connected"),
                Watched::RolledBack => println!("rolled back to the previous agent"),
                Watched::Nothing => println!("no update to watch"),
            }
        }
    }
    Ok(())
}

fn parse_param(arg: &str) -> Result<(String, String), String> {
    arg.split_once('=')
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .ok_or_else(|| "expected NAME=VALUE".to_owned())
}

/// The `[sensors]` limits of the agent's configuration file, or the
/// defaults when there is no file, so probing works before installing.
fn probe_limits(path: &Path) -> anyhow::Result<registry::Local> {
    if !path.exists() {
        eprintln!(
            "{} not found; using the default sensor limits",
            path.display()
        );
        return Ok(registry::Local::default());
    }
    let config: AgentConfig = config::load(path)?;
    Ok(sensor_config::local(&config.sensors)?)
}

/// One round of samples per sensor kind on stdout, in Prometheus text
/// format. The first round only primes delta-based sensors like `cpu`.
async fn probe(
    kinds: Vec<String>,
    params: BTreeMap<String, String>,
    local: &registry::Local,
) -> anyhow::Result<()> {
    let build = |kind: &str| {
        if kind == monitorflow_webcheck::KIND {
            monitorflow_webcheck::build(&params, local.port_targets.as_ref())
        } else if monitorflow_apps::is_kind(kind) {
            let place = monitorflow_apps::Place::Agent(local.port_targets.as_ref());
            monitorflow_apps::build(kind, &params, place)
        } else {
            registry::build_local(kind, &params, local)
        }
    };
    let sensors = if kinds.is_empty() {
        // Kinds that need parameters, like `systemd`, refuse none.
        registry::KINDS
            .iter()
            .filter_map(|kind| Some((kind.to_string(), build(kind).ok()?)))
            .collect::<Vec<_>>()
    } else {
        kinds
            .into_iter()
            .map(|kind| Ok((kind.clone(), build(&kind)?)))
            .collect::<Result<Vec<_>, registry::BuildError>>()?
    };
    let deadline = || tokio::time::Instant::now() + Duration::from_secs(10);
    for (_, sensor) in &sensors {
        let _ = sensor.collect(deadline()).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    for (kind, sensor) in &sensors {
        match sensor.collect(deadline()).await {
            Ok(samples) => {
                for sample in samples {
                    let sensor = metric_name(kind, &sample.sensor);
                    println!("{}", Sample { sensor, ..sample });
                }
            }
            Err(error) => eprintln!("{kind}: {error}"),
        }
    }
    Ok(())
}

/// The Windows service (ADR-0047): reports `Running`, fires the shutdown
/// on `Stop`, `Shutdown` or `Preshutdown`, and reports `Stopped` with exit
/// code 1 when the agent ended with an error, which the service control
/// manager logs to the System event log. The error itself goes to the
/// Application event log (ADR-0050).
#[cfg(windows)]
mod service {
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::sync::OnceLock;
    use std::time::Duration;

    use monitorflow_agent::{eventlog, shutdown};
    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::{define_windows_service, service_dispatcher};

    use super::Logs;

    /// Name the service is installed under.
    pub const NAME: &str = "MonitorFlowAgent";
    /// How long a stop may take before the manager gives up waiting.
    const STOP_WAIT: Duration = Duration::from_secs(30);

    /// The `--config` path, for `service_main`, which only gets the
    /// service's start parameters.
    static CONFIG: OnceLock<PathBuf> = OnceLock::new();

    define_windows_service!(ffi_service_main, service_main);

    /// Blocks until the service stops.
    pub fn run(config: PathBuf) -> anyhow::Result<()> {
        let _ = CONFIG.set(config);
        service_dispatcher::start(NAME, ffi_service_main).map_err(|error| {
            anyhow::anyhow!(
                "{error}: `service` only runs under the service control manager; run without it to start in this console"
            )
        })
    }

    fn service_main(_arguments: Vec<OsString>) {
        if let Err(error) = serve() {
            // Logs may not be set up yet; the event log has the error.
            let error = format!("{error:#}");
            tracing::error!(%error, "the agent service stopped");
            eventlog::report_error(&format!("The MonitorFlow agent service stopped: {error}"));
        }
    }

    /// A service's status for the control manager; only a running
    /// service accepts stop and shutdown.
    pub fn status(
        state: ServiceState,
        exit_code: ServiceExitCode,
        wait_hint: Duration,
    ) -> ServiceStatus {
        ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: match state {
                ServiceState::Running => {
                    ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
                }
                _ => ServiceControlAccept::empty(),
            },
            exit_code,
            checkpoint: 0,
            wait_hint,
            process_id: None,
        }
    }

    /// Registers the control handler of the service `name`: stop,
    /// shutdown and preshutdown fire the returned trigger's shutdown.
    pub fn register(
        name: &str,
    ) -> anyhow::Result<(
        service_control_handler::ServiceStatusHandle,
        shutdown::Shutdown,
    )> {
        let (trigger, stop) = shutdown::channel();
        let mut trigger = Some(trigger);
        let handle = service_control_handler::register(name, move |control| match control {
            ServiceControl::Stop | ServiceControl::Shutdown | ServiceControl::Preshutdown => {
                if let Some(trigger) = trigger.take() {
                    tracing::info!(?control, "service stop requested");
                    trigger.fire();
                }
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        })?;
        Ok((handle, stop))
    }

    fn serve() -> anyhow::Result<()> {
        let (handle, stop) = register(NAME)?;
        let ok = ServiceExitCode::Win32(0);
        handle.set_service_status(status(ServiceState::Running, ok, Duration::ZERO))?;

        let config = CONFIG.get().cloned().unwrap_or_else(super::default_config);
        let result = tokio::runtime::Runtime::new()
            .map_err(anyhow::Error::from)
            .and_then(|runtime| {
                runtime.block_on(async {
                    let mut stopping = stop.clone();
                    tokio::spawn(async move {
                        stopping.wait().await;
                        let pending = status(ServiceState::StopPending, ok, STOP_WAIT);
                        let _ = handle.set_service_status(pending);
                    });
                    let config = super::load(&config, Logs::File)?;
                    super::run(config, stop).await
                })
            });
        let exit_code = match &result {
            Ok(()) => ok,
            Err(_) => ServiceExitCode::ServiceSpecific(1),
        };
        if let Err(error) = &result {
            let error = format!("{error:#}");
            tracing::error!(%error, "the agent failed");
            eventlog::report_error(&format!("The MonitorFlow agent failed: {error}"));
        }
        handle.set_service_status(status(ServiceState::Stopped, exit_code, Duration::ZERO))?;
        Ok(())
    }
}

/// The update service (ADR-0049): `MonitorFlowUpdate`, as LocalSystem,
/// serves the agent's Windows Update requests on its pipe until stopped.
/// It does not believe the agent's account: what changes the host needs
/// the command the central server signed, which it checks against its own
/// trust anchor (ADR-0108). It reads `agent.toml`, which that account
/// cannot write, only for where the agent's certificates are and for the
/// install command's token, and logs to
/// `%ProgramData%\MonitorFlow\update\update.log`.
#[cfg(windows)]
mod update_service {
    use std::ffi::OsString;
    use std::time::Duration;

    use monitorflow_agent::helper_trust::{pin_once, Place};
    use monitorflow_agent::packages::windows_update::{
        authorized, consented, pipe, pipe_sddl, service_sid, wua, Reply, Request, SelfUpdated,
        AGENT_SERVICE, PIPE_NAME, SERVICE_NAME,
    };
    use monitorflow_agent::packages::winget;
    use monitorflow_agent::self_update::swap::{self, Scm, Swapped, Watched};
    use monitorflow_common::config::{self, LogConfig};
    use monitorflow_common::logging;
    use windows_service::service::{ServiceExitCode, ServiceState};
    use windows_service::{define_windows_service, service_dispatcher};

    use super::service::{register, status};

    /// How long a stop may take: an install in progress is not waited for.
    const STOP_WAIT: Duration = Duration::from_secs(10);

    define_windows_service!(ffi_update_main, update_main);

    /// Blocks until the service stops.
    pub fn run() -> anyhow::Result<()> {
        service_dispatcher::start(SERVICE_NAME, ffi_update_main).map_err(|error| {
            anyhow::anyhow!("{error}: `update-service` only runs under the service control manager")
        })
    }

    fn update_main(_arguments: Vec<OsString>) {
        if let Err(error) = serve() {
            tracing::error!(error = format!("{error:#}"), "the update service stopped");
        }
    }

    /// Installs the staged agent release (ADR-0053), then restarts the
    /// agent and watches it in a thread of its own, so the reply goes back
    /// first. Once the new agent is kept, this service exits with an error
    /// so the service control manager restarts it on the new binary.
    fn self_update(request: &swap::Request) -> Reply {
        let installed = (|| -> anyhow::Result<(Swapped, swap::Paths)> {
            let keys = monitorflow_common::release::trusted_keys()?;
            let current: monitorflow_common::release::Version =
                monitorflow_common::VERSION.parse()?;
            let paths = swap::Paths {
                exe: std::env::current_exe()?.with_file_name("monitorflow-agent.exe"),
                state_dir: monitorflow_agent::self_update::state_dir(),
            };
            let platform = monitorflow_common::release::Platform::WindowsX86_64;
            Ok((
                swap::install(request, &paths, keys, &current, platform)?,
                paths,
            ))
        })();
        match installed {
            Err(error) => Reply::Error(format!("{error:#}")),
            Ok((Swapped::Current(version), _)) => Reply::SelfUpdate(SelfUpdated {
                restarting: false,
                message: format!("already running {version}"),
            }),
            Ok((Swapped::Restarting { from, to }, paths)) => {
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(2));
                    match swap::watch(&paths, &Scm, Duration::from_secs(2)) {
                        Ok(Watched::Succeeded) => {
                            tracing::info!(
                                "the new agent connected; restarting the update service on it"
                            );
                            std::process::exit(1);
                        }
                        Ok(watched) => {
                            tracing::warn!(?watched, "the self-update did not keep the new agent")
                        }
                        Err(error) => tracing::error!(%error, "the self-update watch failed"),
                    }
                });
                Reply::SelfUpdate(SelfUpdated {
                    restarting: true,
                    message: format!("installed {to} over {from}; restarting into {to}"),
                })
            }
        }
    }

    /// The request to run for what the pipe received: reads as they are,
    /// anything else from the signed command it must carry. Software
    /// installs and removals also need the host's consent, read from
    /// `agent.toml` now, which the agent's account cannot write
    /// (ADR-0188).
    fn checked(request: &Request) -> Result<Request, String> {
        if matches!(request, Request::Scan | Request::Status) {
            return Ok(request.clone());
        }
        let (place, data_dir) = pinned().map_err(|e| format!("{e:#}"))?;
        let now = monitorflow_agent::self_update::unix_ms();
        let run = authorized(request, &place, &data_dir, now)?;
        if run.changes_software() {
            let config: monitorflow_common::config::AgentConfig =
                config::load(&super::default_config()).map_err(|e| format!("{e:#}"))?;
            consented(&run, config.commands.software)?;
            // The web interface's "off" (ADR-0188), which only takes away.
            if monitorflow_agent::software::turned_off(&data_dir) {
                return Err(monitorflow_agent::software::TURNED_OFF.into());
            }
        }
        Ok(run)
    }

    /// A change of the Processes, Services or Registry tab (ADR-0241),
    /// from a command [`checked`] verified: refused unless the tool is
    /// `change` in `agent.toml` now, which the agent's account cannot
    /// write.
    fn tool_change(kind: &str, payload: &str) -> Reply {
        use base64::Engine;
        use monitorflow_agent::remote::tools;
        use monitorflow_common::remote_tools::{code, error, Tool};

        let answer = (|| {
            let tool = Tool::of_change(kind).ok_or_else(|| error(code::INVALID, "not a change"))?;
            let config: monitorflow_common::config::AgentConfig =
                config::load(&super::default_config())
                    .map_err(|e| error(code::FAILED, format!("{e:#}")))?;
            if !tool.access(&config.remote).changes() {
                return Err(error(code::CHANGES_OFF, tools::changes_off(tool)));
            }
            let payload = base64::engine::general_purpose::STANDARD
                .decode(payload)
                .map_err(|_| error(code::INVALID, "the payload does not decode"))?;
            Ok(tools::apply(tool, &payload))
        })();
        tools::reply(&answer.unwrap_or_else(|refused| refused))
    }

    /// The helper's place, with the CA of the token in `agent.toml`
    /// pinned if nothing was pinned or adopted yet (ADR-0108). Run when
    /// the service starts too, before the agent's account can change its
    /// files, and not first at the first signed request. With the
    /// agent's data directory, from `agent.toml`.
    fn pinned() -> anyhow::Result<(Place, std::path::PathBuf)> {
        let config: monitorflow_common::config::AgentConfig =
            config::load(&super::default_config())?;
        let place = Place::agent(&config.tls_paths());
        pin_once(&place, config.enrollment_token.as_ref().map(|t| t.expose()));
        Ok((place, config.data_dir))
    }

    fn serve() -> anyhow::Result<()> {
        let (handle, stop) = register(SERVICE_NAME)?;
        let ok = ServiceExitCode::Win32(0);
        handle.set_service_status(status(ServiceState::Running, ok, Duration::ZERO))?;
        let log = config::windows_base_dir().join("update").join("update.log");
        let result = logging::init_file(&LogConfig::default(), &log)
            .map_err(anyhow::Error::from)
            .map(|()| {
                if let Err(error) = pinned() {
                    tracing::warn!(
                        error = format!("{error:#}"),
                        "cannot pin the agent's CA yet"
                    );
                }
            })
            .and_then(|()| Ok(tokio::runtime::Runtime::new()?))
            .and_then(|runtime| {
                runtime.block_on(async {
                    let mut stopping = stop.clone();
                    tokio::spawn(async move {
                        stopping.wait().await;
                        let pending = status(ServiceState::StopPending, ok, STOP_WAIT);
                        let _ = handle.set_service_status(pending);
                    });
                    let sddl = pipe_sddl(&service_sid(AGENT_SERVICE));
                    let handle = |request: &Request| match checked(request) {
                        Err(error) => Reply::Error(error),
                        Ok(Request::SelfUpdate(request)) => self_update(&request),
                        Ok(Request::ToolChange { kind, payload }) => tool_change(&kind, &payload),
                        // MSI and winget requests first (ADR-0188, ADR-0139),
                        // then Windows Update.
                        Ok(other) => monitorflow_agent::packages::msi::run::handle(&other)
                            .or_else(|| winget::run::handle(&other))
                            .unwrap_or_else(|| wua::handle(&other)),
                    };
                    pipe::serve(PIPE_NAME, &sddl, handle, stop).await?;
                    Ok(())
                })
            });
        let exit_code = match &result {
            Ok(()) => ok,
            Err(error) => {
                tracing::error!(error = format!("{error:#}"), "the update service failed");
                // Also where administrators look first, such as when
                // another process took the pipe's name.
                monitorflow_agent::eventlog::report_error(&format!(
                    "The MonitorFlow update service stopped: {error:#}"
                ));
                ServiceExitCode::ServiceSpecific(1)
            }
        };
        handle.set_service_status(status(ServiceState::Stopped, exit_code, Duration::ZERO))?;
        Ok(())
    }
}
