---
title: "How to monitor Veeam Agent for Linux"
description: "Know for each Veeam Agent for Linux job whether its last backup succeeded, when it last succeeded, how long it took and how much it transferred, and get alerted when a backup fails or is too old, with MonitorFlow's ready-made veeam_agent check."
slug: monitor-veeam-agent-for-linux
lang: en
translation: surveiller-veeam-agent-pour-linux
---

# How to monitor Veeam Agent for Linux

A Veeam Agent for Linux that backs up on its own, without a Veeam backup server, has nobody looking at it. The repository disk was unmounted, the network share's password changed, the target filled up, the Veeam service did not start after an update: the only trace is a line in `veeamconfig session list` on the server itself. MonitorFlow asks Veeam Agent itself every 10 minutes and tells you when a job's last backup failed or is too old.

## Why it matters

A standalone Veeam Agent for Linux shows its results on the server it runs on, in its `veeam` console and its `veeamconfig` command, and nowhere else. A failed backup waits there until someone logs in. A missing one shows nowhere at all: when the Veeam service is stopped or the job's schedule is turned off, no backup runs and nothing fails. What matters is what Veeam keeps for each job: its last session, how it ended, and when the last one that succeeded ended.

## Which check to use

- **Veeam Agent managed by Veeam Backup & Replication**, or backing up to one of its repositories: its jobs are jobs of the backup server. Use the `veeam` check there, see [How to monitor Veeam Backup & Replication](monitor-veeam-backup-replication.md).
- **Veeam Agent for Linux on its own**, backing up to a local disk, a network share or another target without a backup server: use the `veeam_agent` check below, on the server itself.
- **Veeam Agent for Windows on its own** has no command that lists its sessions, so MonitorFlow does not read it. Point it at a Veeam Backup & Replication repository, where the `veeam` check reads it, or watch its event 190, written when a backup job ends, in its `Veeam Agent` event log: see [How to monitor the Windows event log for errors](monitor-windows-event-log.md).

## What MonitorFlow checks

### The veeam_agent check

The **"Veeam Agent for Linux"** entry of the catalogue (an **"Application check"**, under **"Backups"**) was tested with Veeam Agent for Linux 6.3. Every 10 minutes, the agent runs Veeam's own command, with nothing to fill in:

```
veeamconfig job list
veeamconfig session list
veeamconfig session info --id {...}
```

the last one for each job's last session and last session that succeeded, which give their times to the second and what the backup transferred. It never parses a log. `veeamconfig` prints tables, not JSON: the check verifies their column headers and the session count they end with, and if a version prints them differently, it says so with `protocol` rather than read wrong values.

Each job of `veeamconfig job list` is a **backup job**, named as Veeam shows it, like `SystemBackup`, with labels `type` (like `FileLevel` or `VolumeLevel`) and `repository` (the repository's name in Veeam). Only backup sessions count, and a session still running counts once it ends. A session stopped by hand ends as `Failed`.

Metrics are named after the check, `veeam_agent` by default:

| Metric | What it is |
| --- | --- |
| `monitorflow_veeam_agent_up` | 1 when `veeamconfig` answered; 0 with labels `reason` and `error` |
| `monitorflow_veeam_agent_jobs` | How many jobs Veeam Agent has |
| `monitorflow_veeam_agent_job_status` | 0: the job's last session succeeded; 1: it ended with warnings; 2: it failed, label `error` with the command that shows why |
| `monitorflow_veeam_agent_job_success_age_seconds` | Seconds since the end of the job's last session that succeeded |
| `monitorflow_veeam_agent_job_duration_seconds` | How long the job's last session took |
| `monitorflow_veeam_agent_job_written_bytes` | What the last session that succeeded transferred, as Veeam counts it |

With **"Add the recommended alerts"** on, these alerts come with it:

| Metric | Warning | Critical | For |
| --- | --- | --- | --- |
| `monitorflow_veeam_agent_up` (Veeam Agent answers) | None | Under 1 | 30 minutes |
| `monitorflow_veeam_agent_job_success_age_seconds` | Over 93,600 (26 hours) | Over 180,000 (50 hours) | At once |
| `monitorflow_veeam_agent_job_status` | 1 or more | 2 | At once |
| `monitorflow_veeam_agent_job_status`, no data | After 1 day | None | |

The age alert suits a job that runs once a day: a night missed gives a warning, two give a critical alert. The status alert warns when the last session ended with warnings, is critical as soon as it failed, and resolves with the next one that succeeds.

**A job that has never run**, like a server without any job, has no status and no age, so no backup alert can fire for it. After adding the check, look at its row on the **Sensors** tab: it should say when each job last succeeded.

## Give the agent access

`veeamconfig` is a link to a Veeam program that only `root` and the `veeam` group may run. Add the agent's user to that group, then restart the agent:

```sh
sudo usermod -aG veeam monitorflow
sudo systemctl restart monitorflow-agent
```

Know what this gives: Veeam says that members of the `veeam` group may run every `veeamconfig` command, which includes starting backups, restoring files and changing jobs. The agent does not use that: it runs only the three commands above, which read and change nothing, and takes no command from the server for it. If that is too much for a server, leave the check off it.

## Set it up

1. Open **Fleet**, click the Linux server, and stay on its **Sensors** tab.
2. Click **"Add a check"** and type `veeam` in **"Find a check"**.
3. Pick **"Veeam Agent for Linux"**, the **"Application check"**.
4. Leave **"Add the recommended alerts"** on, then click **"Add check"**.

The check runs every 10 minutes, with 2 minutes to answer.

### Through the API

```json
POST /api/v1/servers/{id}/sensor_configs
{
  "kind": "veeam_agent",
  "interval_ms": 600000,
  "timeout_ms": 120000,
  "params": {},
  "default_alerts": true
}
```

`GET /api/v1/check-templates` lists every metric and alert of each kind.

## Change the alert

The recommended alerts are ordinary alerts, one per metric. To give a weekly job a longer delay, change the age alert of its check: open it from its incident, click **"Edit"**, and set **"Warning at"** and **"Critical at"** in seconds, like 691,200 and 1,296,000 (8 days and 15 days). Through the API, add an alert with the job's name as instance, which applies to that job only:

```json
POST /api/v1/servers/{id}/thresholds
{
  "metric": "monitorflow_veeam_agent_job_success_age_seconds",
  "instance": "SystemBackup",
  "comparison": ">",
  "warning": 691200,
  "critical": 1296000
}
```

## Where the alert goes

Alerts show at once in **Monitoring › Incidents**. To be told, add a channel under **Settings › Notifications**: email, a webhook, or Slack, Teams or Discord, for everything, one customer or one site. A critical alert nobody acknowledges within 15 minutes also goes to the nearest administrators who set how they are reached on the **On call** page.

## When the alert fires

The message names the check, the job, its value and the server with its site:

```
Critical: veeam_agent_job_status SystemBackup is 2 on web-1 (paris)
Warning: veeam_agent_job_success_age_seconds SystemBackup is 100800 on web-1 (paris)
Critical: veeam_agent_up is 0 on web-1 (paris)
```

When a job's status is 2, its `error` label gives the command that shows why, like ``the session failed: `veeamconfig session log --id {...}` shows why``. When `veeam_agent_up` is 0, its `reason` label says why, and its `error` label gives the details:

| `reason` | What to check |
| --- | --- |
| `permission` | The agent's user is not in the `veeam` group, or the agent was not restarted after: see above |
| `not_installed` | `veeamconfig` is in neither `/usr/bin` nor `/usr/local/bin`: Veeam Agent for Linux is not installed |
| `timeout` | No answer in 2 minutes |
| `protocol` | `veeamconfig` failed, with its message, or printed a table the check does not know |

Click **"Acknowledge"** on the alert's page, then check:

1. **The last sessions:** `sudo veeamconfig session list --7` lists those of the last 7 days.
2. **Why one failed:** `sudo veeamconfig session log --id {...}`, with the ID the `error` label gives.
3. **The repository:** `sudo veeamconfig repository list`; a disk that is unmounted or full, or a network share whose password changed.
4. **The service:** `systemctl status veeamservice`. While it is stopped, no scheduled backup runs and nothing fails: only the age alert tells.

## Not using MonitorFlow yet?

MonitorFlow is free and open source. Install the central server on a Linux machine with one line:

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Then open **Settings › Add servers** in the web interface and paste the command it shows on each server. See [Installing the server](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) and [Installing the agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md).
