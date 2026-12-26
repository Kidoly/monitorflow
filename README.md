<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/banner-dark.svg">
  <img alt="MonitorFlow: watch your servers, fix what breaks, keep them up to date." src="docs/images/banner.svg" width="100%">
</picture>

<p align="center">
  <a href="https://github.com/Kidoly/monitorflow/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/Kidoly/monitorflow?label=release&color=8b4dff"></a>
  <a href="https://github.com/Kidoly/monitorflow/actions/workflows/ci.yml?query=branch%3Amain"><img alt="CI" src="https://github.com/Kidoly/monitorflow/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="LICENSE"><img alt="Licence: AGPL-3.0" src="https://img.shields.io/github/license/Kidoly/monitorflow?label=licence&color=6a2bd6"></a>
  <img alt="Agents for Linux and Windows" src="https://img.shields.io/badge/agents-Linux%20%7C%20Windows-5a5d66">
</p>

<p align="center">
  <strong>Open source monitoring and fleet management for your Linux and Windows servers.</strong><br>
  MonitorFlow watches your servers, tells you when something goes wrong, and keeps them up to date, all from one web page.<br>
  Made for a company running its own servers and for service providers running servers for their customers.
</p>

<p align="center">
  <a href="#get-started-in-5-minutes">Get started</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="docs/guides/README.md">Guides</a> ·
  <a href="docs/api/openapi.json">API</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/screens/tour-dark.webp">
  <img alt="A short tour of the web interface: the fleet searched for db-0, the server db-02, the Incidents page, its disk incident and, under it, the chat with the AI, where its command waits for approval, and the Operations overview dashboard." src="docs/images/screens/tour.webp" width="100%">
</picture>

> [!NOTE]
> **Early development.** The one-line installer installs the [latest release](https://github.com/Kidoly/monitorflow/releases/latest). Some features described in `docs/` are only on the `main` branch and come with the next release.

## What you get

### Your whole fleet on one page

Every server and whether it is online, the ones that need a look first, with their site and agent version. What is wrong with each one is under Incidents.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/screens/fleet-dark.png">
  <img alt="The fleet page: quick filters (Offline, Agent out of date, Linux, Windows) above the servers; app-04, offline with an agent out of date, under Needs a look, then the online servers, each with its system, agent version, site and last contact." src="docs/images/screens/fleet.png" width="100%">
</picture>

### Incidents that tell the whole story

When a limit is crossed, an incident opens on the sensor's page, with its graph, its thresholds, its timeline and its configuration on one page, and you are notified by email, webhook, Slack, Teams or Discord.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/screens/incident-dark.png">
  <img alt="The page of the /var/lib/postgresql disk of db-02, with its open incident: disk used at 96%, critical and still above the 95% threshold, with the Acknowledge and Logs buttons, the last value, peak, opening time and duration, the disk's history with its warning and critical thresholds, and the timeline. Beside it, the chat with the AI: its command to delete old PostgreSQL logs waits, with Approve and Reject, above the box to write to it." src="docs/images/screens/incident.png" width="100%">
</picture>

### An AI that proposes, a person who decides

The AI diagnoses the alert and proposes commands. Rules, not the AI, decide how risky each one is. Read-only commands, and clearing the package cache or vacuuming the journal, run at once; anything else waits for a person to approve it, unless a site lets low-impact commands run on their own. You can also write to the AI on the incident, on the sensor's page: it answers with its next step, under the same rules. Every step goes to an audit log.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/screens/ai-diagnosis-dark.png">
  <img alt="The page of the / disk of web-03 with its open incident, at 91%, above a warning threshold lowered since it opened. Beside it, the chat with the AI: after its read-only checks and a cleanup it made on its own, it offers three ways forward, each with a button (Analyse, Fix, Plan), then Run AI again, and the box to write to it with what it changes without a person." src="docs/images/screens/ai-diagnosis.png" width="100%">
</picture>

### Dashboards for the team and the wall screen

Build your own, and show them on a TV with a display link that needs no sign-in.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/screens/dashboard-dark.png">
  <img alt="The Operations overview dashboard: its five open alerts, the average CPU, the CPU of the web servers and the fullest disks." src="docs/images/screens/dashboard.png" width="100%">
</picture>

### Updates in waves, during your hours

MonitorFlow keeps copies of the Debian, Ubuntu, Rocky Linux and AlmaLinux package repositories, and updates servers batch by batch. A campaign stops by itself if too many fail.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/screens/campaign-dark.png">
  <img alt="The Security updates campaign, running on the Datacenter site every day from 00:00 to 23:59: 7 of 21 servers updated, 3 in progress, 1 set aside and 11 waiting, with when each batch started and the 7 servers that succeeded." src="docs/images/screens/campaign.png" width="100%">
</picture>

### Uptime you can show

90 days of uptime per server, and availability reports for each customer as PDF or CSV.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/screens/uptime-dark.png">
  <img alt="The uptime on the Reports page: one bar per day over the last 90 days for each server, its uptime over 24 hours, 7, 30 and 90 days, and this month's uptime, outages and down time." src="docs/images/screens/uptime.png" width="100%">
</picture>

## How it works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/architecture-dark.png">
  <img alt="MonitorFlow architecture: agents on your Linux and Windows servers, and a relay at a remote site, connect out to the central server. The central server runs the web interface, the MonitorFlow server, PostgreSQL, VictoriaMetrics, VictoriaLogs and the updater, and reaches out to an AI provider, package repositories and notification channels." src="docs/images/architecture.png">
</picture>

- **An agent runs on each server.** It measures CPU, memory, disks, services, ports and logs, and sends them to the central server.
- **Agents only connect out.** The agent never listens on a port, not even for the remote terminal or desktop: nothing to open in your servers' firewall. Its connection is encrypted and both sides prove who they are with certificates (this is called mutual TLS, or mTLS); only package downloads are plain HTTP, as every package is signed.
- **A relay is optional.** At a remote site, one relay passes on the traffic of the servers behind it, and keeps their data while the link is down.
- **The central server does the rest.** It stores metrics and logs, opens an alert when a limit is crossed, and notifies you by email, webhook, Slack, Teams or Discord.
- **It keeps servers up to date.** It keeps copies of the Debian, Ubuntu, Rocky Linux and AlmaLinux package repositories, and updates Linux and Windows servers batch by batch, during the hours you choose.
- **An AI can propose fixes; rules decide which wait for a person.** When an alert opens, an AI can diagnose it and suggest commands: Anthropic, OpenAI or any compatible API, your own Claude subscription, or a local model so nothing leaves your network. Read-only commands and two cleanups, clearing the package cache and vacuuming the journal, run at once, and low-impact commands too where a site allows it; anything else waits for a person to approve it. Everything is written to an audit log.

## Get started in 5 minutes

### 1. Check the requirements

- A Linux machine for the central server, x86_64 or ARM64, with OpenSSL 3 (Debian 12, Ubuntu 22.04, RHEL 9 and later have it): 2 vCPU and 4 GB of RAM watch up to about 8,000 servers (measured in the [load test](docs/load-test.md), 10 sensors each); add memory first beyond that. Docker is installed for you if it is missing.
- Ports your browsers and servers can reach on it: **443** and **80** (web interface), **7443** and **7445** (agents and relays), **7480** (packages and agent updates, if you use them), and UDP **2055**, **6343** and **4739** only for devices that send it their traffic flows. It reaches out too, for example to GitHub for updates. [Network flows](docs/network-flows.md) lists every flow.
- Servers to watch: any Linux with systemd (x86_64 or ARM64), or Windows (x64). Package updates on Linux need the Debian or RHEL family (apt or dnf); other distributions are monitored only.

### 2. Install the central server

On the central machine, run:

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

It asks for the public name: the name browsers and agents will use to reach this machine, like `monitor.example.com` or an IPv4 address. Press Enter to accept the one it suggests. It then sets everything up, offers to sign in to a Claude subscription for the AI (press Enter to skip it; see [the guide](docs/guides/use-your-claude-subscription.md)), and prints the address of the web interface and a one-time link. Nothing to clone, build or edit.

### 3. Create the administrator

Open the one-time link in your browser, the whole address with the part after `#`, and choose the administrator's name and password. The link works once, for 24 hours.

### 4. Trust the certificate (IP address or internal name only)

If you used a public name, like `monitor.example.com`, that points to this machine on the internet, you get a free certificate and can skip this step. Ports 80 and 443 must be open to the internet for that: if they are not, the installer says so and uses the server's own certificate until you open them and run it again.

With an IP address or an internal name, like `monitor.lan`, the server signs its own certificate, so your browser warns you at first. To fix that, open `http://<name>/trust/` once on each computer and follow the steps for your system. That page arrives unencrypted: check that it shows the same fingerprint (a kind of checksum) the installer printed.

### 5. Add your servers

In the web interface, open **Settings › Add servers** (Settings is at the bottom of the sidebar), choose the site and click **Create install command**. The command is shown once, so copy it right away. It looks like this:

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install.sh \
  | sudo MF_AI_COMMANDS_FROM_WEB=1 MF_SERVER=monitor.example.com:7443 MF_TOKEN=mfe1.… sh
```

Paste it on each Linux server. The same command works for every server of the site, for 30 days unless you choose otherwise under **Change**. `MF_AI_COMMANDS_FROM_WEB=1` lets an administrator turn AI commands on later from the server's page; nothing runs until someone does, and **Command options** can leave it out. For Windows, choose Windows on the same page and run the lines it shows in PowerShell as administrator.

### 6. Watch them arrive

Within seconds, each server appears in the fleet under its own name, online, with its first graphs. That's it.

## Next steps

Most of these are pages under **Settings**, at the bottom of the sidebar:

- **Notifications**: get an email, a webhook call, or a Slack, Teams or Discord message when an alert opens, a command waits for approval, or an update or a backup fails.
- **Alerts**: open a server and use its **Sensors** tab to change limits or add checks.
- **Package repositories**, under Updates in the sidebar: add Docker, GitLab and other vendors' repositories in a few clicks, or your own. See [Adding a package repository](docs/guides/add-a-package-repository.md).
- **Linux mirrors** and **Campaigns**, under Updates in the sidebar: copy the Debian, Ubuntu, Rocky Linux and AlmaLinux repositories to the central server, and update servers batch by batch. See [Installing the agent](docs/deploy-agent.md#pointing-a-server-at-the-mirrors).
- **AI**: choose a provider (Anthropic, OpenAI or a compatible API, your Claude subscription, or a local model) so the AI can diagnose alerts and propose fixes you approve. See [Use your Claude subscription](docs/guides/use-your-claude-subscription.md).
- **Backups**: one backup a day, the last 7 kept, and **Back up now**. See [Data and backups](docs/deploy-server.md#data-and-backups).
- **Dashboards**: build your own, and show them on a wall screen or TV with a display link that needs no sign-in.
- **API keys** and **Integrations**: drive everything the web interface does through the [public API](docs/api/openapi.json), which you can try from Swagger UI at `/api/v1/swagger/` on your server, and send incidents and updates to other tools with signed webhooks. See [Integrations](docs/integrations.md).
- **Plugins**: add checks and notification channels without changing MonitorFlow. See [Write a plugin](docs/plugins.md).
- **Server update**: when a new release is out, a banner says so. Follow its **Review and update** link, click **Update to …** and confirm. A backup is taken first, and it rolls back on its own if something fails. See [Updating](docs/deploy-server.md#updating).
- **Users and roles**: add your colleagues as viewers, operators, approvers or administrators. **Sign-in** lets them use OpenID Connect or an LDAP directory. See [Sign in with your identity provider](docs/guides/sign-in-with-your-identity-provider.md).
- **Move from another tool**: bring your servers, checks, thresholds and notification channels from Zabbix, Prometheus or PRTG. See [Move from Zabbix or Prometheus](docs/guides/move-from-another-tool.md) and [Move from PRTG](docs/guides/move-from-prtg.md).
- **Guides**: step by step, how to watch databases, web servers, Windows services, network devices and more. See [the guides](docs/guides/README.md).

The full guides are [Installing the server](docs/deploy-server.md), [Installing the agent](docs/deploy-agent.md) and [Installing a relay](docs/deploy-relay.md).

<details>
<summary><strong>Troubleshooting</strong></summary>

**The installer stops with "Docker could not be installed".** It prints the last lines of Docker's own installer above. If they show `E: dpkg was interrupted`, the machine's package manager was stopped halfway, often by an automatic update. Repair it, then run the installer again:

```sh
sudo dpkg --configure -a
```

On a distribution Docker's script does not cover, install Docker Engine 23 or later and its compose plugin with your package manager, then run the installer again.

**The installer says "port … is already in use".** Another program uses that port. `sudo ss -ltnp` shows which one. Stop it, or follow the installer's message to use another port, then run the installer again.

**The setup page says "This address has no setup link", or the link has expired or was lost.** The link is the whole address the installer printed, with the part after `#`. To print a new one, run this on the central server, or run the server installer again (it keeps your settings and data):

```sh
sudo docker compose -f /opt/monitorflow/deploy/docker-compose.yml exec server monitorflow-server setup-link
```

Without a browser, the same command line creates the administrator, and asks for the password twice: `sudo docker compose -f /opt/monitorflow/deploy/docker-compose.yml exec server monitorflow-server user add --username admin --role admin`. Then sign in at `https://<name>/login/`. Release 0.16.1 lost the link's code in a browser that is not in English; 0.16.2 fixes it. On 0.16.1, open the link in an English browser, or use this command.

**The browser says the connection is not private.** You used an IP address or an internal name. Do step 4: open `http://<name>/trust/` on that computer.

**A server does not appear in the fleet.** The agent installer prints the reason and the end of the agent's log. Most often the server cannot reach port 7443 of the central server (or of its relay) and port 7445 of the central server, or the command was revoked or has expired. Fix it, create a new command under **Settings › Add servers** if needed, and run it again. `journalctl -u monitorflow-agent` shows the agent's log. If the command was created with approval, the server waits under **Waiting for approval** on that page until you approve it.

</details>

<details>
<summary><strong>Uninstall</strong></summary>

**Central server** (asks whether to delete the data; Docker stays installed):

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh -s -- --uninstall
```

**Agent on Linux**: on the server's page, choose **Remove**. It stops the server from connecting and shows the exact command, which removes the agent with its configuration and identity:

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install.sh | sudo MF_UNINSTALL=1 MF_PURGE=1 sh
```

**Agent on Windows**: choose **Remove** on the server's page, and run the command it shows in PowerShell as administrator.

</details>

## For MSPs and remote sites

- **Customers** keep their servers, sites and notifications apart, and a user's role can cover everything, one customer or one site. A single company never sees them: they appear once you add a second customer under **Settings › Sites**, and a customer's own users see only their servers.
- **Sites** group the servers of one place. Each site has its own install command.
- **Relays** serve a site whose servers cannot reach the central server directly. The relay connects out to the central server, the site's servers connect to the relay, and it can keep a local copy of the packages. Add one under **Settings › Relays**. See [Installing a relay](docs/deploy-relay.md).

## Contributing

MonitorFlow is written in Rust, with a Next.js web interface. To build it, you need `rustup`, `protoc`, Docker, and Node 26 (`web/.nvmrc`) for the web interface.

```sh
docker compose -f deploy/docker-compose.dev.yml up -d
cp .env.example .env
set -a && . ./.env && set +a    # DATABASE_URL turns on the PostgreSQL tests
cargo build --workspace
scripts/check.sh
```

Start with [Architecture](docs/architecture.md), the [product](docs/product.md) and the [roadmap](docs/roadmap.md). [CONTRIBUTING.md](CONTRIBUTING.md) explains how to build, test and work on the web interface. Everyone who takes part follows the [code of conduct](CODE_OF_CONDUCT.md).

## Security

To report a vulnerability, see `SECURITY.md`. Please do not open a public issue.

## Licence

AGPL-3.0-or-later. See `LICENSE`. Contributions require signing the CLA (see `CONTRIBUTING.md`).

Everything is free except the Enterprise edition: running more than one central server for high availability, whose code in `ee/` is public under `ee/LICENSE` and needs a subscription in production (ADR-0100). To get one, open an issue titled "Enterprise subscription".
