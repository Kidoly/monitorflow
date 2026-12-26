---
title: "How to move from PRTG to MonitorFlow"
description: "Read your PRTG devices, sensors, limits, maintenance windows and notifications, preview what moves, and create the matching servers, checks, thresholds, silences and channels in one click."
slug: move-from-prtg
lang: en
translation: migrer-depuis-prtg
---

# How to move from PRTG to MonitorFlow

Retyping hundreds of devices, sensors and limits is the hardest part of switching tools. MonitorFlow reads your PRTG configuration, through its API or from its configuration file, and shows what it would create before creating anything. PRTG is only read: nothing is changed in it, and it can keep running beside MonitorFlow until you switch.

## What moves, and how

| In PRTG | In MonitorFlow | How faithfully |
| --- | --- | --- |
| Device, with its address | Server waiting for its agent, in the site you choose. A device whose sensors all look at it from the network (ping, SNMP, ports, pages) becomes a device instead: no agent, its checks run from a relay of the site or the central server | Exact. The device's groups are kept as its groups |
| Probe and group | Groups of the servers below them | Exact |
| Tags of a device, its group and its probe | Tags, put by hand on the server, its own and those it inherits | Exact |
| Ping sensor | Ping check of the device, from a relay of the site or the central server | Exact |
| DNS and NTP sensors | Check that the DNS or NTP server answers, from a relay or the central server | Exact for NTP; approximated for DNS: MonitorFlow does not compare the record |
| SNMP uptime, UPS, printer and temperature sensors | SNMP check of that group of the common MIBs on the device | Exact. A maker's system health sensor (fans, power supplies) cannot be moved |
| SNMP Custom, Custom Advanced, Custom String, Custom String Lookup and Custom Table sensors, those of the SNMP Library too | Custom SNMP check of the device: its channels with their OIDs, units, factors, lookups and limits | Exact, or approximated where the preview says. Upload the lookup files (`.ovl`) with the configuration to keep the names of values; a check has at most 10 channels |
| SNMP traffic sensor | Interface traffic: the SNMP interfaces check of a device, the traffic every server measures already | Exact. Its limits are listed as not moved |
| CPU load sensor, with limits on its Total channel | CPU usage threshold of the server | Exact |
| Memory sensor, with limits on its percent available channel | Available memory threshold | Exact |
| Disk free and volume sensors, with limits on a percent free channel | Disk space threshold for that drive or mount point | Approximated: read as space used |
| Windows service sensor | Windows service check, critical when it stops | Exact |
| Port sensor | Port check of the device's address | Exact for a device, checked from a relay or the central server; approximated for a server, checked by its own agent |
| Remote Desktop, SMTP, IMAP, POP3 and FTP sensors | Port check of their port on the device's address | Approximated: MonitorFlow checks that the port accepts connections, without speaking the protocol |
| HTTP and HTTP advanced sensors | Website check of the page: its method, the keyword it must or must not hold, custom headers and timeout, with the response time limits as a threshold | Exact; approximated for a POST, a keyword given as a regular expression or Windows authentication. A password is not imported: set it in the check afterwards |
| SSL certificate sensor | Website check of its host and port, with its days limits on the days left. A page of the same site checked already takes them instead | Approximated: the check also requests the page, whatever it answers |
| Event log sensors | Event log check of the same log, levels, sources and event IDs | Exact, or approximated when a message filter or a count limit cannot be moved |
| PostgreSQL, MySQL v2 and MySQL sensors | PostgreSQL or MySQL check of the device's address, with its default alerts: run by the server's agent, or from a relay or the central server for a device | Approximated: the sensor's own query is not run, only the connection, the response time and the database's usual measures. The password is not imported: enter it on the check |
| Microsoft SQL v2 sensor | SQL Server check of the device's address and port, with its default alerts, run as the PostgreSQL check is | Approximated: the sensor's own query is not run, only the connection, the response time and SQL Server's usual measures. The password is not imported: enter it on the check |
| WMI Microsoft SQL Server sensors | SQL Server check of the server's agent, with its default alerts | Approximated: the check signs in to SQL Server instead of reading its counters over WMI. Create the login the [SQL Server guide](monitor-sql-server.md) describes and enter its password on the check |
| Docker Container Status sensor | Docker check of the server's agent, limited to that container, with its default alerts | Exact; approximated, every container, when the container's name cannot be read |
| HTTP, HTTP Advanced, HTTP Data Advanced, REST Custom and HTTP XML/REST Value sensors whose URL is Jolokia's (`/jolokia/`) | Java (JMX) check of that JVM, at the URL's address, port and path, with its default alerts: heap, garbage collection, threads, and Tomcat's or Kafka's where they run | Approximated: the JVM's usual measures replace the value the sensor read. The password is not imported: enter it on the check if Jolokia asks for one |
| REST Custom or HTTP Advanced sensor reading a Kubernetes API (`/api/v1/...`, `/apis/...`, or a health path on port 6443), or a custom sensor named after Kubernetes | Kubernetes check of the device, from the central server or a relay, with its default alerts (PRTG has no Kubernetes sensor of its own) | Approximated: enter the service account's token and the cluster's CA on the check |
| Veeam Backup Job Status and Veeam Backup Job Status Advanced sensors | Veeam Backup & Replication check of the device, one for all its Veeam sensors, with its default alerts: every job, read from the backup server's REST API on port 9419, by the server's agent, or from a relay or the central server for a device | Approximated: the sensors read Veeam Backup Enterprise Manager, one job each, and the check reads the backup server itself. If Enterprise Manager runs on another machine, give the check the backup server's address. Enter the user name and password of a Veeam Backup Viewer account on the check, as [How to monitor Veeam Backup & Replication](monitor-veeam-backup-replication.md) shows |
| VMware sensors (host, virtual machine, datastore, hardware health) | The vCenter or ESXi host becomes a device with a VMware check; a datastore's limits on free space become the alert on every datastore | Approximated: enter the credentials on the device's page (a read-only account is enough) |
| Hyper-V sensors | Hyper-V check of the Windows host's agent | Approximated: the agent's account must join Hyper-V Administrators on the host |
| Dependency ("select object", "master object for parent") | Dependency of the device or check on the one chosen | Exact; approximated for a group, as each of its devices depends on it |
| Auto-discovery of a probe or group | Network scan of its address range, on the nearest schedule (every hour, day or week) | Approximated: MonitorFlow proposes what a scan finds, and a person adds it |
| Maintenance window | Silence of the servers it covers | Exact; at most 30 days |
| Paused device, group, probe or sensor | Silence of what is paused, of its check for a sensor: until the pause ends, or 30 days for a pause with no end | Exact with an end; approximated without |
| Schedule that pauses objects, of weekly periods | Maintenance window of what it pauses, in the time zone chosen for the import | Exact |
| Notification template sending email | Email channel | Approximated: it gets every incident, where PRTG used it only where a trigger named it. Its mail server is not in PRTG's API: add an email channel with yours if the preview says so |
| Notification template calling a URL | Slack, Teams, Discord or webhook channel, by the URL | Approximated: MonitorFlow sends its own message |

What cannot be moved is listed too, with the reason: sensors of a kind MonitorFlow has no check for (Oracle and ADO SQL among them), limits on channels MonitorFlow has no threshold for, a schedule that is not weekly periods, a paused sensor MonitorFlow has no check for, business process sensors (listed with their channels: make the business service by hand), and SMS or push notifications. NetFlow, sFlow and IPFIX sensors are listed with what to do instead: turn on the device's **Flows** tab ([traffic flows](monitor-traffic-flows.md)).

## Before you start

You need to be an administrator of the site the servers go to, and one of:

- **An API token** of a PRTG user who can see the devices to move. In PRTG, open **Setup › Account Settings › API Keys** and add a key with read access.
- **A user name and its passhash.** In PRTG, open **Setup › Account Settings › My Account** and click **Show passhash**.
- **The configuration file**, `PRTG Configuration.dat`, copied from `C:\ProgramData\Paessler\PRTG Network Monitor\` on the PRTG core server. It holds every setting, channel limits included; its maintenance times are read as UTC, since the file does not say PRTG's time zone. Upload with it the lookup files (`.ovl`) your custom SNMP sensors use. The files may have 512 MB together: the browser compresses a large one before sending it.

If PRTG sits behind a reverse proxy or a web application firewall that asks for a user and password (HTTP basic authentication) before PRTG's own login, fill in **Proxy user** and **Proxy password** too (`proxy_user` and `proxy_password` in the API). Both go with every request, beside the token or passhash.

The token, passhash and proxy password are used for this one reading only: MonitorFlow never stores them nor writes them to a log. Use an `https://` address so they do not travel in clear text.

## Read and preview

1. Open **Settings › Move from another tool** and, under **Which tool?**, choose **PRTG**.
2. Under **Your configuration**, choose **API** and type the PRTG **Address**, like `https://prtg.example.com`, and the **API token**, or the **User name** and **Passhash**. Or keep **Files** and drop the configuration file there.
3. The line under the form says the site the servers go to and the time zone schedules are read in: choose **Change** to pick others. Then choose **Read and preview**.

MonitorFlow reads the probes, groups, devices and sensors, the limits of the channels it can move, dependencies, auto-discovery, the maintenance windows, schedules and pauses, and the notification templates. A large installation takes a minute: requests are sent a few at a time so PRTG is not slowed down.

The preview lists everything in three parts: what maps exactly, what is approximated (with how it differs) and what cannot be moved (with why). Untick what you do not want: unticking a server unticks its checks, thresholds and silences. Each group shows its first 50 lines: **Show 50 more** opens the next ones, the search finds a line by server, check or name in the source, and the box beside a group's title ticks or unticks all of it, or what the search found. Importing again creates nothing twice: what MonitorFlow has already shows **Already there**.

## Confirm, then install the agents

Click **Create** (the button says how many items). The servers appear in the fleet as waiting for their agent; on a server's page, **Make an install command** gives the command for it. Their checks, thresholds and silences are ordinary ones you can change. Install the agent on each machine: it takes over the server of its host name, and monitoring starts. Devices need no agent: set their SNMP credentials, or a vCenter's, on the device's page where the preview says so.

Changed your mind? Open the import under **Earlier imports** and choose **Undo this import…**: it removes what the import created, except servers an agent has taken over.

## With the API

Everything above is in the public API, with an API key of a site administrator:

```bash
# The tools an import reads, and the fields of their connection.
curl -H "Authorization: Bearer $MF_KEY" https://monitorflow.example.com/api/v1/imports/sources

# Read PRTG and get the preview.
curl -H "Authorization: Bearer $MF_KEY" -H "Content-Type: application/json" \
  -d '{"source": "prtg", "site_id": "…", "connection": {"url": "https://prtg.example.com", "apitoken": "…"}}' \
  https://monitorflow.example.com/api/v1/imports

# Confirm it, leaving out some items by their ID.
curl -H "Authorization: Bearer $MF_KEY" -H "Content-Type: application/json" \
  -d '{"skip": []}' https://monitorflow.example.com/api/v1/imports/<id>/confirm
```

To read the configuration file instead, send `"files": [{"name": "PRTG Configuration.dat", "content": "<base64>", "base64": true}]` in place of `connection`. `"time_zone": "Europe/Paris"` (an IANA zone name) gives the zone of PRTG's schedules; UTC without it. For a large file, compress it first and add `"gzip": true`: `content` is then the base64 of the gzip file, and the request may have 96 MB.

## If something goes wrong

- **"refused the credentials"**: the token or passhash is wrong, or the user has no API access.
- **"answered with a redirect"**: PRTG sends plain HTTP to HTTPS; type the `https://` address.
- **A device is missing**: the PRTG user cannot see it. Read with a user who sees every device to move.
- **A sensor is approximated or cannot be moved**: the preview says why. Add what you need by hand from the server's **Sensors** tab after the import.
