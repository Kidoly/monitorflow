# Network flows

Every connection MonitorFlow makes or takes, for your network team: who opens it, to where, on which port, what for, whether you need it, and the setting that changes the port.

In short: browsers, agents and relays connect to the central server, never the other way round. Agents never listen on a port, so the servers you watch need nothing open. The central server and relays reach out for updates, and for what you turn on: notifications, AI, sign-in with your identity provider, checks of devices.

Settings in capitals, like `HTTPS_PORT`, are lines of `/opt/monitorflow/deploy/.env` on the central server: add or edit the line, then run the server installer again. `MF_…` variables are those of the install commands. Lowercase ones are keys of `relay.toml`, `agent.toml` or `server.toml`. Pages of the web interface are under **Settings**.

## Ports to open on the central server

| Port | Protocol | From | What for | Needed | Setting |
| --- | --- | --- | --- | --- | --- |
| 443 | TCP | Browsers, phones and wall screens; scripts using the API; servers and relays that install from "This server" | The web interface and the API (HTTPS); agent and relay install files when the install source is "This server" | Required | `HTTPS_PORT` |
| 80 | TCP | Browsers; Let's Encrypt | The ACME challenge, the `/trust/` page and the public CA certificate; everything else is sent to HTTPS | Required for a public certificate; otherwise only for the `/trust/` page | `HTTP_PORT` |
| 7443 | TCP | Agents and relays that connect to it directly | Their connection: data, commands, remote terminals, desktops and files, certificate renewals (gRPC, mutual TLS) | Required | `GRPC_PORT` |
| 7445 | TCP | Every new agent and relay, those behind a relay included | First connection only, with the install command's token (TLS) | Required | `ENROLL_PORT` |
| 7480 | TCP | Agents, and relays that keep a copy of the mirrors | Linux mirrors, agent and relay updates from the server's copy, Windows software of the software catalogue (plain HTTP: every file is signed or checked by its digest) | Optional: Linux mirrors, updates from the server's copy, software catalogue on Windows | `MIRROR_PORT` |
| 2055 | UDP | Routers, firewalls and switches | Traffic flows, at NetFlow's usual port | Optional: traffic flows sent to the central server | `NETFLOW_PORT` |
| 6343 | UDP | The same | Traffic flows, at sFlow's usual port | Optional: the same | `SFLOW_PORT` |
| 4739 | UDP | The same | Traffic flows, at IPFIX's usual port | Optional: the same | `IPFIX_PORT` |

Open each port only to those who need it: 7443, 7445 and 7480 to the networks of your servers and relays, the UDP ports to the devices that send flows. Each of the three UDP ports takes NetFlow, sFlow and IPFIX alike. The flow listeners open only while some device is set to send its flows to the central server, and take datagrams from those devices' addresses only.

With a public certificate, Let's Encrypt must reach port 80 or 443 of the machine from the internet, whatever `HTTP_PORT` and `HTTPS_PORT` say: it never tries other ports.

Each setting changes the port published on the machine. `GRPC_PORT` and `ENROLL_PORT` also go into new install commands. `MIRROR_PORT` changes the default package address, `http://<name>:7480`; **Settings › General › Package address** (or `MIRROR_PUBLIC_URL`) sets another one, for example behind a NAT.

### Never expose these

| Port | What | Where it listens |
| --- | --- | --- |
| 7444, TCP | The API listener, plain HTTP | Docker's `front` network, reached only by the web service, which adds TLS. Not published |
| 5432, TCP | PostgreSQL | Docker's internal `storage` network, which has no route out. Not published |
| 8428, TCP | VictoriaMetrics | The same |
| 9428, TCP | VictoriaLogs | The same |

The only exception is a first central server that shares its database with others ([Several central servers](#several-central-servers)). The updater and the mirror tools have no listener.

MonitorFlow does not receive syslog or SNMP traps: nothing listens on UDP 514 or 162.

## What the central server reaches

| To | Port | Protocol | What for | Needed | Setting |
| --- | --- | --- | --- | --- | --- |
| Your DNS servers | 53 | UDP and TCP | Every name below, and the names of addresses a network scan finds | Required | The machine's resolver |
| Let's Encrypt, `acme-v02.api.letsencrypt.org` | 443 | TCP (HTTPS) | The public browser certificate, and its renewals | Only with a public certificate | `WEB_CERTIFICATE` (`acme` or `internal`, chosen by the installer) |
| GitHub, `github.com` and the download hosts it sends to (`*.githubusercontent.com`) | 443 | TCP (HTTPS) | The installer's files; the daily look for a new release; **Check for updates** and updates; agent releases for the server's copy | For the installer and updates, unless you give your own copy | `MF_DOWNLOAD_URL` (installer), `RELEASE_URL`, `AGENT_DOWNLOAD_URL` |
| GitHub's container registry, `ghcr.io` (and `pkg-containers.githubusercontent.com`) | 443 | TCP (HTTPS) | MonitorFlow's images, at install and at each update | Required to install and update, unless you load the images by hand ([Offline servers](deploy-server.md#offline-servers)) | None |
| Docker Hub (`registry-1.docker.io`, `auth.docker.io`, `production.cloudflare.docker.com`) | 443 | TCP (HTTPS) | The PostgreSQL, VictoriaMetrics and VictoriaLogs images, at install and when an update changes them | The same | None |
| Docker, `get.docker.com` and `download.docker.com` | 443 | TCP (HTTPS) | Installing Docker | Only when Docker is missing | None: install Docker yourself to avoid it |
| Distribution repositories | 443; 80 for Ubuntu | TCP (HTTPS; plain HTTP for Ubuntu) | **Linux mirrors**: `deb.debian.org` and `snapshot.debian.org` (Debian), `archive.ubuntu.com` on port 80 and `snapshot.ubuntu.com` (Ubuntu), `dl.rockylinux.org` (Rocky Linux), `repo.almalinux.org` and `vault.almalinux.org` (AlmaLinux) | Optional: Linux mirrors | None: the catalogue sets them |
| AI provider: `api.anthropic.com` (Anthropic) or `api.openai.com` (OpenAI) | 443 | TCP (HTTPS) | AI diagnoses and proposed fixes | Optional: AI | **Settings › AI** |
| Another or a local model | The address you give, like `http://ollama.lan:11434/v1` | TCP (HTTP or HTTPS) | The same | Optional: AI | **Settings › AI** |
| Claude subscription: `claude.ai` and `downloads.claude.ai` to install and update Claude Code; `api.anthropic.com` and Anthropic's sign-in addresses while it runs | 443 | TCP (HTTPS) | The same, through Claude Code signed in to your Claude plan | Optional: AI with a Claude subscription | **Settings › AI** |
| Your mail server | 587 by default, 465, or the port you give | TCP (SMTP) | Email notifications. On 465, TLS from the start; on other ports STARTTLS, required when the channel has a password | Optional: email channels | The channel's port, under **Settings › Notifications** |
| Slack, `hooks.slack.com` (`hooks.slack-gov.com`) | 443 | TCP (HTTPS) | Slack channels | Optional | None |
| Microsoft Teams workflows: `*.api.powerplatform.com`, `*.logic.azure.com`, and their government and China clouds | 443 | TCP (HTTPS) | Teams channels | Optional | None |
| Discord, `discord.com` (`discordapp.com`) | 443 | TCP (HTTPS) | Discord channels | Optional | None |
| Phone push services: `web.push.apple.com` and its subdomains, `fcm.googleapis.com`, `updates.push.services.mozilla.com`, `*.notify.windows.com` | 443 | TCP (HTTPS) | Notifications on phones ([How to get MonitorFlow alerts on your phone](guides/alerts-on-your-phone.md)) | Optional | None |
| The URL of a webhook channel or of an integration | Its port | TCP (HTTP or HTTPS) | Webhook notifications; signed events for other tools (**Settings › Integrations**) | Optional | The URL |
| The hosts a notification plugin lists | 443, or the port it lists | TCP (HTTPS) | Plugin channels, to public addresses only | Optional | The plugin's manifest |
| Your HaloPSA | 443, or the port of its address | TCP (HTTPS or HTTP) | Tickets and assets ([HaloPSA](halopsa.md)) | Optional | Its address, under **Settings › Integrations** |
| Your Wazuh server, and its indexer | 55000 and 9200, or the ports of their addresses | TCP (HTTPS) | Agents, vulnerabilities and alerts, read only ([Wazuh](guides/wazuh.md)) | Optional | Their addresses, under **Settings › Integrations** |
| Your OpenID Connect provider | 443, or the port of its address | TCP (HTTPS) | Sign-in with your identity provider | Optional | **Settings › Sign-in** |
| Your LDAP directory | 636 (`ldaps://`), or 389 with StartTLS | TCP | Sign-in with a directory; plain LDAP is refused | Optional | The directory's address, under **Settings › Sign-in** |
| The API of Zabbix, PRTG or Prometheus | Its port | TCP (HTTP or HTTPS) | **Settings › Move from another tool**, while an import reads it | Optional | The address you give |
| Proxmox VE clusters | 8006 | TCP (HTTPS) | Snapshots of a VM before a risky AI command | Optional | `url` of `[[proxmox.clusters]]` in `server.toml` |
| Devices and servers checked from the central server | See [Checks from the central server or a relay](#checks-from-the-central-server-or-a-relay) | | | Optional | |

Not needed: a license server (an Enterprise license is checked on the machine), and any connection to agents or relays: everything MonitorFlow does on a server goes through its agent's own connection.

The central server has no setting for an outbound proxy: allow these flows directly. Channels, integrations and imports that someone other than a global administrator sets up reach public addresses only.

### Checks from the central server or a relay

Devices (switches, printers, UPSs), cloud accounts, and services that you choose to check "from the central server" or from a relay are reached from there. The relay reaches the devices of its own site.

| Check | Port | Protocol | Setting |
| --- | --- | --- | --- |
| Ping | None | ICMP echo | None |
| A port answers | The port you give | TCP or UDP | The check's port |
| A website answers | 443 or 80, or the port in the URL | TCP (HTTPS or HTTP) | The URL |
| SNMP: checks, Browse, Test, neighbours | 161 | UDP | The device's SNMP port |
| VMware vSphere (vCenter or ESXi) | 443 | TCP (HTTPS) | The check's port |
| PostgreSQL, MySQL and MariaDB, SQL Server, Redis | 5432, 3306, 1433, 6379 | TCP | The check's port |
| SQL Server named instance, without a port | 1434 | UDP (SQL Server Browser), then the instance's TCP port | The check's port |
| Java, through Jolokia | 8778 | TCP (HTTP or HTTPS) | The check's port |
| Kubernetes | 6443 | TCP (HTTPS) | The check's port |
| Cloud accounts, central server only | 443 | TCP (HTTPS): AWS `ec2.<region>.amazonaws.com` and `monitoring.<region>.amazonaws.com`; Azure `login.microsoftonline.com` and `management.azure.com`; Google Cloud `oauth2.googleapis.com`, `compute.googleapis.com` and `monitoring.googleapis.com` | None |
| Network scan | ICMP echo; TCP 22, 23, 80, 135, 139, 443, 445, 3389, 5985, 8080 and 8443, or the ports you give (32 at most); UDP 161 for each set of SNMP credentials; DNS for names | ICMP, TCP, UDP | The scan's ports; 50 tries a second by default, 200 at most |

A network scan looks like a port scan to an intrusion detection system: tell your security team before the first one.

## Relays

A relay connects out to the central server, and takes the connections of its site's agents.

### Ports to open on a relay

| Port | Protocol | From | What for | Needed | Setting in `relay.toml` |
| --- | --- | --- | --- | --- | --- |
| 7443 | TCP | Agents of the site, and relays behind this one | Their connection (gRPC, mutual TLS) | Required | `listen_addr` |
| 7480 | TCP | Agents of the site, and relays behind this one | The relay's copy of the mirrors, agent releases and Windows software files (plain HTTP, signed or checked files) | Only when the relay serves mirrors (`[mirror] enabled`, `MF_MIRROR=1`) | `mirror_listen_addr`; agents reach it at `mirror.public_url` |
| 2055, 6343, 4739 | UDP | Devices of the site | Traffic flows, open only while some device sends its flows to this relay | Optional: traffic flows | `[flows]` `netflow_port`, `sflow_port`, `ipfix_port` (0 turns one off), `listen` |

A relay does not take first connections: nothing listens on 7445.

### What a relay reaches

| To | Port | Protocol | What for | Needed | Setting in `relay.toml` |
| --- | --- | --- | --- | --- | --- |
| The central server, or the parent relay | 7443 | TCP | Its connection, and its agents' traffic | Required | `upstream_url` (`MF_SERVER`) |
| The central server | 7445 | TCP | Its first connection only | Required once | `enroll_url` (`MF_ENROLL`); by default port 7445 of the host of `upstream_url`, so set it behind a parent relay |
| The central server, or the parent relay | 7480 | TCP (plain HTTP) | Copying the mirrors, agent releases and software files | Only when the relay serves mirrors | `mirror.upstream_url`; by default port 7480 of the host of `upstream_url` |
| The central server | 7480 | TCP (plain HTTP) | Its own updates from the server's copy | Optional: otherwise from GitHub or your own copy | **Settings › General › Package address** |
| GitHub, the central server on 443, or your own copy | 443 | TCP (HTTPS) | Install, and updates when the server's copy does not have the release | Required to install | The install source, under **Settings › Add servers** |
| Devices and servers of its site | See [Checks from the central server or a relay](#checks-from-the-central-server-or-a-relay) | | Checks and network scans "from" this relay | Optional | |
| Your DNS servers | 53 | UDP and TCP | Names | Required | The machine's resolver |

## Agents

An agent never listens on a port. Its server needs no inbound rule, not even for the remote terminal, the remote desktop or files, which go through the agent's own connection. On Windows, for a remote desktop, the agent reaches the server's own Remote Desktop service on `127.0.0.1:3389`, so the Remote Desktop firewall rule can stay closed.

| To | Port | Protocol | What for | Needed | Setting |
| --- | --- | --- | --- | --- | --- |
| The central server, or its relay | 7443 | TCP | Its connection (gRPC, mutual TLS): data, logs, commands, remote sessions, certificate renewals | Required | `MF_SERVER` (`upstream_url` in `agent.toml`; `UPSTREAM_URL` of the MSI) |
| The central server, even behind a relay | 7445 | TCP | First connection only, again after a reinstall with a new token | Required once | `MF_ENROLL` (`enroll_url`); by default port 7445 of the `MF_SERVER` machine |
| The relay if it serves mirrors, else the central server | 7480 | TCP (plain HTTP) | Packages from the Linux mirrors; agent updates from the server's copy; Windows software of the catalogue | Optional: Linux mirrors, updates from the server's copy, software catalogue | **Settings › General › Package address**; the relay's `mirror.public_url` |
| GitHub, the central server on 443, or your own copy | 443 | TCP (HTTPS) | Install, and agent updates when no copy closer has the release | Required to install | The install source, under **Settings › Add servers** |
| The server's own package sources | Their own | TCP | OS updates outside the mirrors, and major upgrades; on Windows, Windows Update or WSUS and winget's sources | For updates | The server's own configuration |
| What its checks name | The check's port | TCP | Port checks, website checks, application checks (on `127.0.0.1` by default) and plugin checks | Optional | `port_targets` in `agent.toml` limits where they may connect ([Port targets](deploy-agent.md#port-targets)) |

Agents run no ping and no UDP check: those run from the central server or a relay.

## Several central servers

*Enterprise edition.* Added central servers share the first one's database and stores ([Adding a central server](deploy-server.md#adding-a-central-server)). They talk to each other only through PostgreSQL.

| Port | Protocol | From | To | What for | Setting |
| --- | --- | --- | --- | --- | --- |
| 5432 | TCP | Added central servers | The first central server | PostgreSQL, over TLS with a password | None; the address is `MF_SHARE_ADDRESS` |
| 8428 | TCP | Added central servers | The first central server | VictoriaMetrics, over TLS with a password | The same |
| 9428 | TCP | Added central servers | The first central server | VictoriaLogs, over TLS with a password | The same |

- Open these three ports to the added central servers only, on a firewall in front of the first central server or in Docker's `DOCKER-USER` chain ([Firewalls on the machines](#firewalls-on-the-machines)).
- Every central server takes 443, 80, 7443 and 7445, as above: the public name has one address per central server, and agents, relays and browsers try each.
- Only the first central server publishes 7480 and the UDP flow ports. Send traffic flows to a relay rather than to the central server: the central server's own flow listeners and checks run on whichever central server leads at the time.
- Every central server needs the outbound flows above, as any of them may send notifications, call the AI, look for a new release or run the central server's checks. Only the first one copies the mirrors and pulls the database images from Docker Hub.
- Copy the join file to the new machine yourself, over SSH: MonitorFlow does not move it.

## Firewalls on the machines

No installer changes a firewall: `install-server.sh`, `install.sh` and the Windows MSI add no ufw, firewalld, iptables or Windows Firewall rule. Open the ports above yourself.

On the central server, Docker publishes the ports with rules of its own, which come before ufw's: closing a published port in ufw does not close it. Filter these ports on a firewall in front of the machine, or in Docker's `DOCKER-USER` chain.

Agents, relays and the central server talk over mutual TLS, with certificates both ways, except in two places: the first connection on 7445, where the central server proves itself with TLS and the newcomer with its token, and port 7480, plain HTTP that carries only signed or checked files. The other plain listeners are port 80, which serves only the ACME challenge, the trust page and redirects, and the UDP flow ports, as devices cannot send flows over TLS.
