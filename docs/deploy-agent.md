# Installing the agent

## Getting started

1. In the web interface, open Settings › Add servers, choose the site, then **Create install command**.
2. Copy the install command it shows; the page shows it once. It looks like this:

   ```
   curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install.sh \
     | sudo MF_AI_COMMANDS_FROM_WEB=1 MF_SERVER=monitorflow.example.com:7443 MF_TOKEN=mfe1.… sh
   ```

3. Paste it on each Linux server; the same command serves every server of the site. For Windows servers, choose Windows above the command: it shows PowerShell lines instead.

The server appears in the fleet within seconds, under its own name. To remove it, use "Remove …" on its page, which then shows the uninstall command.

The agent only connects out, and never listens on a port: to 7443 of the central server or its relay, to 7445 of the central server for its first connection, and to 7480 for packages of the Linux mirrors and agent updates from the server's copy. Every flow, with the setting that changes its port, is in [Network flows](network-flows.md#agents).

The rest of this page is reference. Background is in architecture §4 (least privilege) and §7 (packages)[^0031][^0032][^0035][^0036]. For Windows, see [Windows](#windows) at the end.

## Quick install

The command works on any Linux distribution with systemd, x86_64 or aarch64. The installer[^0052] downloads the static agent for the machine's architecture and `SHA256SUMS` from the same place, verifies the release signature `SHA256SUMS.sig` against the release keys it carries (with OpenSSL 3; without it, it warns and checks checksums only)[^0053], checks the checksum before it changes anything, and then installs the binary, user, directories, `agent.toml`, sudo rules checked with `visudo`, and the systemd unit `monitorflow-agent`. It hands the token to the first start only, and waits until the agent has its identity. The web interface builds the command from the source you pick under Command options ([Install sources](#install-sources)); give it the relay's address there, under "Connect through a relay", if the agent connects through one. The agent has no proxy setting: it connects straight to `MF_SERVER`.

The agent monitors any distribution[^0063]. Updates and package sources need the Debian or RHEL family with apt or dnf present; on any other server the server page says "Package updates aren't available on this system; monitoring works normally", and campaigns leave the server out.

One command serves every server of a site, for 30 days by default[^0073]. Each server connects under its own name, made unique with `-2`, `-3`… when another server already has it. When the command was created with "Approve new servers before they appear", new servers wait under Waiting for approval on the same page until an administrator approves them. Revoking the command stops new installs; servers already installed keep working. For one server under a name you choose, single-use tokens remain under Advanced options at the bottom of the page; relays have a command of their own ([Installing a relay](deploy-relay.md)).

| Variable | Meaning |
| --- | --- |
| `MF_SERVER` | `host:port` of the server or relay the agent connects to, port 7443 by default. An https URL works too. IPv6 addresses in brackets: `[2001:db8::1]:7443`. Required on the first install |
| `MF_TOKEN` | The token of the site's install command, or a single-use token. Required on the first install |
| `MF_ENROLL` | `host:port` where the central server takes first connections. By default port 7445 of the `MF_SERVER` machine, which is right for a direct connection. Set it when `MF_SERVER` is a relay, to the central server's address: relays do not take first connections[^0025] |
| `MF_VERSION` | Release to install, like `0.2.0`. The latest by default |
| `MF_DOWNLOAD_URL` | https URL of a directory holding the release files, instead of GitHub ([Install sources](#install-sources)) |
| `MF_SUMS_SHA256` | SHA-256 of the release's `SHA256SUMS`, as the central server's commands give it. Every file is checked against it, so downloads do not check the certificate (HTTPS still) |
| `MF_TIMEOUT` | Seconds to wait for the first connection, 120 by default |
| `MF_REQUIRE_SIGNATURE=1` | Fail instead of warning when the signature cannot be checked: OpenSSL 3 is missing, or the installer carries no release key (a copy from the repository) |
| `MF_ALLOW_UNSIGNED=1` | Install a release without `SHA256SUMS.sig`, like 0.1.0, with its checksums checked only |
| `MF_ALLOW_COMMANDS=1` | Let this agent run the shell commands of AI remediation (`commands.shell`), through a systemd drop-in. Works on an installed agent too, and is kept by later runs; `MF_ALLOW_COMMANDS=0` takes it back. Either value also undoes what the web interface last set. Each server shows whether it accepts AI commands[^0064]. An open alert whose AI remediation stopped because they were off gets a new attempt by itself once they are allowed[^0165] |
| `MF_AI_COMMANDS_FROM_WEB=1` | Let administrators turn AI commands on and off from the server's page (`commands.from_web`), through a systemd drop-in. Without it, the web interface can only turn them off. Works on an installed agent too; `MF_AI_COMMANDS_FROM_WEB=0` takes it back. "Allow AI commands to be turned on from the web interface" on the Add servers page, ticked by default, adds it to the command; AI commands stay off until an administrator turns them on there[^0098][^0175] |
| `MF_AI_ROOT_ACTIONS=0` | Refuse the AI root actions (clearing the package cache, vacuuming the journal, pruning unused Docker images, restarting a service), which a new install allows (`commands.root_actions` in `agent.toml`). `MF_AI_ROOT_ACTIONS=1` allows them, also on an installed agent; without the variable an installed agent keeps its choice. They run only while AI commands are on ([AI root actions](#ai-root-actions))[^0181] |
| `MF_ALLOW_SCRIPTS=1` | Let this agent run scripts of the script library (`commands.scripts`) as its own user, never as root, through a systemd drop-in. Off by default, and the web interface cannot turn it on: whoever runs the central server could otherwise run code on this host. Works on an installed agent too; `MF_ALLOW_SCRIPTS=0` takes it back. "Allow scripts from the script library" on the Add servers page, unticked by default, adds it to the command[^0189] |
| `MF_MAJOR_UPGRADES_FROM_WEB=1` | Allow major upgrades of the distribution from the web interface (`packages.major_upgrades` in `agent.toml`): Debian, Ubuntu LTS, RHEL, Rocky Linux and AlmaLinux ([below](#major-upgrades)). Works on an installed agent too; `MF_MAJOR_UPGRADES_FROM_WEB=0` takes it back. "Allow major upgrades from the web interface" on the Add servers page, off by default, adds it to the command[^0182] |
| `MF_SOFTWARE_FROM_WEB=1` | Let administrators install and remove software of the catalogue on this server with apt or dnf (`commands.software` in `agent.toml`, set with `monitorflow-agent software on`). Off by default; the web interface can only turn it off, never on. Works on an installed agent too, and either value forgets a "turn off" from the web interface; `MF_SOFTWARE_FROM_WEB=0` takes it back. "Allow installing and removing software from the web interface" on the Add servers page, unticked by default, adds it to the command ([Software from the catalogue](#software-from-the-catalogue))[^0188] |
| `MF_REMOTE_TERMINAL=1` | Let people open a terminal on this server from its page in the web interface, as the agent's user, through the agent's connection: sets `[remote] terminal = true` in `agent.toml` with `monitorflow-agent remote-access terminal on`. Who may (administrators by default), recording and idle time are set on the central server; this line is the server's own consent, which the central server cannot give itself. Works on an installed agent too; `MF_REMOTE_TERMINAL=0` takes it back. "Allow a remote terminal" on the Add servers page, unticked by default, adds it[^0190] |
| `MF_REMOTE_FILES=1` | Let people browse, download, send, rename, move and delete files on this server from its Files tab, as the account terminals run as, through the agent's connection: sets `[remote] files = true` in `agent.toml` with `monitorflow-agent remote-access files on`. A consent of its own, apart from terminals; who may and the largest transfer are set on the central server. Works on an installed agent too; `MF_REMOTE_FILES=0` takes it back. "Allow file transfers" on the Add servers page, unticked by default, adds it[^0198] |
| `MF_REMOTE_PROCESSES=read\|change` | Let people see the processes of this server from its Processes tab, command lines included (`read`), and also end a process and what it started (`change`), through the agent's connection: sets `[remote] processes` in `agent.toml` with `monitorflow-agent remote-access processes`. A consent of its own; `off` (or `0`) takes it back. The Add servers page offers it as "Processes", "Not allowed" by default[^0241] |
| `MF_REMOTE_SERVICES=read\|change` | The same for the Services tab: see the services (`read`), and also start, stop, restart them and choose whether they start at boot (`change`), never the agent's own or the firewall's. Sets `[remote] services`; `off` (or `0`) takes it back[^0241] |
| `MF_REMOTE_TERMINAL_USER=<account>` | The local account remote terminals run as (`[remote] terminal_user`), instead of the agent's user. A root helper checks each signed command before it starts that account's login shell; the central server cannot choose the account. Never root unless named here; `none` goes back to the agent's user. Linux only[^0190] |
| `MF_UNINSTALL=1` | Remove the binary, the unit and the sudo rules. `agent.toml` and the identity stay, so a reinstall keeps the server's history. Add `MF_PURGE=1` to remove them and the `monitorflow` user too. "Remove" on the server's page shows the command to use |

An agent behind a relay:

```
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install.sh \
  | sudo MF_SERVER=relay1.paris.example:7443 MF_ENROLL=monitorflow.example.com:7445 MF_TOKEN=mfe1.… sh
```

If the first connection fails, for example on a used or expired token or an unreachable port 7445, the installer stops the service, removes the token, prints the end of the agent's log and exits with an error: see `journalctl -u monitorflow-agent`, fix the cause and run it again, with a new token if needed. The token is never printed. On a server shared with other users, keep it off the command line, where `ps` shows it while the installer runs:

```
read -rs MF_TOKEN && export MF_TOKEN
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install.sh \
  | sudo --preserve-env=MF_TOKEN MF_SERVER=monitorflow.example.com:7443 sh
```

**Upgrades.** Running the same command again on an installed server installs the new binary, unit and sudo rules and restarts the agent; `agent.toml` and the identity are kept, and `MF_SERVER`, `MF_ENROLL` and `MF_TOKEN` are not needed. Edit `/etc/monitorflow/agent.toml` to change the upstream later.

**Ansible and other tools.** Run the site's install command as it is on every server: it adds new servers and upgrades the others.

## Identity and certificates

The first connection gives the agent its identity: a key and a certificate in `/var/lib/monitorflow/agent/tls/`, which only the agent's user reads. The certificate is valid for 7 days, and the agent renews it by itself once two thirds of that time have passed, through its relay if it has one[^0010][^0028]. There is nothing to set up.

While the central server or the relay cannot be reached, the agent keeps up to 50,000 samples in memory and sends them once the link is back; past that, the oldest are dropped, and a restart loses them. A relay keeps its agents' samples on disk instead ([Installing a relay](deploy-relay.md#what-runs)).

An agent that stays stopped or cut off until its certificate expires cannot connect again, and its log says "the certificate has expired and can no longer be renewed". Remove the server on its page, run the uninstall command it then shows, and run the site's install command again: the server comes back under its name, in the same site, with its history[^0062]. Removing a server revokes its certificate at once.

## Renaming a server

The server shows the host name the agent reports. Rename the machine itself, with `hostnamectl set-hostname web-02` on Linux: the agent looks every minute, and the new name shows in the web interface soon after, with the same history, checks and alerts. While a remote terminal, desktop or files session is open on that server, the new name waits until it closes. On Windows a rename takes effect when the machine restarts.

Agents before 0.18.2 read the name only when they start: run `sudo systemctl restart monitorflow-agent` there. Renaming a virtual machine or container in Proxmox or VMware does not rename the system inside it.

## System logs

On Linux, the agent forwards the warnings and errors of the systemd journal (priority warning and above, every unit and the kernel) to the central server, where they show in the Logs tab of the server's page and in the context AI remediation reads[^0091]. There is nothing to set up. The unit puts the agent's user in the `systemd-journal` group, which may read the journal and nothing else. An agent installed before this release forwards only its own lines and says so in the Logs tab until you run the install command again, or `usermod -aG systemd-journal monitorflow` and restart it.

The agent remembers where it stopped in `/var/lib/monitorflow/agent/journal.cursor`, so lines written while it was stopped or updating are sent at the next start, within a day. Each agent sends at most 1,000 lines at once, then 10 a second; lines over that are dropped, and the Logs tab says how many. While the central server cannot be reached, the agent stops reading and the journal keeps the lines. The server removes passwords, keys and tokens it recognises from the lines before it stores them, and keeps them as long as its other logs (Settings › General, Data retention, "Logs").

To stop forwarding on one server, remove the group with a drop-in: `systemctl edit monitorflow-agent`, then add `[Service]` and an empty `SupplementaryGroups=`. The agent then sends only its own lines. Windows event logs are not forwarded yet.

## Install sources

The Add servers page offers the commands from three sources[^0054]. A global administrator picks the default under Default install source, in Advanced options at the bottom of the page; any command can use another, under its Command options ("Download from"). The configuration can fix the default instead: `agent_install_source` (`AGENT_INSTALL_SOURCE` in the compose `.env`), and `agent_download_url` (`AGENT_DOWNLOAD_URL`) for the custom URL.

| Source | Servers download from | Servers need |
| --- | --- | --- |
| GitHub (default) | `https://github.com/Kidoly/monitorflow/releases/latest/download` | Access to GitHub |
| This server | `https://<web interface>/agent/<version>/`, the server's own copy of a release | Access to the web interface's address, on port 443; not trusting its certificate |
| Custom URL | Any https directory holding the release files | Access to it, and trust in its certificate |

Every source serves the same signed files, and the installer checks the release signature whatever the source (with OpenSSL 3).

**This server.** For sites without Internet access. The server keeps whole releases in its cache, the one self-updates use[^0053], and serves them behind the web interface. Once per release, on a machine with Internet access, download every asset of the release from its GitHub page into one directory. The server keeps `install.sh`, `SHA256SUMS`, `SHA256SUMS.sig`, `VERSION`, `monitorflow-agent-linux-x86_64`, `monitorflow-agent-linux-aarch64`, `monitorflow-agent.service`, `monitorflow-agent-sudoers`, `monitorflow-agent-windows-x86_64.exe`, `monitorflow-agent-windows-x86_64.msi`, and for relays `monitorflow-relay-linux-x86_64`, `monitorflow-relay-linux-aarch64`, `monitorflow-relay.service` and `monitorflow-relay-sudoers`; it leaves the other assets out, like `install-server.sh`. Then choose all of them under Settings › Server update in the web interface. From a shell, copy the directory to the central server and import it ([deploy-server.md](deploy-server.md#agent-releases-on-the-server) for the compose variant):

```
monitorflow-server agent-release import --dir ./monitorflow-0.18.1
monitorflow-server agent-release list
```

The import reads only that directory and checks the signature, then every file, before it keeps anything; a release that fails is refused whole. Until a release is imported, the Add servers page says so instead of showing a command, and `https://<web interface>/agent/latest/…` answers 404 with the same advice. The command names the newest imported release and carries the checksums of its `install.sh`, `SHA256SUMS` and MSI:

```
f=$(mktemp) && curl -fsSLk -o "$f" https://monitorflow.example.com/agent/0.18.1/install.sh \
  && echo "<sha256 of install.sh>  $f" | sha256sum -c \
  && sudo MF_DOWNLOAD_URL=https://monitorflow.example.com/agent/0.18.1 MF_SUMS_SHA256=<sha256 of SHA256SUMS> MF_SERVER=… MF_TOKEN=… sh "$f"; rm -f "$f"
```

Servers need not trust the web certificate, which is often issued by Caddy's own CA or a company CA: the checksums come from the page you copied the command from, so `curl -k` cannot let a different file through. The Windows lines download the MSI with `curl.exe -k` (Windows 10 1803, Windows Server 2019 and later) and run `msiexec` only if its checksum matches. On older Windows, copy the MSI to the server and compare `Get-FileHash` with its line in `SHA256SUMS`. The address in the command is the one your browser uses for the web interface; if servers reach it by another name, change it in the command. Servers that do trust the certificate can also use the moving `latest` directory, like a custom URL: `MF_DOWNLOAD_URL=https://<web interface>/agent/latest`.

**Custom URL.** Copy the files of a release into one directory of any web server with HTTPS, and pass its URL:

```
curl -fsSL https://files.example.net/monitorflow/0.2.0/install.sh \
  | sudo MF_DOWNLOAD_URL=https://files.example.net/monitorflow/0.2.0 MF_SERVER=… MF_TOKEN=… sh
```

Keep one directory per version: `MF_DOWNLOAD_URL` names the version, and `MF_VERSION` applies to GitHub only. The installer accepts only HTTPS; the server must trust the web server's certificate. The signature makes the copy safe to serve from anywhere: an installer fetched from GitHub refuses files that the project did not sign. Set this URL as the custom URL under Default install source on the Add servers page, or as the server's `agent_download_url`, and the web interface's commands and agents' self-updates use it.

## Without systemd

The installer needs systemd. On another init system, install the same files by hand, with the release's `monitorflow-agent-linux-<arch>`, renamed, and `monitorflow-agent-sudoers`. Sudo runs the agent as root only for its package and source helpers and the rules name it by its full path, so it must be at exactly `/usr/bin/monitorflow-agent`, owned by root:

```
install -o root -g root -m 0755 monitorflow-agent /usr/bin/monitorflow-agent
useradd --system --home-dir /var/lib/monitorflow/agent --shell /usr/sbin/nologin monitorflow
install -d -o monitorflow -g monitorflow -m 0700 /var/lib/monitorflow/agent
install -d -o root -g root -m 0755 /etc/monitorflow
install -o root -g monitorflow -m 0640 agent.toml /etc/monitorflow/agent.toml
install -o root -g root -m 0440 monitorflow-agent-sudoers /etc/sudoers.d/monitorflow-agent
visudo -cf /etc/sudoers.d/monitorflow-agent
```

Then record the certificate authority of your install command for the root helpers, which act only on commands it signed[^0108]:

```
MONITORFLOW_ENROLLMENT_TOKEN=mfe1.… monitorflow-agent pin-ca
```

Start from `deploy/config/agent.example.toml`. The file name in `/etc/sudoers.d` must stay free of dots, or sudo skips it. Do not create `/var/lib/monitorflow/sources-backup/`: the helper does, as root[^0032].

From your init system, run `monitorflow-agent --config /etc/monitorflow/agent.toml` as `monitorflow`, with `MONITORFLOW_ENROLLMENT_TOKEN` in its environment the first time, so the token never stays on disk[^0007]. Everything works but what needs systemd: the `systemd` sensor, [system logs](#system-logs), the AI root actions that vacuum the journal or restart a service, major upgrades, and self-updates, which fail and leave the running version in place: update with a new binary at the same path, then restart it.

## Sudo rules

Package updates and source configuration need root. The agent runs them with `sudo -n` and fixed command lines, and the rules the installer writes to `/etc/sudoers.d/monitorflow-agent` allow those exact lines and nothing else. The helpers behind them act only on a command the central server signed for this server, which they check themselves, so the agent's user cannot run them for anything else[^0108]. Without them, privileged commands fail with sudo's "a password is required", and the command shows as failed.

What the rules allow:

| Command | Used by |
| --- | --- |
| `monitorflow-agent packages update` | `apply_updates`: every kind, all packages, security only or named packages, and Flatpak and Snap apps |
| `shutdown -r +1` | `apply_updates` with `allow_reboot` |
| `monitorflow-agent sources apply`, `… sources revert` | `configure_sources`, `revert_sources` |
| `monitorflow-agent self-update` | `self_update`: installs a signed agent release (below) |
| `monitorflow-agent snapshots inspect`, `… snapshots take`, `… snapshots delete` | The storage part of each package report, `take_snapshot` and `delete_snapshot`: local snapshots before a change (below) |
| `monitorflow-agent root-action` | `root_action`: one AI root action of a fixed catalog ([below](#ai-root-actions)) |
| `monitorflow-agent major-upgrade` | `major_upgrade`: a major upgrade of the distribution, only where the server allowed it (below) |
| `monitorflow-agent packages software` | `software`: installs or removes software of the catalogue, only where the server allowed it ([below](#software-from-the-catalogue)) |
| `monitorflow-agent remote-shell` | Remote terminals as the account `terminal_user` names ([below](#remote-terminals)) |
| `monitorflow-agent remote-files` | The Files tab as that account ([below](#files)) |
| `monitorflow-agent remote-change` | `process_change`, `service_change`: the changes of the Processes and Services tabs, where the server allows them ([below](#processes-services-and-registry)) |

There are no wildcards. The agent never runs `apt-get` or `dnf` through sudo: the `packages update` helper reads the kind of update and the package names on stdin, refuses names that are not package names (options, paths, shell characters), and runs `apt-get update` and the upgrade, or `dnf upgrade`, itself[^0036]. Security-only updates use `dnf upgrade --security` on dnf, and on apt the packages whose candidate comes from a `-security` suite. Flatpak and Snap apps go through the same helper, which runs `flatpak update --system` or `snap refresh` with the app IDs it checked and found installed[^0140]; the agent reads their inventory as its own user, so they need no sudo line of their own.

## Port targets

By default a port check connects wherever the central server names: a database or a load balancer next to the server, a service on localhost. Someone who took over the central server could use that to probe your network from every server, cloud metadata addresses included. To prevent it, list in `agent.toml` where this server's port checks may connect, then restart the agent[^0111]:

```toml
[sensors]
port_targets = ["127.0.0.1", "::1", "10.0.0.0/8:22", "192.168.0.0/16:8000-8999", "db.example.com:5432"]
```

Each entry is an address, an address range (CIDR) or a host name, with an optional port or port range; write IPv6 with ports in brackets, like `"[fd00::/8]:443"`. A listed host name connects to whatever it resolves to; any other host name connects only to the addresses it resolves to inside a range listed for its port, and reports down otherwise. Website checks follow the same list, for the site's address and every redirect[^0150], and so do the requests of plugin checks[^0103]. Checks outside the list show as refused by this server's agent. An empty list turns port checks and website checks off, and refuses every request of a plugin check. The agent does not start if an entry cannot be read, and says which.

## Snapshots before a change

When `/` is on LVM (thin or classic) or ZFS, MonitorFlow snapshots the system volumes (`/`, `/usr`, `/var`, `/opt` and `/boot`, whichever are on LVM or ZFS) before an update campaign updates it and before an AI remediation change, on a server that is not a Proxmox VM or container MonitorFlow knows of[^0094]; those get a Proxmox snapshot instead. Nothing needs setting up. When rollback is limited, the server page says why, like "/ is on plain ext4": a "Rollback limited" badge under its title, and the same words under **Details**.

The `snapshots` helper reads only a snapshot name on stdin and decides the rest itself: which volumes, the size of a classic LVM snapshot (20 % of the volume, at least 1 GiB), and whether there is room. It refuses when a volume group lacks that space, or when a thin pool or ZFS dataset has less than 10 % free. Its snapshots carry the LVM tag `monitorflow` or the ZFS property `monitorflow:managed=yes`, and it never deletes a snapshot without them. `sudo monitorflow-agent snapshots inspect` prints what it sees.

Snapshots are deleted automatically: classic LVM snapshots after a day, as they slow every write and become invalid once full, the others after 7 days, and only the newest 3 are kept. Rolling back is manual, as it needs a reboot: the server's Updates tab lists the snapshots with the commands for each.

Hosts installed before snapshots have sudo rules without the `snapshots` lines, and self-update does not change them: run the install command again to get them. The "Rollback limited" line says so.

## AI root actions

Some fixes need root, and AI commands run as the agent's user. Instead of `sudo`, which the risk rules refuse, the AI may ask for one action of a fixed catalog, which the agent's root helper runs[^0181]:

| The AI writes | The helper runs, as root | Runs |
| --- | --- | --- |
| `monitorflow-root clean-package-cache` | `apt-get clean`, `dnf clean packages` or `zypper --non-interactive clean`, whichever is installed | At once |
| `monitorflow-root vacuum-journal 500M` | `journalctl --vacuum-size=500M`; the size is between 100M and 64G | At once |
| `monitorflow-root prune-docker` | `docker image prune --all --force`, then `docker builder prune --all --force`, where Docker is installed | After approval |
| `monitorflow-root restart-service nginx` | `systemctl restart nginx.service`; never ssh, systemd, D-Bus, networking or MonitorFlow's own services | After approval |

Nothing else reaches root. The helper reads the action from the command the central server signed for this server, checks it with its own trust anchor[^0108] and checks its parameters again, then runs those programs by their full path with fixed options.

Root actions run only where AI commands are on, and where the server's administrator allowed them with `root_actions = true` under `[commands]` in `/etc/monitorflow/agent.toml`. A new install sets it; `MF_AI_ROOT_ACTIONS=0` with the installer refuses them. On an installed server:

```sh
sudo monitorflow-agent ai-commands root-actions on    # or off
sudo systemctl restart monitorflow-agent
```

The helper reads the key from the file at each action, never from the environment, so `off` applies at once and the web interface cannot change it; the restart makes the server's page show it. Turning AI commands off turns root actions off too.

Servers installed before root actions have neither the key nor the `root-action` sudo line, and self-update changes neither: run the install command again. Until then the server's page says it refuses AI root actions, and an incident that needs one says "the sudo rules on this server predate AI root actions; run the install command again". Root actions are Linux only.

## Self-update

An administrator can update agents from MonitorFlow instead of running the installer again[^0053]. The `self_update` command names a version and where to download it. The agent downloads the release, checks its signature against the release keys built into it and refuses anything else, whatever served it; it refuses older versions unless the command allows a downgrade. Then:

1. `sudo -n /usr/bin/monitorflow-agent self-update` checks the release again as root, writes the new binary next to `/usr/bin/monitorflow-agent`, keeps the running one as `/var/lib/monitorflow/self-update/previous` and renames the new one into place.
2. It starts the watchdog in a transient unit, `monitorflow-agent-self-update`, from the previous binary. The watchdog restarts `monitorflow-agent` and waits for the new agent to connect (5 minutes by default).
3. If the new agent does not connect in time, the watchdog puts the previous binary back and restarts the service. The command then fails with "rolled back to …".

The outcome is in `/var/lib/monitorflow/self-update/status.json`, and the watchdog's log is in `journalctl -u monitorflow-agent-self-update`. `/var/lib/monitorflow/self-update` belongs to root; the helper refuses it otherwise.

**Starting an update.** On a server's page, administrators of its customer see "Update agent to …" when the server holds a newer release than the agent runs; the Commands tab follows the update and shows "rolled back to …" if it came back. The API takes the same command: `POST /api/servers/{id}/commands` with `{"kind": "self_update", "version": "0.18.1"}`, and optionally `"allow_downgrade": true` and `"health_timeout_s"` (30 to 3600).

**Many servers at once.** An update campaign can update agents instead of packages: choose "MonitorFlow agent" and a version in the new campaign form (`agent_version` in `POST /api/campaigns`). Waves, maintenance windows and the failure threshold work as for package updates; a rolled-back server counts as failed.

**Automatic updates.** On by default[^0055]. Every 5 minutes the server moves online agents to the newest stable release it holds, never newer than the server itself, never to a pre-release and never backwards. Each site starts with one agent, as a first test; once it is updated and connected again, the site's other agents follow, a quarter of the site at a time. A server is updated automatically at most once per version: one that rolled back stays on its version until an administrator updates it or a newer release comes. When 2 updates of a release have failed (the threshold is a setting), its rollout halts everywhere and waits for a global administrator. Relays are updated the same way and first: an agent behind a relay waits until the relay runs the target version ([Installing a relay](deploy-relay.md#self-update)).

Updates › Agent updates (global administrators) shows the version being rolled out, its progress per site, and a halted rollout with the reason and a "Resume" button; global administrators can turn automatic updates off for the whole server, pause them all at once, or change the failure threshold there. Under Settings › Sites, the site's administrators can override the server-wide setting for one site, under Automatic updates: "Like the server", "Yes" or "No". `auto_update.enabled` in `server.toml` (or `MONITORFLOW_AUTO_UPDATE_ENABLED`) wins over the web interface and locks the switch there. Updates are audited as `agent.auto_update`, the start and halt of a rollout as `auto_update.rollout_started` and `auto_update.halted`, changes as `settings.auto_update`, `auto_update.resume` and `site.agent_auto_update`.

**Where agents download from.** The command lists, in order: the mirror listener of the agent's relay, when the relay mirrors and reported its `mirror.public_url` (relays copy the two newest releases the server holds, each cycle of their mirror sync, and check their signature first), the server's own copy at `<mirror_public_url>/agent/<version>/` when it holds that version, then `agent_download_url` (for GitHub, the release of that version; a self-hosted URL as it is, skipped by the agent if it serves another version). For sites without Internet access, give the server a copy of each release on its mirror listener, from a directory holding the release files:

```
tar -C ./monitorflow-0.18.1 -cf - . | docker compose exec -T server sh -c 'mkdir -p /tmp/release && tar -C /tmp/release -xf -'
docker compose exec server monitorflow-server agent-release import --dir /tmp/release
docker compose exec server monitorflow-server agent-release list
```

The server's image is read-only and its `/tmp` is a tmpfs, which `docker compose cp` cannot write to, hence `tar`[^0126]. The import checks the signature first. The web interface offers the newest version the server holds.

**Servers installed before self-update** lack the sudo line above: run the installer once more, which installs the new rules with the new binary. Until then `self_update` fails with "a password is required" and nothing changes. A self-update replaces the binary only; when a release changes the unit or the sudo rules, its notes say to run the installer.

## Major upgrades

A major upgrade moves a server to the next release of its distribution, one release at a time[^0182]:

| From | To | With |
| --- | --- | --- |
| Debian 12 (bookworm) | Debian 13 (trixie) | apt, sources rewritten by MonitorFlow |
| Ubuntu 22.04 (jammy) | Ubuntu 24.04 (noble) | `do-release-upgrade` |
| Ubuntu 24.04 (noble) | Ubuntu 26.04 (resolute) | `do-release-upgrade` |
| Red Hat Enterprise Linux 8 or 9 | 9 or 10 | leapp |
| Rocky Linux 8 | Rocky Linux 9 | leapp with the ELevate data |
| AlmaLinux 8 or 9 | 9 or 10 | leapp with the ELevate data |

Rocky Linux 9 to 10 is not offered: ELevate publishes no `leapp-data-rocky` for Rocky Linux 9 yet (checked 2026-11-27). It is a campaign of its own kind, "Major upgrade" in the new campaign form (`major_upgrade` in `POST /api/campaigns`), which only global administrators and administrators of the customer can create and start; neither a rule nor the AI ever starts one.

**The server must allow it.** `packages.major_upgrades = true` in `agent.toml`, which only root can write: `MF_MAJOR_UPGRADES_FROM_WEB=1` with the installer, or `sudo monitorflow-agent major-upgrades on` (`off` takes it back), then `systemctl restart monitorflow-agent` for the web interface to see it. The root helper reads the file itself before every upgrade, so a central server that is taken over cannot upgrade a server that did not agree.

**Checks.** The server's Updates tab, and the campaign form for every server picked, show what the agent checked with its last package report: every package of the current release up to date, no held or broken package, enough free space (2 GiB on `/`, 4 GiB on `/var`, 300 MiB on `/boot`, added up when they share a filesystem), no reboot pending, and the sources. Third-party sources are listed: they are switched off for the upgrade and left off, with a comment saying so, since their packages were built for the old release. The central server adds whether the server allows major upgrades, whether its agent knows the next release, and, for a Debian server on the mirrors, whether the mirrors carry Debian 13. The helper runs the checks again, after `apt-get update` (`dnf check-update` on the RHEL family), just before it starts, and refuses on any failed one.

- **Ubuntu** also needs the next LTS offered: `Prompt=lts` in `/etc/update-manager/release-upgrades` and `do-release-upgrade -c` finding it, which happens once that LTS has its first point release (24.04.1, 26.04.1). `ubuntu-release-upgrader-core` must be installed.
- **RHEL and its derivatives** need leapp installed: `dnf install leapp-upgrade` on RHEL; on Rocky Linux and AlmaLinux, the ELevate repository and data first, `dnf install https://repo.almalinux.org/elevate/elevate-release-latest-el8.noarch.rpm` (`el9` on 9), then `dnf install leapp-upgrade leapp-data-rocky` (or `leapp-data-almalinux`). Held packages are dnf's version locks, broken ones what `dnf check` reports, and third-party repositories are listed: leapp does not use them.
- **On the mirrors**, Ubuntu and the RHEL family go back to their own sources for the upgrade: their tools take the new release from the distribution and would leave the mirror files on the old one. The campaign sends "Revert package sources" to the server before its snapshot, and once its upgrade is done, points it at the mirrors of the new release, as "Use the … mirror" on its Updates tab does. Where the mirrors do not carry the new release yet, the server keeps its own sources, the `mirror` check says so beforehand as a warning, and the audit log says so after (`campaign.sources_kept_own`). When the upgrade fails, or the campaign stops or pauses before it, the server gets back the mirror sources it had. The server must reach its distribution's own repositories for the upgrade: one that only reaches the mirrors cannot use these tools.

`monitorflow-agent major-upgrade checks`, as any user on the server, prints the same checks. `GET /api/major-upgrades` returns the same.

**leapp preupgrade alone.** On the RHEL family, "Run leapp preupgrade" on the server's Updates tab (`POST /api/servers/{id}/major-upgrade/preupgrade`) runs `leapp preupgrade` by itself, before any campaign, for the same administrators. It needs the same consent and leapp installed, and changes nothing on the server: the helper starts it in the same `monitorflow-major-upgrade` unit, and its report shows under "Last leapp preupgrade", "No inhibitor" when leapp found none. Fix what it reports, run it again, then start the campaign. While it runs, the server takes no upgrade: a campaign's upgrade that reaches it then fails, saying leapp preupgrade is running.

**Snapshot.** Each server gets a Proxmox snapshot when it is a mapped guest, else a local LVM or ZFS snapshot, before its upgrade. Where neither is possible, the campaign form says so per server and the campaign needs "I accept that these servers cannot be rolled back by a snapshot" (`accept_limited_rollback`).

**On the server**, `sudo -n /usr/bin/monitorflow-agent major-upgrade` checks the signed command, the consent, the releases and the checks, then starts the transient unit `monitorflow-major-upgrade`, which survives a restart of the agent:

On **Debian**:

1. every source of the release moves to `trixie` (`sources.list`, `*.list` and deb822 `*.sources`, `non-free-firmware` added where `non-free` was used), after a copy of each file in `/var/lib/monitorflow/major-upgrade/backup/`;
2. `apt-get update`; on a failure the sources are put back as they were and nothing else changes;
3. `apt-get upgrade --without-new-pkgs`, then `apt-get full-upgrade`, non-interactive, keeping every changed configuration file;
4. `systemctl reboot`.

After step 3 starts, only the snapshot goes back.

On **Ubuntu**: `do-release-upgrade -f DistUpgradeViewNonInteractive`, which rewrites the sources, switches the third-party ones off and upgrades, keeping changed configuration files; then `systemctl reboot`. If it ends with the server still on the old release, the upgrade fails before the reboot. Its own logs are in `/var/log/dist-upgrade/`.

On **RHEL, Rocky Linux and AlmaLinux**: `leapp preupgrade`; any inhibitor in its report fails the upgrade with nothing changed, and the report (`/var/log/leapp/leapp-report.txt`) is shown as it is on the server's Updates tab, under "leapp's report". Fix what it says (`leapp answer` for the questions it asks), then run the campaign again. Then `leapp upgrade`, which prepares the upgrade environment, and `systemctl reboot` into it: the packages are upgraded there, and the server boots again into the new release. The phase is in `/var/lib/monitorflow/major-upgrade/state.json`, the full output in `/var/lib/monitorflow/major-upgrade/log` (root only) and `journalctl -u monitorflow-major-upgrade`.

**Waves.** One server of a batch at a time by default (`parallel`), the first batch as the pilot, inside the campaign's maintenance windows, stopping at the first failure by default. A server is done once it rebooted, its agent reports the new release, and no check fails on it that did not fail before; it fails when a step fails, when its checks are not back 30 minutes after it returned, or 6 hours after its upgrade started.

Hosts installed before major upgrades lack the sudo line and the setting: run the install command again with `MF_MAJOR_UPGRADES_FROM_WEB=1`.

## Software from the catalogue

Campaigns and the API install and remove software of the catalogue on Linux servers whose administrator allowed it, with the distribution's own manager: apt on Debian and Ubuntu, dnf on RHEL and its derivatives[^0188]. Each server takes the catalogue entries of its manager; a campaign can list `nginx` for apt and for dnf, and each server gets its own.

**The server must allow it.** `[commands] software = true` in `agent.toml`, which only root can write: `MF_SOFTWARE_FROM_WEB=1` with the installer, or `sudo monitorflow-agent software on` (`off` takes it back). The root helper reads the file itself at each change; restart the agent (`systemctl restart monitorflow-agent`) for the web interface to see it.

**Turning it off from the web interface.** Administrators of the server's site can turn software installs off from the server's page (`POST /api/servers/{id}/software` with `{"on": false}`): the agent writes `/var/lib/monitorflow/agent/software-off`, and the agent and the root helper refuse every install and removal from then on. Only the server's administrator turns it on again, with `sudo monitorflow-agent software on` or the installer with `MF_SOFTWARE_FROM_WEB=1`, which remove that file.

**On the server**, `sudo -n /usr/bin/monitorflow-agent packages software` reads the signed `software` command, checks the consent, the file above, the signature (ADR-0108) and the package names (letters, digits and `.+_:-`, never an option, a path, a glob or a group), then runs:

- apt: `apt-get -q update`, then `apt-get -q -y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold --no-upgrade install <names>`, or the same options with `remove <names>`, with `DEBIAN_FRONTEND=noninteractive`;
- dnf: `dnf -q -y install <names>` or `dnf -q -y remove <names>`.

A package installed already is skipped ("nginx is installed already"), and so is one to remove that is not installed. Never `purge`, `autoremove` or a package file. With "Allow reboot", the server restarts a minute later when the change asks for it.

**Packages from a mirror.** An apt or dnf entry can name a mirror of the central server it installs from, for software outside the distribution's own repositories. A campaign of such software adds that mirror to each server's sources first (`configure_sources` in `add` mode, pinned to the mirror's newest published snapshot when the campaign is saved), installs, then puts the server's sources back, as pinned update campaigns do. Every Linux server of the campaign must then be of that mirror's distribution. A single command cannot do it: it would install from the server's own sources.

Hosts installed before software installs lack the sudo line: run the install command again. Until then the server reports software installs as unsupported and campaigns skip it with that reason.

## Pointing a server at the mirrors

On the central server, set the URL servers reach the mirror listener at, for example `http://mirror.example.net:7480`: "Package address" under Settings › General, or `mirror_public_url`. Then an administrator of the server's customer opens the server's Updates tab and chooses "Use the … mirror" under Package sources; "Go back to its own sources" undoes it. A site's page does the same for every server of the site. Through the API:

```
POST /api/servers/{id}/sources/use-mirror
POST /api/servers/{id}/sources   {"mirrors": [{"name": "debian-12"}], "mode": "replace"}
DELETE /api/servers/{id}/sources
```

The first request points the server at the mirrors of its distribution, as the button does. The second names the mirrors, `current` snapshot by default. The third restores the sources the server had before. Follow the result with `GET /api/commands/{id}`. A failed post-check (`apt-get update` or `dnf makecache`) puts the server back as it was on its own and reports the error. The server must be able to reach `mirror_public_url`, unless its agent connects through a relay that serves the mirrors.

**Additional repositories.** A server also takes repositories assigned to it or to its site, like Docker's or your own, next to its own sources or the mirrors: section "Additional repositories" of its Updates tab or of the site's page. See [How to install from Docker, GitLab or your own repository](guides/add-package-repositories.md).

**Third-party repositories stay.** The mirrors replace only the server's entries of its distribution, recognised by their address: `deb.debian.org` and Debian's country mirrors, `security.debian.org`, the Ubuntu archive and its country mirrors, `security.ubuntu.com`, the Rocky Linux and AlmaLinux mirror lists, an installation disc, and the upstream of each mirror. Each is switched off where it is, with a comment: a one-line apt entry commented out, a deb822 stanza set to `Enabled: no`, a dnf repository set to `enabled=0`. Every other repository, like Proxmox VE's, Docker's or PostgreSQL's, stays on and keeps its updates; the command's `parameters.replaces` lists the addresses. On a site without Internet, switch off the third-party repositories the server cannot reach, or copy them to a mirror: dnf fails on a repository it cannot reach, and apt warns. An agent older than its central server may still set every other source aside: it keeps third-party repositories once updated. A server pointed at the mirrors before keeps its repositories set aside until its sources next change: choose "Go back to its own sources", then "Use the … mirror" again[^0228].

Behind a relay with mirroring enabled (`[mirror] enabled = true`), the servers of its site reach the relay's `mirror_listen_addr` at its first server name on that port, or at `mirror.public_url` in the relay's configuration when set, for example `http://relay.example.net:7480` ([Installing a relay](deploy-relay.md#mirrors)). The relay reports that URL to the server with the snapshots it holds, and `GET /api/relays/{id}` shows it as `mirror_url`. Sources then point at the relay when it holds every snapshot requested (for `current`, any snapshot of the mirror), and at `mirror_public_url` otherwise[^0037]. The choice is made when the command is queued: if the relay later drops the snapshot or stops mirroring, send the sources again.

## Script checks

The "A script reports OK" check runs only scripts an administrator installed in the agent's scripts folder, `/etc/monitorflow/scripts.d` (`script_dir` under `[sensors]` in `agent.toml`), owned by root and not writable by others:

```sh
install -o root -g root -m 0755 check_backup /etc/monitorflow/scripts.d/
```

A packaged Nagios plugin can be linked in one by one, like `ln -s /usr/lib/nagios/plugins/check_disk /etc/monitorflow/scripts.d/`; never point `script_dir` at the whole plugin folder. The agent never runs `negate`, `urlize` or `check_by_ssh`, which run whatever command they are given[^0112].

Arguments set through the API are refused unless the server allows them: add `script_args = "any"` under `[sensors]` and restart the agent. Agents updated from an earlier version stop running checks with arguments until then; the check shows as refused by this agent, with that setting in the reason. Allow arguments only if every script in the folder treats them as untrusted.

## Windows

The Windows agent is the same binary built for `x86_64-pc-windows-msvc`[^0047]. Each release carries it as `monitorflow-agent-windows-x86_64.exe`, and its MSI package as `monitorflow-agent-windows-x86_64.msi`; CI uploads them as the `monitorflow-agent-windows-x86_64` and `monitorflow-agent-windows-x86_64-msi` artifacts. It runs as the service `MonitorFlowAgent` under its virtual account `NT SERVICE\MonitorFlowAgent`, which has no administrator rights.

### Install with the MSI

The package[^0050] does every manual step below: binary, service, failure actions, folders and ACLs, the [Windows Update service](#windows-update-service) `MonitorFlowUpdate`, and it registers the `MonitorFlowAgent` event source. The Add servers page gives the lines that download and install it. By hand, in an elevated PowerShell, with a token from the web interface:

```powershell
msiexec /i monitorflow-agent-windows-x86_64.msi /qn /l*v install.log `
  UPSTREAM_URL=https://relay.example.com:7443 ENROLLMENT_TOKEN=mfe1.…
```

| Property | Effect |
| --- | --- |
| `UPSTREAM_URL` | Writes `%ProgramData%\MonitorFlow\agent.toml` with it, unless the file exists, and starts the service. Without it, nothing is written and the service is not started: copy `agent.windows.example.toml` from `%ProgramFiles%\MonitorFlow`, then `Start-Service MonitorFlowAgent` |
| `ENROLL_URL` | Optional `enroll_url`, needed behind a relay |
| `ENROLLMENT_TOKEN` | Optional single-use token. The MSI log shows asterisks in its place. Remove it from `agent.toml` once connected (below) |
| `REMOVE_DATA=1` | On uninstall, also deletes `%ProgramData%\MonitorFlow`: configuration, identity and logs |
| `AI_COMMANDS_FROM_WEB=1` | Let administrators turn AI commands on and off from the server's page, on a new install or an upgrade: sets `[commands] from_web = true` in `agent.toml`, as `ai-commands from-web on` does[^0098] |
| `ALLOW_SCRIPTS=1` | Let the agent run scripts of the script library, on a new install or an upgrade: sets `[commands] scripts = true` in `agent.toml`, as `scripts on` does[^0189] |
| `REMOTE_TERMINAL=1` | Let people open a terminal on this server from its page, on a new install or an upgrade: sets `[remote] terminal = true` in `agent.toml`, as `remote-access terminal on` does; `REMOTE_TERMINAL=0` refuses it[^0190] |
| `REMOTE_FILES=1` | Let people browse and transfer files on this server from its Files tab, on a new install or an upgrade: sets `[remote] files = true` in `agent.toml`, as `remote-access files on` does; `REMOTE_FILES=0` refuses it. The files are seen as the agent's account, `NT SERVICE\MonitorFlowAgent`[^0198] |
| `REMOTE_PROCESSES=read\|change\|off` | Let people see the processes of this server from its Processes tab (`read`), and also end them (`change`), on a new install or an upgrade: sets `[remote] processes` in `agent.toml`, as `remote-access processes` does; `off` refuses it. Any other value fails the install[^0241] |
| `REMOTE_SERVICES=read\|change\|off` | The same for the Services tab: see the services, and also start, stop, restart them and choose whether they start at boot, never the agent's, Defender's or the firewall's. Sets `[remote] services`[^0241] |
| `REMOTE_REGISTRY=read\|change\|off` | The same for the Registry tab: browse the registry as the agent's account (`read`), and also create, change and delete values and keys as LocalSystem (`change`), never Defender's, the firewall's or the agent's own. Sets `[remote] registry`[^0241] |
| `REMOTE_DESKTOP=1` | Let people open this server's desktop from its page, through its own Remote Desktop service, on a new install or an upgrade: sets `[remote] desktop = true` in `agent.toml`, as `remote-access desktop on` does; `REMOTE_DESKTOP=0` refuses it. A consent of its own, apart from terminals. "Allow a remote desktop" on the Add servers page, unticked by default, adds it[^0190] |
| `SOFTWARE_FROM_WEB=1` | Let administrators install and remove software of the catalogue on this server, on a new install or an upgrade: sets `[commands] software = true` in `agent.toml`, as `software on` does. "Allow installing and removing software from the web interface" on the Add servers page, off by default, adds it to the command[^0188] |

An invalid URL makes the install fail and roll back; `install.log` has the custom action `WriteAgentConfig` failing. The package is not signed yet, so Windows shows an unknown publisher.

The package refuses to install when someone other than an administrator made `%ProgramData%\MonitorFlow` or put something in it first, as any user of the server can: the install stops and rolls back (msiexec exits with 1603). Look at what the folder holds and who owns it (`Get-ChildItem -Recurse -Force "$env:ProgramData\MonitorFlow" | Get-Acl | Format-Table Path, Owner`), remove it if it is not yours, or after checking it give it to the administrators with `icacls "$env:ProgramData\MonitorFlow" /setowner *S-1-5-32-544 /T`, then install again.

Installing a newer package upgrades in place: the service restarts with the new binary, and `agent.toml` and the identity are kept. `msiexec /x monitorflow-agent-windows-x86_64.msi /qn` (or Apps and Features) removes the binary and both services and keeps `%ProgramData%\MonitorFlow`, so a reinstall keeps the same identity; "Remove …" on the server's page gives a line that also deletes it (`REMOVE_DATA=1`). When the service stops on an error, the Application event log has the reason, from the source `MonitorFlowAgent`.

### Install by hand

These steps are what the MSI does. Run them in an elevated PowerShell, in this order: the service account exists only once the service is created, and the ACLs name it. Instead of copying the example, `monitorflow-agent.exe --config "$data\agent.toml" init-config --upstream-url https://… --enrollment-token …` writes a minimal `agent.toml`, as the MSI does.

```powershell
$bin  = "$env:ProgramFiles\MonitorFlow"
$data = "$env:ProgramData\MonitorFlow"
New-Item -ItemType Directory -Force $bin, "$data\agent", "$data\scripts.d" | Out-Null
Copy-Item monitorflow-agent.exe "$bin\monitorflow-agent.exe"
Copy-Item agent.windows.example.toml "$data\agent.toml"   # then set upstream_url

sc.exe create MonitorFlowAgent DisplayName= "MonitorFlow agent" start= auto `
  obj= "NT SERVICE\MonitorFlowAgent" `
  binPath= "`"$bin\monitorflow-agent.exe`" --config `"$data\agent.toml`" service"
sc.exe failure MonitorFlowAgent reset= 86400 actions= restart/60000/restart/60000/restart/60000

# Configuration and scripts: the service reads, administrators write.
icacls $data /inheritance:r /grant:r "SYSTEM:(OI)(CI)F" "Administrators:(OI)(CI)F" "NT SERVICE\MonitorFlowAgent:(OI)(CI)RX"
# Identity, sensor configuration, command journal and logs: the service writes.
icacls "$data\agent" /inheritance:r /grant:r "SYSTEM:(OI)(CI)F" "Administrators:(OI)(CI)F" "NT SERVICE\MonitorFlowAgent:(OI)(CI)M"
# Scripts: the same as the configuration, protected on its own.
icacls "$data\scripts.d" /inheritance:r /grant:r "SYSTEM:(OI)(CI)F" "Administrators:(OI)(CI)F" "NT SERVICE\MonitorFlowAgent:(OI)(CI)RX"
```

**Self-update on Windows.** The agent hands a downloaded, checked release to `MonitorFlowUpdate`, which checks it again, renames the running `monitorflow-agent.exe` to `monitorflow-agent.previous.exe`, puts the new one in place and restarts `MonitorFlowAgent`; if the new agent does not connect in time it renames them back. The MSI installs the update service; by hand, create it as in [Windows Update service](#windows-update-service). Its log, `%ProgramData%\MonitorFlow\update\update.log`, shows each step. The MSI still records the version it installed: a later MSI upgrade works as usual, and repairing the older MSI would put its binary back.

Start from `deploy/config/agent.windows.example.toml`. Its paths assume `%ProgramData%` is `C:\ProgramData`. Use single-quoted TOML strings for paths, so backslashes are not escapes. `%ProgramFiles%` lets only administrators write by default, which keeps the binary as safe as a root-owned `/usr/bin/monitorflow-agent`. The agent also protects what it writes itself: the private key, the command journal and the directories it creates get a DACL for `SYSTEM`, `Administrators` and their owner only, whatever the parent allows. At start, it logs a warning when the key's DACL allows anyone else.

### First connection

A service has no shell to pass `MONITORFLOW_ENROLLMENT_TOKEN` from. Put the token in `agent.toml` for the first start instead, which the MSI's `ENROLLMENT_TOKEN` does: the ACLs above make the file readable only by the service and administrators. Remove the token once the log says `identity loaded`.

```powershell
Start-Service MonitorFlowAgent
Get-Content "$data\agent\logs\agent.log" -Wait
```

As a service, the agent logs to `<data_dir>\logs\agent.log`. At 16 MiB the file moves to `agent.log.1`, replacing the older one. If the service stops at once, for example because the configuration is invalid, the System event log has the control manager's event 7024 with service-specific error 1, and `agent.log` has the reason when logging had started. `Stop-Service MonitorFlowAgent` stops the agent cleanly. `sc.exe delete MonitorFlowAgent` removes the service.

Make the first connection and run the agent through the service only. Started from an elevated console, the agent writes its identity as `Administrators`, and the service can then not read it. If that happened, delete `$data\agent\tls` and connect again with a new token. Without the `service` argument, `monitorflow-agent.exe` runs in the console until Ctrl+C. That is meant for `sensors probe`, for example `monitorflow-agent.exe sensors probe port --param port=3389`.

### Log files

The "A log file gets a line" check reads only files in the folders listed in `log_dirs`, which is empty on Windows: there is no common folder of text logs. List the folders in `agent.toml`, give the service read access to them, and restart the agent:

```powershell
# In agent.toml, under [sensors]: log_dirs = ['D:\Logs\MyApp']
icacls D:\Logs\MyApp /grant "NT SERVICE\MonitorFlowAgent:(OI)(CI)RX"
Restart-Service MonitorFlowAgent
```

The agent opens log files so that their program can still write, rename and delete them. It follows a file renamed or truncated by its rotation, reads UTF-8 and UTF-16 files with a byte order mark, and resumes where it stopped after a restart. Paths start with a drive letter: shares (`\\server\share`) and wildcards are not supported, so logs named by date, like IIS's, cannot be watched yet[^0085].

### Windows Update service

Updates, update reports and self-updates go through a second service, `MonitorFlowUpdate`[^0049][^0053]. The MSI installs it; these steps are for a manual install. It is the same binary started as `update-service` under LocalSystem, because the agent's account cannot install updates. It accepts typed requests from the agent only, on the named pipe `\\.\pipe\MonitorFlowUpdate`, whose access list admits `SYSTEM` and `NT SERVICE\MonitorFlowAgent` and nobody else. It reads no configuration file. In the same elevated PowerShell:

```powershell
sc.exe create MonitorFlowUpdate DisplayName= "MonitorFlow update service" start= auto `
  obj= LocalSystem binPath= "`"$bin\monitorflow-agent.exe`" update-service"
sc.exe failure MonitorFlowUpdate reset= 86400 actions= restart/60000/restart/60000/restart/60000
Start-Service MonitorFlowUpdate
Get-Content "$data\update\update.log"   # "update service listening"
```

The service logs to `%ProgramData%\MonitorFlow\update\update.log`, rotated at 16 MiB like the agent's log. Without it the agent runs as before, but it sends no update report, logs a warning every 5 minutes, and fails `apply_updates` and `self_update` with "the update service is not running". The two services can be installed in either order. `sc.exe delete MonitorFlowUpdate` removes it.

Updates come from the source the machine is configured for: Windows Update, Microsoft Update, or the WSUS server set by Group Policy, together with its approvals. MonitorFlow never changes that source, and its mirrors do not apply to Windows. Windows keeps its own automatic updates. On servers patched by campaigns, set them to notify or download only (Group Policy "Configure Automatic Updates", option 2 or 3), so installs happen in campaign windows. The server's Updates tab shows the source the agent reads from that policy, like "Updates come from WSUS at http://wsus.example:8530", and warns when the policy contradicts itself, for example a WSUS server named but not turned on[^0086].

### Third-party apps through winget

Apps that winget knows, installed machine-wide, are listed and updated through the update service, which runs winget as LocalSystem[^0139]. winget supports that only through its PowerShell module in PowerShell 7, so an administrator installs both once. MonitorFlow never installs them. In an elevated PowerShell:

```powershell
# PowerShell 7, machine-wide, from its MSI; then, in pwsh:
Install-Module Microsoft.WinGet.Client -Scope AllUsers
```

Without them the server's Updates tab shows winget as not installed, with the reason ("PowerShell 7 is not installed"), and Windows updates work as before. winget is supported on Windows Server 2025 and Windows 10 and 11; on Windows Server 2019 and 2022 it works only experimentally, and not at all on Server Core. Updates use the sources winget has configured, except the store source, and follow the App Installer Group Policy: with "Enable App Installer" off nothing runs, and with "Enable App Installer Default Source" off the community source is left out. Apps installed for a single user are not seen. Each app has 30 minutes, and at most 100 are updated by one command.

### What works on Windows

| Feature | State |
| --- | --- |
| First connection, certificate renewal, stream, inventory | As on Linux; `os_family` is `windows`, the version comes from the registry, like `Windows Server 2022 Datacenter 21H2 build 20348.2849` |
| Sensors | `cpu`, `memory`, `disk`, `diskio`, `net`, `port`, `script` (PowerShell or a program), `log`, `windows_service` and `eventlog`[^0048], website and plugin checks, and `hyperv` for the virtual machines of a Hyper-V host, once the agent's account is in "Hyper-V Administrators" ([Monitor VMware and Hyper-V](guides/monitor-vmware-hyper-v.md))[^0156]. `systemd` is refused as "not supported on this platform" in the agent's configuration acknowledgement |
| Update reports | Pending and installed software updates by KB number, with title, classification, MSRC severity, size and restart state, plus whether Windows waits for a restart. Needs the update service (above) |
| `apply_updates`, update campaigns | Through the update service. All pending updates except feature upgrades, `security_only` for the Security Updates classification, or named KB numbers or update IDs (`KB5034441`). Restarts only with `allow_reboot`, one minute after the result. Windows servers may join any campaign: pinned mirror snapshots do not apply to them |
| `configure_sources`, `revert_sources` | Refused by the API for Windows servers, and by the agent with "package sources are not supported on Windows yet" |
| `shell` (AI remediation) | Off until turned on ([below](#ai-commands-on-windows)). Commands run in Windows PowerShell 5.1 as the agent's account, and the server classifies them by rules written for PowerShell[^0084] |
| `root_action` (AI root actions) | Refused: Linux only[^0181] |
| Third-party apps | winget apps installed machine-wide, listed with every report and updated after Windows updates when a command or campaign selects them. Needs PowerShell 7 and the winget module ([above](#third-party-apps-through-winget)) |

There are no sudo rules on Windows. The only privileged part is the update service, which accepts typed requests from the agent alone.

### AI commands on Windows

AI remediation sends a Windows server PowerShell commands[^0084]. The agent refuses them until an administrator allows them on that server. In an elevated PowerShell:

```powershell
& "$env:ProgramFiles\MonitorFlow\monitorflow-agent.exe" ai-commands on
Restart-Service MonitorFlowAgent
```

The first line sets `[commands] shell = true` in `agent.toml` and leaves the rest of the file as it is; the setting is kept across upgrades. `ai-commands off` takes it back. Either one also undoes what the web interface last set. The server's page shows the change once the agent is back, and gives these lines on its Commands tab.

To let administrators turn AI commands on and off from the server's page instead, run `ai-commands from-web on` the same way, then restart the service; `ai-commands from-web off` takes it back. The MSI's `AI_COMMANDS_FROM_WEB=1` does the same at install[^0098].

To let the agent run scripts of the script library, run `monitorflow-agent.exe scripts on` the same way, then restart the service; `scripts off` takes it back. The MSI's `ALLOW_SCRIPTS=1` does the same at install[^0189].

Each command runs in Windows PowerShell 5.1 from the system directory, as `NT SERVICE\MonitorFlowAgent`, from `C:\`, with the system `PATH`, and is stopped with everything it started at the time limit. That account is not an administrator: it reads services, processes, the System and Application event logs, disks and network state, but cannot restart most services. To let AI restart one service after approval, grant the account that right on that service, for example with `sc.exe sdshow` and `sc.exe sdset`, adding `(A;;RPWPLCRC;;;S-1-5-80-546755567-1596817566-60379001-3258130523-3598288828)` (the service SID of `MonitorFlowAgent`). Without it, the command fails with "access denied" and the incident goes to a person.

### Remote terminals

People of the roles the central server allows can open a terminal on a server from its Terminal tab, through the agent's connection and its relay: nothing to open or install[^0190]. The server must allow it first, on the server itself:

```
sudo monitorflow-agent remote-access terminal on      # Linux, or MF_REMOTE_TERMINAL=1 with the installer
sudo systemctl restart monitorflow-agent
```

```powershell
& "$env:ProgramFiles\MonitorFlow\monitorflow-agent.exe" remote-access terminal on
Restart-Service MonitorFlowAgent
```

`remote-access terminal off` takes it back. The shell runs as the agent's user (`monitorflow` with a login shell on Linux, `NT SERVICE\MonitorFlowAgent` with Windows PowerShell on Windows). On Linux, `remote-access terminal-user <account>` (or `MF_REMOTE_TERMINAL_USER`) makes it that account's login shell instead, started by the root helper `remote-shell` once it checked the signed command; it is never root unless you name root there. Keystrokes and output are sealed end to end between the central server and the agent, so relays cannot read or change them. While a session is open, people logged in on the server are told who opened it (`wall` on Linux, `msg` on Windows), and again when it closes. Sessions close after the idle time the central server sets, 15 minutes by default, and after 12 hours.

### Remote desktops (Windows)

On a Windows server, people of the same roles can also open its desktop from the Remote desktop tab, whose Open the desktop button shows it in a browser tab of its own[^0193]: the agent reaches the server's own Remote Desktop service on `127.0.0.1:3389`, and nothing else, and carries it through its connection and its relay, sealed as terminals are; no port opens, the firewall rule for Remote Desktop can stay closed[^0190]. The person signs in with an account of the server, as with any Remote Desktop client, network level authentication included; MonitorFlow does not keep the password. The server must allow it, apart from terminals, and Remote Desktop must be turned on in its settings ("Enable Remote Desktop"):

```powershell
& "$env:ProgramFiles\MonitorFlow\monitorflow-agent.exe" remote-access desktop on   # or REMOTE_DESKTOP=1 with the MSI
Restart-Service MonitorFlowAgent
```

`remote-access desktop off` takes it back. The session is the server's usual Remote Desktop session: Windows Server gives one of its own, while Windows 10 or 11 allows one session at a time, so the person at its screen is disconnected. It closes after the same idle time as terminals and after 12 hours, people logged in are told who opened it, and it is audited and, where the central server's settings record sessions, recorded: the central server keeps pictures of the screen from the RDP it carries (ADR-0192). The clipboard is shared with the browser and files are copied only as the central server's settings allow (by default the clipboard, not files), and each copy and file is audited. Windows Server 2016 or newer, or Windows 10 or newer, is needed: the central server speaks TLS 1.2 or 1.3 with the service.

The desktop is the size of that browser tab and follows it when the window changes size; the Full screen button gives it the whole screen and, in Chrome and Edge, sends keys such as the Windows key and Alt+Tab to the server (hold Escape to leave full screen). The Windows password is typed in that tab only. Closing the tab ends the session. The Remote desktop tab of the server's page keeps the list of past sessions and their replays.

### Files

People of the same roles can browse a server's folders from its Files tab, download and send files, rename, move, create folders and delete, where the server allows it[^0198]:

```sh
sudo monitorflow-agent remote-access files on      # Linux, or MF_REMOTE_FILES=1 with the installer
sudo systemctl restart monitorflow-agent
```

```powershell
& "$env:ProgramFiles\MonitorFlow\monitorflow-agent.exe" remote-access files on   # or REMOTE_FILES=1 with the MSI
Restart-Service MonitorFlowAgent
```

`remote-access files off` takes it back. Files are seen as the account terminals run as: the agent's user, or on Linux the `terminal-user` you chose, through the root helper `remote-files`, which checks the signed command as `remote-shell` does. The explorer reaches what that account may, as its terminal would; a folder it may not read says so and names the account. The address of the page keeps the open folder, so a reload stays there and the browser's Back button returns to the last one. Each request and each part of a file is sealed between the central server and the agent, so relays cannot read or change them. Every download, upload, rename, move, new folder and deletion is in the audit log with its path and size, never what the file holds; a transfer is no larger than the largest transfer set on the central server, 1 GiB by default, and moves at most 2 MiB a second so the agent's samples keep flowing.

### Processes, services and registry

People of the same roles can see a server's processes, its services and, on Windows, its registry from the Processes, Services and Registry tabs, where the server allows each one, and change them where it allows changes[^0241]. Each tool has its own consent, `read` (see without changing) or `change` (see and change):

```sh
sudo monitorflow-agent remote-access processes read     # Linux, or MF_REMOTE_PROCESSES=read with the installer
sudo monitorflow-agent remote-access services change    # or MF_REMOTE_SERVICES=change
sudo systemctl restart monitorflow-agent
```

```powershell
& "$env:ProgramFiles\MonitorFlow\monitorflow-agent.exe" remote-access processes read   # or REMOTE_PROCESSES=read with the MSI
& "$env:ProgramFiles\MonitorFlow\monitorflow-agent.exe" remote-access registry change  # or REMOTE_REGISTRY=change
Restart-Service MonitorFlowAgent
```

`remote-access <tool> off` takes it back. The tabs read as the agent's account: on Linux it sees every process with its command line, which may hold a password given on it; on Windows it sees every process, but the user and command line only of those its account may open. Changes run as root through the helper `remote-change` on Linux, one more line of the sudo rules (run the install command again on servers installed before), and as LocalSystem through the update service on Windows; each checks the signed command and the consent itself. Neither ever stops or ends the agent, its update service, Defender or the firewall. Every change is in the audit log, the registry's with what was there before and after.

### Software from the catalogue on Windows

Campaigns and the API install and remove software of the catalogue on Windows servers whose administrator allowed it: winget packages, and MSI files uploaded to the catalogue[^0188]. The update service installs them as LocalSystem. winget packages need PowerShell 7 and the `Microsoft.WinGet.Client` module, as for third-party updates[^0139]. An MSI file comes from the mirror listener of the server's relay or of the central server, over plain HTTP; the update service checks its size and SHA-256 against the signed command, then runs `msiexec /i <file> /qn /norestart`, or `msiexec /x {ProductCode} /qn /norestart` to remove it. In an elevated PowerShell:

```powershell
& "$env:ProgramFiles\MonitorFlow\monitorflow-agent.exe" software on
Restart-Service MonitorFlowAgent
```

It sets `[commands] software = true` in `agent.toml`; `software off` takes it back. The update service reads the file at each request, so `software off` stops installs at once, and the agent reports the change after the restart. As on Linux, the server's page can only turn it off, and `software on` turns it on again. The MSI's `SOFTWARE_FROM_WEB=1` does the same at install.

[^0007]: [ADR-0007: Enrollment bootstrap](adr/0007-enrollment-bootstrap.md)
[^0010]: [ADR-0010: Certificate renewal driven by the peer](adr/0010-certificate-renewal.md)
[^0025]: [ADR-0025: Relay forwarding model](adr/0025-relay-forwarding.md)
[^0028]: [ADR-0028: Renewal through relays and relay chaining](adr/0028-relay-renewal-and-chaining.md)
[^0031]: [ADR-0031: Command channel, package updates and package reports](adr/0031-command-channel-and-updates.md)
[^0032]: [ADR-0032: Package source configuration](adr/0032-package-source-configuration.md)
[^0035]: [ADR-0035: Source configuration commands](adr/0035-source-configuration-commands.md)
[^0036]: [ADR-0036: Package update helper](adr/0036-package-update-helper.md)
[^0037]: [ADR-0037: Relay mirror URLs](adr/0037-relay-mirror-urls.md)
[^0228]: [ADR-0228: The mirrors replace the distribution's entries only](adr/0228-mirrors-replace-the-distribution-only.md)
[^0047]: [ADR-0047: Windows agent](adr/0047-windows-agent.md)
[^0048]: [ADR-0048: Windows sensors](adr/0048-windows-sensors.md)
[^0085]: [ADR-0085: The log file sensor on Windows, and positions kept across restarts](adr/0085-log-file-sensor-on-windows.md)
[^0049]: [ADR-0049: Windows Update](adr/0049-windows-update.md)
[^0050]: [ADR-0050: Windows agent MSI](adr/0050-windows-agent-msi.md)
[^0052]: [ADR-0052: Agent releases and the Linux installer](adr/0052-agent-releases.md)
[^0053]: [ADR-0053: Signed releases and agent self-update](adr/0053-agent-self-update.md)
[^0054]: [ADR-0054: Agent install sources](adr/0054-agent-install-sources.md)
[^0055]: [ADR-0055: Automatic agent and relay updates](adr/0055-automatic-updates.md)
[^0062]: [ADR-0062: Remove a server](adr/0062-remove-a-server.md)
[^0063]: [ADR-0063: Agent on any Linux](adr/0063-agent-on-any-linux.md)
[^0064]: [ADR-0064: AI setup in the interface](adr/0064-ai-setup-in-the-interface.md)
[^0073]: [ADR-0073: Reusable install keys per site](adr/0073-reusable-install-keys.md)
[^0084]: [ADR-0084: AI remediation on Windows](adr/0084-windows-remediation.md)
[^0086]: [ADR-0086: Where Windows servers take their updates from](adr/0086-windows-update-source.md)
[^0091]: [ADR-0091: System logs](adr/0091-system-logs.md)
[^0094]: [ADR-0094: Local LVM and ZFS snapshots before a change](adr/0094-local-snapshots.md)
[^0098]: [ADR-0098: AI commands turned on and off from the web interface](adr/0098-ai-commands-from-the-web-interface.md)
[^0182]: [ADR-0182: Major distribution upgrades](adr/0182-major-distribution-upgrades.md)
[^0190]: [ADR-0190: Remote terminals and desktops through the agent's connection](adr/0190-remote-terminals.md)
[^0193]: [ADR-0193: The live remote desktop in a browser tab of its own](adr/0193-remote-desktop-in-its-own-tab.md)
[^0198]: [ADR-0198: Files on a server, through the agent's connection](adr/0198-remote-files.md)
[^0241]: [ADR-0241: Processes, services and the registry of a server, from its page](adr/0241-processes-services-and-registry.md)
[^0175]: [ADR-0175: A diagnosis for every alert, commands where allowed](adr/0175-diagnosis-for-every-alert.md)
[^0181]: [ADR-0181: AI root actions, and the diagnosis in the reader's language](adr/0181-ai-root-actions.md)
[^0189]: [ADR-0189: Script library and automation rules](adr/0189-script-library-and-automation-rules.md)
[^0188]: [ADR-0188: Software deployment and update approvals](adr/0188-software-deployment.md)
[^0103]: [ADR-0103: Plugins](adr/0103-plugins.md)
[^0108]: [ADR-0108: Root helpers verify signed commands](adr/0108-root-helpers-verify-signed-commands.md)
[^0111]: [ADR-0111: Agent-side limit on where port checks connect](adr/0111-port-check-targets.md)
[^0150]: [ADR-0150: Website checks](adr/0150-website-checks.md)
[^0156]: [ADR-0156: VMware and Hyper-V](adr/0156-vmware-and-hyper-v.md)
[^0112]: [ADR-0112: Script arguments need the host's consent](adr/0112-script-arguments-policy.md)
[^0126]: [ADR-0126: Containers without capabilities, third-party images by digest](adr/0126-container-hardening-and-pinned-images.md)
[^0139]: [ADR-0139: Third-party updates on Windows through winget](adr/0139-winget-updates.md)
[^0140]: [ADR-0140: Flatpak and Snap updates on Linux](adr/0140-flatpak-and-snap-updates.md)
[^0165]: [ADR-0165: New AI remediation attempts on an alert still open](adr/0165-new-remediation-attempts.md)
