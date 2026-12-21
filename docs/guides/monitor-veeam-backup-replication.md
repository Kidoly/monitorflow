---
title: "How to monitor Veeam Backup & Replication"
description: "Know for each Veeam job whether its last run succeeded, when it last succeeded, how long it took and how much it wrote, and get alerted when a job fails or is too old, with MonitorFlow's ready-made veeam check."
slug: monitor-veeam-backup-replication
lang: en
translation: surveiller-veeam-backup-replication
---

# How to monitor Veeam Backup & Replication

Veeam Backup & Replication backs up the VMs and servers of a whole site, and its failures stay quiet until someone needs a restore. A job fails every night because a VM was moved, a repository is full, a backup copy job stopped after a password change, a job was disabled for maintenance and never enabled again: each one shows in the console, which nobody opens every morning. MonitorFlow reads the backup server's API every 10 minutes and tells you which job failed or is too old.

## Why it matters

Veeam sends an email after each job only if it was set up, on every job, with a mail server that still works, and nothing at all when a job does not run. Reading those emails each morning across many customers takes time, and a missing email is easy to miss. MonitorFlow keeps one status per job, alerts on the ones that need you, and alerts when a job has not succeeded for too long, whatever the reason.

## What MonitorFlow checks

### The veeam check

The **"Veeam Backup & Replication"** entry of the catalogue (an **"Application check"**, under **"Backups"**) works with Veeam Backup & Replication 12 or later. It reads the REST API of the backup server, on port 9419, with an account that has the **Veeam Backup Viewer** role: it never starts, stops or changes anything. It runs from the agent of the backup server, which calls `127.0.0.1`, or from a probe: the central server or a relay of the site. Every 10 minutes it:

1. signs in with the account and its password;
2. reads each job and its state;
3. reads the job sessions of the last eight days, to know each job's last run, its last success and how long they took;
4. reads how much each job's last successful session transferred;
5. signs out.

It never parses a log. Each job is an instance named as Veeam shows it, like `Nightly VMs`, with labels `type` (Veeam's kind of job, like `Backup` or `BackupCopy`) and `repository` when the job has one. Jobs of Veeam Agent for Windows or Linux managed by the backup server are jobs there too, so they are watched the same way. A Veeam Agent for Linux that backs up on its own has its own check: see [How to monitor Veeam Agent for Linux](monitor-veeam-agent-for-linux.md).

Metrics are named after the check, `veeam` by default:

| Metric | What it is |
| --- | --- |
| `monitorflow_veeam_up` | 1 when the API answered; 0 with labels `reason` and `error` |
| `monitorflow_veeam_jobs` | How many jobs the check found, those that never ran included |
| `monitorflow_veeam_job_status` | Per job, its last finished run: 0 succeeded, 1 succeeded with warnings, 2 failed (label `error` with Veeam's message) |
| `monitorflow_veeam_job_success_age_seconds` | Seconds since the end of the job's last successful run, with or without warnings |
| `monitorflow_veeam_job_duration_seconds` | How long the last run took |
| `monitorflow_veeam_job_written_bytes` | What the last successful run transferred |

The size is the session's transferred size: what went to the repository after compression and deduplication, as the console shows it in the session's **"Transferred"**. A full backup writes much more than an incremental one, so the size is best read as a trend.

With **"Add the recommended alerts"** on, these alerts come with it:

| Metric | Warning | Critical | For |
| --- | --- | --- | --- |
| `monitorflow_veeam_up` (the API answers) | None | Under 1 | 30 minutes |
| `monitorflow_veeam_job_success_age_seconds` | Over 93,600 (26 hours) | Over 180,000 (50 hours) | At once |
| `monitorflow_veeam_job_status` | 1 or more | 2 | At once |
| `monitorflow_veeam_job_status`, no data | After 1 day | None | |

The age alert suits jobs that run once a day: a night missed gives a warning, two give a critical alert. The no-data alert fires when a job writes nothing for a day, like a job that was renamed or deleted: its old name stops reporting.

**A few details.** A job whose last session is older than eight days, like a monthly job, is read from its state alone: the result of its last run, dated from when that run started, without duration nor size. A job that failed every day for more than eight days has no success left in the sessions read, so it has no age: its failure alert covers it. A job that never ran writes nothing until its first run. A disabled job is still read: its age alert fires once its last success is too old, which is what you want when someone forgot to enable it again.

## Give it a read-only account

The account is a Windows account, local to the backup server or in the domain, with only the **Veeam Backup Viewer** role in Veeam. It does not need to be an administrator of the server.

1. On the backup server, in PowerShell as an administrator, create a local account (or use a domain account made for this):

   ```powershell
   $password = Read-Host -AsSecureString "Password"
   New-LocalUser -Name monitorflow -Password $password -PasswordNeverExpires -Description "MonitorFlow, reads Veeam jobs"
   ```

2. In the Veeam console, open the main menu, then **"Users and Roles"**. Click **"Add"**, enter `VBR01\monitorflow` (the server's name, then the account) and choose the role **"Veeam Backup Viewer"**.
3. If multi-factor authentication is on for the console, mark the account as a service account in the same window: the API cannot answer a second factor.

The Backup Viewer role sees jobs and sessions and changes nothing. With a role that may not read the API, the check says `permission`.

**The certificate.** The REST API uses the backup server's certificate, which Veeam makes self-signed at install. Unless you gave it one your agent or probe trusts, copy its SHA-256 fingerprint. The simplest way: add the check without it. Its first run fails with `tls` and its error shows the fingerprint, which you then paste in the check. From a Linux machine that reaches the server, this prints it too:

```sh
openssl s_client -connect vbr01.example.com:9419 </dev/null 2>/dev/null | openssl x509 -noout -fingerprint -sha256
```

**The firewall.** From a probe, the central server or relay must reach port 9419 of the backup server, through the Windows firewall and any firewall between them.

## Set it up

1. Open **Fleet**, click the Veeam backup server, and stay on its **Sensors** tab.
2. Click **"Add a check"** and type `veeam` in **"Find a check"**, then pick **"Veeam Backup & Replication"**.
3. Keep **"Address"** at `127.0.0.1` and **"Port"** at `9419`.
4. Enter `VBR01\monitorflow` in **"User name"** and its password in **"Password"**. Paste the fingerprint in **"Certificate fingerprint"**, colons allowed, or leave it empty for now.
5. Leave **"Add the recommended alerts"** on, then click **"Add check"**.

The password is kept sealed on the central server, encrypted like its other secrets. It is never shown again, never written to a log or the audit log, and given only to the agent, central server or relay that runs the check, over its encrypted link. The certificate is always verified, by the trusted authorities of the machine that checks or by the fingerprint: there is no way to skip it, as the password would then go to whoever answers. A kept password never follows the check to another address or port: change those and give the password again.

The check runs every 10 minutes, with 2 minutes to answer.

### Where the check runs

**"Checked from"** chooses who connects:

- **"This server's agent"** (the default): the agent on the backup server connects to `127.0.0.1`.
- **"The central server"**, or **"Relay"** followed by the name of a relay of the site: when the agent is not on the backup server. Enter the backup server's name or address in **"Address"**.

A Veeam backup server without the agent, like the Linux-based Veeam Software Appliance, is added as a device: on **Fleet**, click **"Add"**, then **"Add a device"**, and on its page choose **"Add a check"**, then **"Veeam Backup & Replication"**. It runs from the central server or a relay, against the device's address.

### Through the API

```json
POST /api/v1/servers/{id}/sensor_configs
{
  "kind": "veeam",
  "interval_ms": 600000,
  "timeout_ms": 120000,
  "params": {
    "host": "127.0.0.1",
    "port": "9419",
    "user": "VBR01\\monitorflow",
    "password": "the-account-password",
    "fingerprint": "3f:9c:..."
  },
  "default_alerts": true
}
```

To run it from a probe, add `"probe": "central"` or the relay's ID, with the backup server's address in `host`. `GET /api/v1/check-templates` lists every metric and alert of each kind.

## Change the alert

The recommended alerts are ordinary alerts, one per metric. To give a weekly job a longer delay, add an alert for its instance: open the age alert from its incident, or through the API, with the job's name as instance:

```json
POST /api/v1/servers/{id}/thresholds
{
  "metric": "monitorflow_veeam_job_success_age_seconds",
  "instance": "Weekly file servers",
  "comparison": ">",
  "warning": 691200,
  "critical": 1296000
}
```

691,200 and 1,296,000 seconds are 8 and 15 days. A backup copy job that runs every hour can get a shorter delay the same way, with 7,200 and 14,400.

## Where the alert goes

Alerts show at once in **Monitoring › Incidents**. To be told, add a channel under **Settings › Notifications**: email, a webhook, or Slack, Teams or Discord, for everything, one customer or one site. A critical alert nobody acknowledges within 15 minutes also goes to the nearest administrators who set how they are reached on the **On call** page.

## When the alert fires

The message names the check, the job, its value and the server with its site:

```
Critical: veeam_job_status Nightly VMs is 2 on vbr01 (paris)
Warning: veeam_job_success_age_seconds Backup copy to offsite is 100800 on vbr01 (paris)
Critical: veeam_up is 0 on vbr01 (paris)
```

When `veeam_up` is 0, its `reason` label says why, and its `error` label gives Veeam's own words, the password never included:

| `reason` | What to check |
| --- | --- |
| `login` | Veeam refused the account: its name (`DOMAIN\name` or `name@domain`) or password is wrong, the account is locked or its password expired, or it needs a second factor |
| `permission` | The account may not read the API: give it the Veeam Backup Viewer role |
| `tls` | The certificate is not trusted, or changed since the fingerprint was given: the error shows its fingerprint now. A renewed certificate needs the new one |
| `connect` | Nothing answers on the address and port: the Veeam REST API service is stopped, a firewall, or the wrong address |
| `timeout` | No answer in 2 minutes |
| `protocol` | An answer the check does not understand, like a proxy's page instead of the API |

Click **"Acknowledge"** on the alert's page, then check:

1. **The session:** in the Veeam console, **Home › Last 24 Hours › Failed** lists the failed sessions; open one to see which VM or server failed and why.
2. **Space:** **Backup Infrastructure › Backup Repositories** shows how full each repository is.
3. **A job too old:** check that the job is enabled and scheduled, and that the backup server was running at its time.
4. **The account:** after a password change on the account, update the check's password.

## Not using MonitorFlow yet?

MonitorFlow is free and open source. Install the central server on a Linux machine with one line:

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Then open **Settings › Add servers** in the web interface and paste the command it shows on each server. See [Installing the server](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) and [Installing the agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md).
