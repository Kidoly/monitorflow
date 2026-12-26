---
title: "How to monitor your servers with MonitorFlow"
description: "Step-by-step guides to monitor databases, web servers, Linux and Windows services, disks and logs with MonitorFlow, and get alerted."
slug: guides
lang: en
translation: guides
---

# How to monitor your servers with MonitorFlow

Each guide explains what can go wrong, what MonitorFlow checks, how to add the check, what the alert looks like and what to check first when it fires. They start from a server where the MonitorFlow agent is installed.

Guides are also available [in French](fr/README.md).

## Moving to MonitorFlow

- [How to move from Zabbix or Prometheus to MonitorFlow](move-from-another-tool.md): Import your hosts, checks, thresholds, maintenance windows and notification channels from Zabbix or Prometheus, preview what moves, then install the agent.
- [How to move from PRTG to MonitorFlow](move-from-prtg.md): Read your PRTG devices, sensors, limits, maintenance windows and notifications, preview what moves, and create the matching servers, checks, thresholds, silences and channels in one click.

## Servers

- [How to get alerted when a server goes down](server-down-alerts.md): Know within minutes when a Linux or Windows server stops reporting, without setting anything up, and get told by email or chat.
- [How to monitor CPU and memory usage on Linux and Windows servers](monitor-cpu-memory.md): Get alerted when a server's processors stay saturated or its memory runs out, with built-in thresholds you can change per server or site.
- [How to monitor disk space on Linux and Windows servers](monitor-disk-space.md): Get warned before a disk fills up and stops your services: per-disk alerts at 85% and 95% out of the box, plus slow-disk alerts.
- [How to monitor log files for errors on Linux and Windows](monitor-log-files.md): Get alerted when an error, a failed login or any pattern you choose appears in a log file, and read your servers' system logs in one place.
- [How to monitor anything with your own script (Bash or PowerShell)](monitor-with-your-own-script.md): Turn any shell or PowerShell script into a check with an alert: exit codes for OK, warning and critical, and name=value lines as metrics.
- [How to monitor switches, printers, UPSs and other network devices](monitor-network-devices.md): Watch what cannot run the agent: ping, TCP and UDP ports, and SNMP v1, v2c or v3 for interfaces, traffic, UPS battery, temperatures and printer supplies, checked from a relay of the site or the central server.
- [How to find what is on your network](scan-the-network.md): Scan a range of addresses from the central server or a relay, see which machines can take the agent and which devices to watch, and add them in one click. Scans can run every day and say what is new.
- [How to run scripts on your servers and automate fixes](run-scripts-and-automate-fixes.md): Keep shell and PowerShell scripts in MonitorFlow, run them on a server, a business service or a whole site, now or tonight, read each server's output, and run them by themselves when an incident opens.
- [How to draw a live map of your network](draw-network-maps.md): Get a map of a site or a customer drawn from your relays, dependencies and switches' LLDP and CDP neighbours, coloured by incidents, arranged by hand on your floor plan, and shown on a wall screen.
- [How to see which addresses and applications use your bandwidth (NetFlow, sFlow, IPFIX)](monitor-traffic-flows.md): Receive NetFlow, sFlow or IPFIX from your routers, firewalls and switches on a relay or the central server, see the largest addresses, applications and interfaces over time, and get alerted when one address uses too much.
- [How to know what each server is made of and what it runs](hardware-and-software-inventory.md): See the model, serial number, processors, memory, disks, network cards, BIOS, installed software, services, Windows features and licences of every server, find which servers have an old OpenSSL, follow changes over time and export them as CSV.
- [How to add a package repository: Docker, GitLab or your own](add-a-package-repository.md): Add a vendor's apt or dnf repository to MonitorFlow in a few clicks, or any other one from its address and signing key, and choose whether servers download from it directly or through the mirror.
- [How to keep packages out of updates](exclude-packages-from-updates.md): Leave a kernel, a database or an app at its version when MonitorFlow updates your Linux and Windows servers: exclusions per site, per server and per campaign, with nothing written on the servers.
- [How to install from Docker, GitLab or your own repository](add-package-repositories.md): Add an apt or dnf repository next to the distribution's on one Linux server or on a whole site, with its own signing key and an optional login, see where it is in place, and take it back out.
- [How to see your Wazuh agents, vulnerabilities and alerts in MonitorFlow](wazuh.md): Connect Wazuh with a read-only account: find the servers without a Wazuh agent, get alerted when an agent stops or a serious security alert arrives, and read each server's vulnerabilities next to its monitoring.
- [How to see which checks a server is missing](recommended-checks.md): Let the agent find the services, ports and network shares each server runs, add the checks they need in one click from the server's page, and choose how often agents look.

## Databases

- [How to monitor PostgreSQL](monitor-postgresql.md): Watch PostgreSQL's connections, long transactions, locks, cache and replication, and get alerted when it stops answering, with MonitorFlow's ready-made PostgreSQL check.
- [How to monitor MySQL and MariaDB](monitor-mysql-mariadb.md): Watch MySQL and MariaDB connections, slow queries, the InnoDB buffer pool and replication, and get alerted when the database stops answering, with MonitorFlow's ready-made check.
- [How to monitor Redis](monitor-redis.md): Watch Redis memory, evictions, clients, snapshots and replication, and get alerted when it stops answering, with MonitorFlow's ready-made Redis check.
- [How to monitor MongoDB](monitor-mongodb.md): Get alerted when MongoDB stops or stops accepting connections on a Linux server, with the mongod service and port 27017 checks of MonitorFlow.
- [How to monitor SQL Server](monitor-sql-server.md): Watch SQL Server's connections, batch requests, page life expectancy, blocking, database and log sizes and Always On replicas, and get alerted when it stops answering, with MonitorFlow's ready-made check.

## Backups

- [How to monitor restic backups](monitor-restic.md): Know for each restic backup job when it last succeeded, how long it took and what it added, and get alerted when a backup is too old or stops, with MonitorFlow's ready-made restic check.
- [How to monitor Borg backups](monitor-borg.md): Know whether the last Borg backup finished, when it last succeeded, how long it took and what it added, and get alerted when a backup stops halfway or is too old, with MonitorFlow's ready-made borg check.
- [How to monitor Proxmox Backup Server](monitor-proxmox-backup-server.md): Know for each VM, container and host backed up to Proxmox Backup Server whether its last backup succeeded, when it last succeeded, how long it took and its size, and follow its sync and verify jobs, with MonitorFlow's ready-made pbs check.
- [How to monitor Windows Server Backup](monitor-windows-server-backup.md): Know whether the last Windows Server Backup run succeeded, when the server was last backed up and how long it took, and get alerted when a backup fails or is too old, with MonitorFlow's ready-made windows_backup check.
- [How to monitor Veeam Backup & Replication](monitor-veeam-backup-replication.md): Know for each Veeam job whether its last run succeeded, when it last succeeded, how long it took and how much it wrote, and get alerted when a job fails or is too old, with MonitorFlow's ready-made veeam check.
- [How to monitor Veeam Agent for Linux](monitor-veeam-agent-for-linux.md): Know for each Veeam Agent for Linux job whether its last backup succeeded, when it last succeeded, how long it took and how much it transferred, and get alerted when a backup fails or is too old, with MonitorFlow's ready-made veeam_agent check.

## Web and virtualisation

- [How to monitor nginx](monitor-nginx.md): Get alerted when nginx stops, when ports 80 and 443 stop answering, or when its error log reports critical errors, on every Linux server.
- [How to monitor Apache](monitor-apache.md): Get alerted when the Apache web server stops or ports 80 and 443 stop answering, on Debian, Ubuntu, RHEL and Rocky servers.
- [How to monitor a website over HTTPS](monitor-website-https.md): Know when your website stops answering as it should: its status code, the text on the page, how long it takes, its redirects and when its certificate expires.
- [How to monitor Docker](monitor-docker.md): Watch each Docker or Podman container: whether it runs, its restarts, its health check, whether its image is out of date, its processor and memory, and get alerted when the engine or a container stops.
- [How to monitor a Java application (JMX, Tomcat, Kafka)](monitor-java-jmx.md): Watch a JVM's heap, garbage collection, threads and deadlocks, Tomcat's connectors and a Kafka broker's partitions through Jolokia, and get alerted when it runs out of memory or stops answering, with MonitorFlow's ready-made Java check.
- [How to monitor Kubernetes](monitor-kubernetes.md): Watch a Kubernetes cluster through its API with a read-only token: nodes and their conditions, pods that do not run or restart, deployments short of ready replicas, volume claims left pending and jobs that failed, with the cluster's nodes, namespaces and workloads listed on its page.
- [How to monitor Proxmox VE](monitor-proxmox-ve.md): Watch a Proxmox VE node or cluster through its API: quorum, nodes online, each node's processor and memory, each storage's use, high availability errors and VMs that should run, with a read-only token.
- [How to monitor VMware vSphere and Hyper-V](monitor-vmware-hyper-v.md): Watch the hosts, clusters, virtual machines and datastores of a vCenter, an ESXi host or a Hyper-V host, get alerted on disconnected hosts, full datastores and old snapshots, and tie each virtual machine to its server.
- [How to monitor AWS, Azure and Google Cloud virtual machines](monitor-aws-azure.md): Watch the EC2 instances of an AWS account, the virtual machines of an Azure subscription and the Compute Engine instances of a Google Cloud project: their state, status checks, processor, network and disks, with read-only credentials, and tie each one to its server.

## Linux services

- [How to monitor SSH and fail2ban on Linux](monitor-ssh-fail2ban.md): Get alerted when the SSH server stops, port 22 no longer answers, fail2ban stops banning, or failed logins pile up on a Linux server.
- [How to monitor cron and scheduled jobs on Linux](monitor-cron.md): Get alerted when cron stops on a Linux server, and when a nightly job such as a backup has not produced its result in time.
- [How to monitor time synchronisation (NTP) on Linux and Windows](monitor-time-sync.md): Get alerted when chrony, systemd-timesyncd or Windows Time stops, and when a server's clock drifts too far, before logins and certificates fail.
- [How to monitor Postfix on Linux](monitor-postfix.md): Get alerted when Postfix stops, port 25 no longer answers, or the mail queue grows, so mail from your servers and applications keeps flowing.
- [How to monitor NFS and SMB file shares](monitor-nfs-smb-shares.md): Get alerted when a file server stops answering on NFS or SMB, when its service stops, or when a mounted share fills up on a Linux client.

## Windows

- [How to monitor Windows services](monitor-windows-services.md): Get an alert when a Windows service stops or disappears, such as Windows Update, Print Spooler, DNS Server or Windows Time.
- [How to monitor IIS](monitor-iis.md): Get an alert when the IIS web server stops or no longer answers on ports 80 and 443 on your Windows servers.
- [How to monitor Active Directory domain controllers](monitor-active-directory.md): Watch your domain controllers: Active Directory, DNS Server, LDAP on port 389, Windows Time and System event log errors, with alerts.
- [How to monitor the Windows event log for errors](monitor-windows-event-log.md): Get an alert when Windows writes a critical or error event to the System or Application log, on one server or a whole site.
- [How to monitor Remote Desktop (RDP)](monitor-remote-desktop.md): Get an alert when Remote Desktop stops answering on port 3389 or its service stops, on your Windows servers.

## Administration

- [How to sign in to MonitorFlow with your own identity provider](sign-in-with-your-identity-provider.md): Let your colleagues sign in to MonitorFlow with the accounts and second factor they already have: OpenID Connect (Entra ID, Google, Keycloak, authentik) or an LDAP directory over TLS.
- [How to sign in to MonitorFlow with authentik](sign-in-with-authentik.md): Connect MonitorFlow to authentik over OpenID Connect: the provider and application in authentik, the provider in MonitorFlow, roles from groups and the usual errors.
- [How to get MonitorFlow alerts on your phone](alerts-on-your-phone.md): Install MonitorFlow on your phone's home screen, get push notifications when you are on call, and acknowledge or silence an alert in two taps, without a store or an outside service.
- [How to use your Claude subscription for MonitorFlow's AI](use-your-claude-subscription.md): Let the AI diagnose your alerts and propose fixes with the Claude plan you already pay for (Pro, Max): one command on the central server, no API key, the same approvals as any AI.
- [How to check that nobody changed MonitorFlow's audit log](verify-the-audit-log.md): Check that every audit log entry is still as it was written, on the Audit log page, with one command or through the API, and keep a hash elsewhere to see later whether entries went missing.
