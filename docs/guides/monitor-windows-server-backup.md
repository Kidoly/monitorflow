---
title: "How to monitor Windows Server Backup"
description: "Know whether the last Windows Server Backup run succeeded, when the server was last backed up and how long it took, and get alerted when a backup fails or is too old, with MonitorFlow's ready-made windows_backup check."
slug: monitor-windows-server-backup
lang: en
translation: surveiller-windows-server-backup
---

# How to monitor Windows Server Backup

Windows Server Backup fails quietly. The backup disk was swapped for one that is not formatted for it, the network share's password changed, the target filled up, the schedule disappeared with a reinstall: the only trace is a line in the backup console or the event log, which nobody opens until a restore. MonitorFlow asks Windows Server Backup itself every 10 minutes and tells you when the last backup failed or is too old.

## Why it matters

Windows Server Backup sends no email and raises no alert of its own. A failed backup shows in its console, in **Event Viewer**, and nowhere else. A missing one shows nowhere at all: when the schedule is gone or the task that runs `wbadmin` stopped, nothing fails. What matters is what Windows keeps in its backup summary: the time of the last backup, its result, and the time of the last one that succeeded.

## What MonitorFlow checks

### The windows_backup check

The **"Windows Server Backup"** entry of the catalogue (an **"Application check"**, under **"Backups"**) works on Windows Server 2012 and later with the Windows Server Backup feature installed. Every 10 minutes, the agent runs a script built into it, the same on every server, with nothing to fill in:

```
Get-WBSummary
Get-WBPolicy
Get-WBJob -Previous 1
```

It never parses a log or the event log. The server's backup is one **backup job**, named `scheduled`: its last run and last success come from the summary, its duration from the last backup operation. Backups that `wbadmin start backup` runs from a scheduled task count as the same job, as Windows counts them in the same summary. The label `repository` names where the last backup went: `E:`, `\\nas\backups`, or a volume like `\\?\Volume{...}` for a dedicated backup disk.

Metrics are named after the check, `windows_backup` by default:

| Metric | What it is |
| --- | --- |
| `monitorflow_windows_backup_up` | 1 when Windows Server Backup answered; 0 with labels `reason` and `error` |
| `monitorflow_windows_backup_jobs` | 1, or 0 on a server with no schedule that never ran a backup |
| `monitorflow_windows_backup_job_status` | 0: the last backup succeeded; 2: it failed, label `error` with Windows' message |
| `monitorflow_windows_backup_job_success_age_seconds` | Seconds since the last backup that succeeded |
| `monitorflow_windows_backup_job_duration_seconds` | How long the last backup took, when Windows still has its operation |

Windows Server Backup says neither how much a backup wrote nor that it ended with warnings: there is no `job_written_bytes`, and the status is 0 or 2.

With **"Add the recommended alerts"** on, these alerts come with it:

| Metric | Warning | Critical | For |
| --- | --- | --- | --- |
| `monitorflow_windows_backup_up` (Windows Server Backup answers) | None | Under 1 | 30 minutes |
| `monitorflow_windows_backup_job_success_age_seconds` | Over 93,600 (26 hours) | Over 180,000 (50 hours) | At once |
| `monitorflow_windows_backup_job_status` | 1 or more | 2 | At once |
| `monitorflow_windows_backup_job_status`, no data | After 1 day | None | |

The age alert suits a backup that runs once a day: a night missed gives a warning, two give a critical alert. The status alert is critical as soon as the last backup failed, and resolves with the next one that succeeds.

**A server with no backup at all** has no job: `jobs` is 0 and no backup alert can fire. After adding the check, look at its row on the **Sensors** tab: it should say when the last backup succeeded.

## Give the agent access

Windows Server Backup answers only Administrators and **Backup Operators**, and has no read-only role. Add the agent's account to Backup Operators, in PowerShell as an administrator, then restart the agent:

```powershell
Add-LocalGroupMember -SID S-1-5-32-551 -Member "NT SERVICE\MonitorFlowAgent"
Restart-Service MonitorFlowAgent
```

`S-1-5-32-551` is Backup Operators on every Windows, whatever its language ("Opérateurs de sauvegarde" in French).

Know what this gives: Backup Operators may read and restore any file of the server, past its permissions, which is how backup programs work. The agent does not use that: it only runs its fixed script, which reads the summary and changes nothing, and takes no command from the server for it. If that is too much for a server, leave the check off it.

## Set it up

1. Open **Fleet**, click the Windows server, and stay on its **Sensors** tab.
2. Click **"Add a check"** and type `windows backup` in **"Find a check"**.
3. Pick **"Windows Server Backup"**, the **"Application check"**.
4. Leave **"Add the recommended alerts"** on, then click **"Add check"**.

The check runs every 10 minutes, with 2 minutes to answer.

### Through the API

```json
POST /api/v1/servers/{id}/sensor_configs
{
  "kind": "windows_backup",
  "interval_ms": 600000,
  "timeout_ms": 120000,
  "params": {},
  "default_alerts": true
}
```

`GET /api/v1/check-templates` lists every metric and alert of each kind.

## Change the alert

The recommended alerts are ordinary alerts, one per metric. To give a weekly backup a longer delay, change the age alert of its check: open it from its incident, click **"Edit"**, and set **"Warning at"** and **"Critical at"** in seconds, like 691,200 and 1,296,000 (8 days and 15 days). Through the API, add an alert with the job's name as instance:

```json
POST /api/v1/servers/{id}/thresholds
{
  "metric": "monitorflow_windows_backup_job_success_age_seconds",
  "instance": "scheduled",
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
Critical: windows_backup_job_status scheduled is 2 on fs-1 (paris)
Warning: windows_backup_job_success_age_seconds scheduled is 100800 on fs-1 (paris)
Critical: windows_backup_up is 0 on fs-1 (paris)
```

When `windows_backup_up` is 0, its `reason` label says why, and its `error` label gives Windows' own words:

| `reason` | What to check |
| --- | --- |
| `permission` | The agent's account is not in Backup Operators, or the agent was not restarted after: see above |
| `not_installed` | The Windows Server Backup feature is not installed: `Install-WindowsFeature Windows-Server-Backup` adds it |
| `connect` | Windows Server Backup did not answer, like its engine service that could not start |
| `timeout` | No answer in 2 minutes |
| `protocol` | The script could not run, or printed something it should not |

Click **"Acknowledge"** on the alert's page, then check:

1. **The last runs:** `Get-WBJob -Previous 3` in PowerShell, or `wbadmin get versions`, and the **Windows Server Backup** console's messages.
2. **The event log:** **Applications and Services Logs › Microsoft › Windows › Backup › Operational** gives each run's errors.
3. **The target:** a backup disk that is full, missing or replaced, or a network share whose password changed.
4. **The schedule:** `Get-WBPolicy` shows it; empty after a reinstall until it is set again.

## Not using MonitorFlow yet?

MonitorFlow is free and open source. Install the central server on a Linux machine with one line:

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Then open **Settings › Add servers** in the web interface and paste the command it shows on each server. See [Installing the server](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) and [Installing the agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md).
