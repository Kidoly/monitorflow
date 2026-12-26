---
title: "How to move from Zabbix or Prometheus to MonitorFlow"
description: "Import your hosts, checks, thresholds, maintenance windows and notification channels from Zabbix or Prometheus, preview what moves, then install the agent."
slug: move-from-another-tool
lang: en
translation: venir-d-un-autre-outil
---

# How to move from Zabbix or Prometheus to MonitorFlow

Switching monitoring tools usually means typing everything again: hundreds of hosts, their checks, the thresholds someone tuned over the years, maintenance windows and who gets told. MonitorFlow reads your current tool's configuration instead, shows you what it can do the same way, what it does differently and what it cannot do, and creates nothing until you confirm. Your servers then only need the MonitorFlow agent, and the old tool can keep running until you switch it off.

## What gets moved

| In your current tool | In MonitorFlow |
| --- | --- |
| Hosts, targets | Servers waiting for their agent, with their name, addresses and system. A host with no agent, only pinged or polled over SNMP, becomes a device, checked from a relay of the site or the central server |
| Items, scrape jobs, probes | Checks: services, TCP and UDP ports, pings, log patterns, websites, SNMP, databases, Docker, Java, Kubernetes, Veeam and VMware; CPU, memory, disks and network traffic are measured on every server already |
| Triggers, alerting rules | Alerts with warning and critical levels, how long a problem must last, and the recovery margin |
| Trigger dependencies | Dependencies: what is behind what |
| Maintenances, silences, mute time intervals | Silences for one-time periods, maintenance windows for recurring ones |
| Network discovery rules | Network scans of the site |
| Services and SLAs | Business services, with the SLA's target |
| Host groups and templates, labels of targets | Tags, put by hand on the servers: Zabbix host groups and templates by their name, Prometheus labels as `name:value`, like `env:prod` |
| Media types and user media, receivers | Email, webhook, Slack, Teams and Discord notification channels |

Every line of the preview is in one of three lists:

- **Same in MonitorFlow**: it maps exactly.
- **Approximated**: MonitorFlow does something close, and the line says how it differs. A web scenario of several steps becomes a website check of its first page, for example, and a DNS item a check that the DNS server answers, without comparing the record.
- **Cannot be moved**: the line says why, with the expression or key it came from, so you can decide what to do about it.

## Import from Zabbix

You need a Zabbix administrator account. Zabbix 5.0 and later are supported (exports of 5.0 to 7.4).

**From its API** (recommended: it includes maintenances, services and who gets notified):

1. In Zabbix, go to **Users › API tokens** and create a token for a Super admin user.
2. In MonitorFlow, go to **Settings › Move from another tool**. Under **Which tool?** choose **Zabbix**, and under **Your configuration** choose **API**.
3. Type the **Address** of the Zabbix web interface (such as `https://zabbix.example.com`) and the **API token**, then **Read and preview**.

MonitorFlow only reads from Zabbix and does not keep the token.

**From export files**: in Zabbix, select your hosts under **Data collection › Hosts** and choose **Export** (YAML, XML or JSON). Export the templates they use and your media types the same way, then upload all the files at once. Exports carry no maintenances, services or user media, so silences, maintenance windows, business services and the recipients of email channels come only through the API.

The line under the form says which site the servers go to and in which time zone the times of maintenances are read, as Zabbix does not say its own: choose **Change** to pick others.

What maps how:

- CPU, memory, file system and disk activity items are measured by every MonitorFlow server already. Their triggers become alerts with the same levels, macros resolved per host.
- `net.tcp.service` and `net.tcp.port` become TCP port checks; `systemd.unit.*` and Windows `service.*` become service checks; `log[]` and `logrt[]` become log checks.
- Web scenarios, HTTP agent items, `web.page.*` and `web.certificate.get` become website checks: the first step's URL, required status codes and string, redirects, headers and user name. Triggers on `web.test.fail`, `web.test.rspcode` and on those items are their alert, triggers on `web.test.time` and on a certificate's expiry thresholds on the check. Later steps, variables, a POST and a required string that is a regular expression are noted. Passwords are not imported: set them in the check afterwards. `proc.num` becomes a check of the systemd service of that name.
- Agent availability triggers and `agent.ping` are MonitorFlow's offline alert, which every server has.
- `icmpping` items become ping checks, `net.udp.service[ntp]` a check that the NTP server answers, and `net.dns` a check that the DNS server answers, run from a relay of the site or the central server.
- SNMP items of the common MIBs (interfaces, host resources, UPS, temperature sensors, printer supplies) become the SNMP checks of the device, other OIDs a custom SNMP check. SNMP credentials are not moved: set them on the device's page. `net.if.*` items are measured on every server already.
- A host linked to the "VMware" or "VMware FQDN" template becomes a vCenter device, at the address of `{$VMWARE.URL}`; enter the password on the device's page. The hypervisors and guests Zabbix discovered through it are listed on the vCenter's page, not added again.
- A host linked to a PostgreSQL, MySQL, MariaDB, Redis or Docker template of the Zabbix agent or agent 2 gets MonitorFlow's ready-made check of that kind, with its default alerts, connecting where the template's macros say; the template's items and triggers are not listed again. Passwords are not imported: enter them on the check. ODBC templates cannot be moved, but for "MSSQL by ODBC", which becomes the SQL Server check at `{$MSSQL.PORT}`, as "MSSQL by Zabbix agent 2" does at `{$MSSQL.URI}`.
- A host linked to a JMX template ("Generic Java JMX", "Apache Tomcat by JMX", "Apache Kafka by JMX") gets MonitorFlow's Java check instead, with its default alerts. It reads the JVM through the Jolokia agent at its port 8778, not through Zabbix's Java gateway: add Jolokia to the JVM as [How to monitor a Java application](monitor-java-jmx.md) shows.
- A host linked to the "Kubernetes cluster state by HTTP" or "Kubernetes nodes by HTTP" template, or their siblings, gets one Kubernetes check of the cluster at the address of `{$KUBE.API.URL}`, run from the central server or a relay. The token is a secret macro, never exported: enter it and the cluster's CA on the check.
- A host linked to the "Veeam Backup and Replication by HTTP" template gets the Veeam Backup & Replication check, at the address and port of `{$VEEAM.API.URL}` (the host itself when it says `localhost`) with the account of `{$VEEAM.USER}`, and its default alerts. One linked to "Veeam Backup Enterprise Manager by HTTP" gets the same check, at the address of `{$VEEAM.MANAGER.API.URL}` and the backup server's port 9419: that template read Enterprise Manager's totals, the check reads each job of the backup server. The password is a secret macro, never exported: enter it on the check, and, for Enterprise Manager's template, the user name of an account with the Veeam Backup Viewer role, as [How to monitor Veeam Backup & Replication](monitor-veeam-backup-replication.md) shows.
- Trigger dependencies become dependencies of the checks the triggers became.
- One-time maintenance periods become silences, daily, weekly and monthly ones maintenance windows, of the hosts and host groups they cover; with tags, of the checks made from the triggers with those tags.
- Network discovery rules become network scans of the site, with their ranges, TCP ports, SNMP credentials and the nearest schedule (every hour, day or week). Discovery actions are not moved: MonitorFlow proposes what a scan finds, and you add it.
- Services and SLAs (through the API) become business services, with the checks their tags select as members and the SLA's target.
- `system.run`, UserParameters, IPMI items and JMX items outside the JMX templates cannot be moved.

## Import from Prometheus

**From its API**: choose **Prometheus**, then **API**, and type the Prometheus **Address** (such as `http://prometheus.example.com:9090`) and, optionally, the **Alertmanager address** and an **API token** if Prometheus asks for one. With a live Prometheus, MonitorFlow sees the targets your file service discovery resolved and the real host names node exporter reports. Alertmanager's API hides secrets, so webhook and chat receivers come from files instead.

**From files**: upload `prometheus.yml`, the rule files, the file service discovery files, `alertmanager.yml`, and the blackbox exporter's `blackbox.yml` and snmp_exporter's `snmp.yml` if you use them, together.

What maps how:

- Node exporter targets become servers. A blackbox exporter's TCP probes become port checks and its HTTP probes website checks with the module's status codes, method, headers, redirects and body conditions (plain text; a real regular expression is noted), on the server that runs the exporter. TCP probes with `tls: true` become website checks of the certificate. ICMP probes become ping checks and DNS probes a check that the DNS server answers, of the address probed, which becomes a device when no node exporter runs there. snmp_exporter targets become devices with SNMP checks, and the modules of `snmp.yml` custom SNMP checks. Rules on `probe_success` and `probe_http_status_code` are their alert, rules on `probe_duration_seconds` and `probe_ssl_earliest_cert_expiry - time()` thresholds on the check.
- The usual node rules (target down, CPU, load, memory, file system space, disk latency, systemd units) become alerts with their levels and `for:` durations, and `probe_success == 0` the alert of each probe. Functions over a time range of these measures (`avg_over_time`, `min_over_time`, `max_over_time`, `delta`, `deriv`, `predict_linear`), comparisons with `offset` and `absent` become alerts of the same kind, approximated where MonitorFlow computes them differently.
- Other exporters become a check that their port answers, on the server that runs them: MonitorFlow does not read their metrics.
- postgres_exporter (port 9187), mysqld_exporter (9104) and redis_exporter (9121) targets become the PostgreSQL, MySQL or Redis check of the exporter's server, at the database's default port, a job named after SQL Server (`mssql`, `sqlserver`) the SQL Server check of its server, and a `cadvisor` job the Docker check of its server, each with its default alerts. The exporter's other metrics are not moved; enter the database password on the check.
- A job whose name contains `jmx` (the JMX exporter) becomes the Java check of its server, reading Jolokia at port 8778 on the exporter's machine, with its default alerts. Add Jolokia to the JVM; the exporter's other metrics are not moved.
- A job scraping a Kubernetes API server (`kubernetes-apiservers`, `apiserver`, or targets on port 6443) becomes the Kubernetes check of that address, with its default alerts; enter the token and the cluster's CA on the check.
- Any other expression is listed as cannot be moved, with the expression.
- Receivers become channels: email, webhook, Slack, Microsoft Teams and Discord. Alertmanager routes are not moved: in MonitorFlow, a channel covers everything or one site.
- Active silences become silences of the servers their matchers select, and Alertmanager's mute time intervals maintenance windows.

## Preview, confirm, undo

1. Read the three lists. Untick anything you do not want: what depends on it (the checks of a server you unticked) is left out too. Each group shows its first 50 lines: **Show 50 more** opens the next ones, the search finds a line by server, check or name in the source, and the box beside a group's title ticks or unticks all of it, or what the search found.
2. Choose **Create** (the button says how many items). Everything is created in one step and written to the audit log.
3. Importing the same configuration again creates nothing twice: lines MonitorFlow has already show **Already there**.
4. Changed your mind? Open the import under **Earlier imports** and choose **Undo this import…**. It removes what the import created. Servers whose agent has already arrived stay, with their checks and tags, and so does a tag something uses by then, like a rule or another server.

Everything here is also in the public API, under `/api/v1/imports`: list the sources, read files or connect, read the preview, confirm with the items to leave out, and undo.

## Install the agents

Imported servers show **Waiting for agent** in the fleet and raise no offline alerts. On a server's page, **Make an install command** gives a ready-to-paste command for that server. You can also use an install command of the site from **Settings › Add servers**: an agent that connects with the same host name, or the short form of it, takes over the imported server with all its checks and alerts.

Imported devices need no agent: their checks start from a relay of the site or the central server. Where the preview says so, set their SNMP credentials, or the password of a vCenter, on the device's page.

Keep the old tool running while the agents arrive. Both will notify you during that time; switch the old one off once every server reports to MonitorFlow.
