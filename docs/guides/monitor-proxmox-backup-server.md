---
title: "How to monitor Proxmox Backup Server"
description: "Know for each VM, container and host backed up to Proxmox Backup Server whether its last backup succeeded, when it last succeeded, how long it took and its size, and follow its sync and verify jobs, with MonitorFlow's ready-made pbs check."
slug: monitor-proxmox-backup-server
lang: en
translation: surveiller-proxmox-backup-server
---

# How to monitor Proxmox Backup Server

Proxmox Backup Server keeps every backup of a Proxmox VE cluster, so its failures stay quiet until a restore. A VM's backup fails every night because its disk is locked, a datastore fills up, a sync job to the second site stopped after a password change, a verify job finds a broken chunk: each one shows as a red line in a task list nobody reads. MonitorFlow reads the server's API every 10 minutes and tells you which backup failed or is too old.

## Why it matters

Proxmox VE sends its own email when a scheduled backup fails, but only if mail works on every node, and nothing at all when the schedule was removed or a VM was left out of it. What matters is on Proxmox Backup Server: the last snapshot of each VM, container or host, whether the last run after it failed, and whether its verification found it broken. Sync and verify jobs matter as much: a copy to another site that stopped a month ago is a backup you do not have.

## What MonitorFlow checks

### The pbs check

The **"Proxmox Backup Server"** entry of the catalogue (an **"Application check"**, under **"Backups"**) works with Proxmox Backup Server 3 or later. It runs from a probe: the central server or a relay of the site calls `https://<server>:8007` with a read-only API token. Nothing is installed on the backup server. Every 10 minutes it reads:

- each datastore and its namespaces, and the snapshots of each **backup group** (`vm/100`, `ct/105`, `host/web-1`): a group is one **backup job**;
- the backup runs of the last week, from its task list, to know whether the last run of a group failed after its last snapshot;
- each **sync job** and **verify job**, with its last run.

It never parses a log. Each job is an instance, named `store1/vm/100` (`store1/clients/vm/100` in the namespace `clients`), `sync/<id>` and `verify/<id>`, with labels `datastore`, `type` (`backup`, `sync` or `verify`) and `namespace` when there is one.

Metrics are named after the check, `pbs` by default:

| Metric | What it is |
| --- | --- |
| `monitorflow_pbs_up` | 1 when the API answered, label `version`; 0 with labels `reason` and `error` |
| `monitorflow_pbs_jobs` | How many jobs the check found |
| `monitorflow_pbs_job_status` | Per job, its last run: 0 succeeded, 1 succeeded with warnings, 2 failed (label `error`) |
| `monitorflow_pbs_job_success_age_seconds` | Seconds since the job last succeeded |
| `monitorflow_pbs_job_duration_seconds` | How long that run took |
| `monitorflow_pbs_job_written_bytes` | The size of the backup group's last snapshot |

A backup that fails leaves no snapshot, only its task: the group's status is 2 with the task's error, like `backup ended but finished flag is not set.`. A last snapshot whose verification failed also gives 2, with `its last backup failed its verification`: the backup exists but cannot be trusted. The size is the snapshot's size as Proxmox Backup Server shows it, before deduplication: what a restore gives back, not what the backup added to the datastore.

With **"Add the recommended alerts"** on, these alerts come with it:

| Metric | Warning | Critical | For |
| --- | --- | --- | --- |
| `monitorflow_pbs_up` (the API answers) | None | Under 1 | 30 minutes |
| `monitorflow_pbs_job_success_age_seconds` | Over 93,600 (26 hours) | Over 180,000 (50 hours) | At once |
| `monitorflow_pbs_job_status` | 1 or more | 2 | At once |
| `monitorflow_pbs_job_status`, no data | After 1 day | None | |

The age alert suits jobs that run once a day: a night missed gives a warning, two give a critical alert. The no-data alert fires when a job writes nothing for a day: its group was pruned to nothing, or a VM's backups moved to another datastore.

**Two details.** Its task list names a group without its namespace, so a group whose ID is in two namespaces of one datastore is read from its snapshots alone: its last failed run is not seen, and the age alert still fires. A datastore on removable storage that is not mounted is left out until it is.

## Give it a read-only token

On the backup server, as root, create a user without a password and a token for it, then give both the built-in `Audit` role on `/` and `RemoteAudit` on `/remote`. A token gets only what its user also has, so each grant is given twice:

```sh
proxmox-backup-manager user create monitorflow@pbs
proxmox-backup-manager user generate-token monitorflow@pbs monitorflow
proxmox-backup-manager acl update / Audit --auth-id monitorflow@pbs
proxmox-backup-manager acl update / Audit --auth-id 'monitorflow@pbs!monitorflow'
proxmox-backup-manager acl update /remote RemoteAudit --auth-id monitorflow@pbs
proxmox-backup-manager acl update /remote RemoteAudit --auth-id 'monitorflow@pbs!monitorflow'
```

`generate-token` prints the token's secret once, in `value`: copy it. `Audit` lets the token read datastores, snapshots, tasks and verify jobs, never a backup's content, and change nothing. Without `RemoteAudit`, Proxmox Backup Server lists no sync job at all, without an error. In the web interface, the same is under **Configuration › Access Control**: **"User Management"**, **"API Token"**, then **"Permissions"**.

**The certificate.** Proxmox Backup Server makes its own self-signed certificate at install. Unless you gave it one your probe trusts, copy its SHA-256 fingerprint: `proxmox-backup-manager cert info` prints it as `Fingerprint (sha256)`, and the **"Show Fingerprint"** button of its **Dashboard** shows it too.

## Set it up

1. On **Fleet**, click **"Add"**, then **"Add a device"**. Give it a name like `pbs-1` and the backup server's address. If the agent runs on the backup server, you can instead add the check to that server's own row: open it from **Fleet**.
2. On its **"Sensors"** tab, choose **"Add a check"**, then **"Proxmox Backup Server"**. On a server's row, type `proxmox backup` in **"Find a check"** first.
3. On a device, leave **"Address to check"** empty to use its address. On a server's row, write in **"Address"** the name or address the probe reaches it at. Leave **"Port"** at `8007`.
4. Paste the token's secret in **"Token secret"**, and the fingerprint in **"Certificate fingerprint"**, colons allowed. Under **"More options"**, **"Token ID"** holds `monitorflow@pbs!monitorflow`: change it if you named the token otherwise.
5. **"Checked from"** picks the relay of the site or the central server: choose one that reaches port 8007.
6. Leave **"Add the recommended alerts"** on, then click **"Add check"**.

The token's secret is kept sealed on the central server, encrypted like its other secrets. It is never shown again, never written to a log or the audit log, and given only to the central server or relay that runs the check, over its encrypted link. The certificate is always verified, by the probe's trusted authorities or the fingerprint: there is no way to skip it, as the token would then go to whoever answers. A kept token never follows the check to another address or port: change those and give the secret again.

The check runs every 10 minutes, with 2 minutes to answer.

### Through the API

```json
POST /api/v1/servers/{id}/sensor_configs
{
  "kind": "pbs",
  "interval_ms": 600000,
  "timeout_ms": 120000,
  "probe": "central",
  "params": {
    "port": "8007",
    "token_id": "monitorflow@pbs!monitorflow",
    "token": "the-token-secret",
    "fingerprint": "8a:80:54:e6:..."
  },
  "default_alerts": true
}
```

`probe` is `central` or the relay's ID. On a server's row, add `host` to `params`. `GET /api/v1/check-templates` lists every metric and alert of each kind.

## Change the alert

The recommended alerts are ordinary alerts, one per metric. To give a weekly job a longer delay, add an alert for its instance: open the age alert from its incident, or through the API, with the job's name as instance:

```json
POST /api/v1/servers/{id}/thresholds
{
  "metric": "monitorflow_pbs_job_success_age_seconds",
  "instance": "store1/vm/200",
  "comparison": ">",
  "warning": 691200,
  "critical": 1296000
}
```

691,200 and 1,296,000 seconds are 8 and 15 days. A sync job that runs every hour can get a shorter delay the same way, like `sync/offsite` with 7,200 and 14,400.

## Where the alert goes

Alerts show at once in **Monitoring › Incidents**. To be told, add a channel under **Settings › Notifications**: email, a webhook, or Slack, Teams or Discord, for everything, one customer or one site. A critical alert nobody acknowledges within 15 minutes also goes to the nearest administrators who set how they are reached on the **On call** page.

## When the alert fires

The message names the check, the job, its value and the device with its site:

```
Critical: pbs_job_status store1/vm/100 is 2 on pbs-1 (paris)
Warning: pbs_job_success_age_seconds sync/offsite is 100800 on pbs-1 (paris)
Critical: pbs_up is 0 on pbs-1 (paris)
```

When `pbs_up` is 0, its `reason` label says why, and its `error` label gives the server's own words, the token never included:

| `reason` | What to check |
| --- | --- |
| `login` | The token was refused (401): wrong ID or secret, or the token was removed or has expired |
| `permission` | The token may not read a path (403): give it and its user `Audit` on `/` |
| `tls` | The certificate is not trusted, or changed since the fingerprint was given: the error shows its fingerprint now. A renewed certificate needs the new one |
| `connect` | Nothing answers on the address and port from the probe: a firewall, or the wrong address |
| `timeout` | No answer in 2 minutes |
| `protocol` | An answer the check does not understand, like a proxy's page instead of the API |

Click **"Acknowledge"** on the alert's page, then check:

1. **The task:** on Proxmox Backup Server, **Administration › Tasks**, or in the datastore's **"Content"**, shows the failed run and its log. On Proxmox VE, the backup job's task log often says more, like a VM that could not be frozen.
2. **Space:** the datastore's **"Summary"** shows how full it is; prune and garbage collection free space.
3. **A failed verification:** run **"Verify"** again on the snapshot; if it fails again, the next backup writes the broken chunks anew.
4. **A sync job:** its last run's log usually names the cause, like a remote's password or certificate that changed.

## Not using MonitorFlow yet?

MonitorFlow is free and open source. Install the central server on a Linux machine with one line:

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Then open **Settings › Add servers** in the web interface and paste the command it shows on each server. See [Installing the server](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) and [Installing the agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md).
