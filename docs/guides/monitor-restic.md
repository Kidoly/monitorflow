---
title: "How to monitor restic backups"
description: "Know for each restic backup job when it last succeeded, how long it took and what it added, and get alerted when a backup is too old or stops, with MonitorFlow's ready-made restic check."
slug: monitor-restic
lang: en
translation: surveiller-restic
---

# How to monitor restic backups

A backup nobody watches fails quietly. The password changed, the disk filled up, the bucket's key expired, the timer was turned off after a migration: restic stops writing snapshots, and you find out the day you need to restore. MonitorFlow reads the repository itself every 10 minutes, and tells you when a job's last backup is too old.

## Why it matters

restic writes a snapshot only when a backup succeeds. A run that fails leaves nothing behind, so the repository shows no error, only a last snapshot that gets older. Checking that the backup program exits with 0 is not enough either: the timer may not run at all, or back up the wrong folder. What matters is in the repository: for each job, the time of its last snapshot.

## What MonitorFlow checks

### The restic check

The **"restic backups"** entry of the catalogue (an **"Application check"**, under **"Backups"**) works with restic 0.14 or later on a Linux server. Every 10 minutes, the agent runs the `restic` program installed on the server:

```
restic snapshots --json --no-lock --no-cache --latest 1 --group-by host,paths
```

It never parses a log. Each group of snapshots is a **backup job**: the snapshots of one server and the same folders, like `web-1:/etc,/home`. Tags are added when a group has them. For each job's latest snapshot it reads:

- when it ended, so how old the last success is;
- how long it took, and what it added to the repository, from restic 0.17 on (older versions do not record them).

Metrics are named after the check, one per job with the job as instance:

| Metric | What it is |
| --- | --- |
| `monitorflow_restic_up` | 1 when restic opened the repository; 0 with labels `reason` and `error` |
| `monitorflow_restic_jobs` | How many jobs the repository holds |
| `monitorflow_restic_job_status` | 0: the last snapshot is there (restic records only successes) |
| `monitorflow_restic_job_success_age_seconds` | Seconds since the job's last snapshot ended |
| `monitorflow_restic_job_duration_seconds` | How long the job's last backup took |
| `monitorflow_restic_job_written_bytes` | What the job's last backup added to the repository, compressed |

With **"Add the recommended alerts"** on, these alerts come with it:

| Metric | Warning | Critical | For |
| --- | --- | --- | --- |
| `monitorflow_restic_up` (restic opens the repository) | None | Under 1 | 30 minutes |
| `monitorflow_restic_job_success_age_seconds` | Over 93,600 (26 hours) | Over 180,000 (50 hours) | At once |
| `monitorflow_restic_job_status` | 1 or more | 2 | At once |
| `monitorflow_restic_job_status`, no data | After 1 day | None | |

The age alert suits a backup that runs once a day: a night missed gives a warning, two give a critical alert. The `job_status` alert is shared with the other backup tools, which record failed runs; with restic it stays quiet. The no-data alert fires when a job that was seen writes nothing for a day: its snapshots were all forgotten, or the group changed name. When you remove a job on purpose, turn its no-data alert off for that job (see below).

### The failed run itself

Since a failed run leaves no snapshot, the age alert is the one that fires, the next day. To know at once, watch the unit that runs the backup. With a systemd timer, the unit is a service like `restic-backup.service`, inactive between runs, so its usual "running" alert does not fit:

1. Add the **"A service is running"** check with the unit's name in **"Service"**, and turn off **"Raise a critical alert when it fails"**.
2. Add an alert on its `failed` metric through the API, critical as soon as the last run failed:

```json
POST /api/v1/servers/{id}/thresholds
{ "metric": "monitorflow_service_restic_backup_failed", "comparison": ">=", "critical": 1 }
```

With cron instead of systemd, see [How to monitor cron and scheduled jobs on Linux](monitor-cron.md).

## Give it a key and read-only access

The agent runs restic as its own user, `monitorflow`, with an empty environment apart from `PATH`, `LC_ALL=C` and restic's own variables. It reads the snapshots only and never writes to the repository.

1. **Install restic** in `/usr/bin` (from your distribution's packages) or `/usr/local/bin`. The agent runs only a `restic` owned by root and not writable by others, like a script.
2. **Give MonitorFlow its own key**, so you can remove it alone later, without changing your backups' password:

   ```sh
   restic -r /srv/restic key add
   ```

   restic asks for an existing password, then the new one: enter the new one in the check.
3. **Give it access to the storage:**
   - **A local folder:** the `monitorflow` user needs to read it: for example `setfacl -R -m u:monitorflow:rX /srv/restic` and `setfacl -R -d -m u:monitorflow:rX /srv/restic` for the files restic writes later.
   - **`sftp:`**: an SSH key of the `monitorflow` user (its home is `/var/lib/monitorflow/agent`), with the server's host key in its `known_hosts`. Without a known host key, ssh refuses to connect.
   - **`s3:`**: an access key with `s3:GetObject` and `s3:ListBucket` on the bucket, and nothing else.
   - **`b2:`**: an application key with read rights on the bucket.
   - **`azure:`**: the storage account's name and a key. An account key can write: prefer a storage account that holds only the backups.
   - **`rest:`**: a user of rest-server. rest-server's `--append-only` mode does not stop reads; with `--private-repos`, the user must be the repository's.

   The storage account goes in **"Storage account"**, its secret in **"Storage key"**, both under **"More options"**. The agent gives them to restic as `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`, `B2_ACCOUNT_ID` and `B2_ACCOUNT_KEY`, `AZURE_ACCOUNT_NAME` and `AZURE_ACCOUNT_KEY`, or `RESTIC_REST_USERNAME` and `RESTIC_REST_PASSWORD`.

`rclone:`, `gs:` and `swift:` repositories are refused: rclone's settings can name a program to run, and the others take their credentials from a file or several variables.

If the server's agent has port targets (`sensors.port_targets` in `agent.toml`), the host of an `sftp:`, `rest:` or `s3:` repository must be among them. `b2:` and `azure:` are refused there, as their addresses belong to their provider.

## Set it up

1. Open **Fleet**, click the server that holds the repository or its credentials, and stay on its **Sensors** tab.
2. Click **"Add a check"** and type `restic` in **"Find a check"**.
3. Pick **"restic backups"**, the **"Application check"**.
4. In **"Repository"**, write the repository as restic writes it: `/srv/restic`, `sftp:backup@nas:/srv/restic`, `s3:s3.amazonaws.com/my-backups`, `b2:my-backups:servers`. Enter MonitorFlow's key in **"Password"**, and the storage's credentials under **"More options"** if it needs them.
5. Leave **"Add the recommended alerts"** on, then click **"Add check"**.

The password and the storage key are kept sealed on the central server, encrypted like its other secrets. They are never shown again, never written to a log, and the API only says whether they are set. Through the API, an update that changes `repository` must carry the password again, so a kept password never goes to another repository.

The check runs every 10 minutes, with 2 minutes to answer: a repository on a slow link can take a few seconds to list.

**"One job per"**, under **"More options"**, says which snapshots make a job: **"Server and folders"** by default, as `restic forget` groups them. Choose **"Server"** when each server backs up different folders over time, or **"Server, folders and tags"** when tags tell jobs apart.

### Through the API

```json
POST /api/v1/servers/{id}/sensor_configs
{
  "kind": "restic",
  "interval_ms": 600000,
  "timeout_ms": 120000,
  "params": {
    "repository": "s3:s3.amazonaws.com/my-backups",
    "password": "the-key-made-for-monitorflow",
    "storage_user": "AKIA...",
    "storage_key": "the-secret-access-key"
  },
  "default_alerts": true
}
```

`GET /api/v1/check-templates` lists every metric and alert of each kind.

## Change the alert

The recommended alerts are ordinary alerts, one per metric, for every job. To give one job a longer delay, like a weekly backup, add an alert on that job alone: the same metric with the job's name as instance, as the alert shows it.

```json
POST /api/v1/servers/{id}/thresholds
{
  "metric": "monitorflow_restic_job_success_age_seconds",
  "instance": "nas:/srv/archive",
  "comparison": ">",
  "warning": 691200,
  "critical": 1296000
}
```

That is 8 days and 15 days. The same with `"kind": "nodata"` and `"enabled": false` on `monitorflow_restic_job_status` turns off the no-data alert of a job you removed on purpose. To change the delay for every job, open the alert from its incident, click **"Edit"**, and set **"Warning at"** and **"Critical at"** in seconds; **"Apply to"** chooses this server or every server of the site.

## Where the alert goes

Alerts show at once in **Monitoring › Incidents**. To be told, add a channel under **Settings › Notifications**: email, a webhook, or Slack, Teams or Discord, for everything, one customer or one site. A critical alert nobody acknowledges within 15 minutes also goes to the nearest administrators who set how they are reached on the **On call** page.

## When the alert fires

The message names the check, the job, its value and the server with its site:

```
Warning: restic_job_success_age_seconds web-1:/etc,/home is 100800 on backup-1 (paris)
Critical: restic_up is 0 on backup-1 (paris)
```

When `restic_up` is 0, its `reason` label says why, and its `error` label gives restic's own words, the password never included:

| `reason` | What to check |
| --- | --- |
| `not_installed` | No `restic` in `/usr/bin` or `/usr/local/bin` |
| `permission` | The `restic` program belongs to another user or others can change it, or the `monitorflow` user cannot read the repository (`permission denied`, `access denied`) |
| `login` | Wrong password (`wrong password or no key found`): the key was removed, or another password was entered |
| `connect` | restic could not open the repository: wrong path or address, storage unreachable, bucket missing, credentials refused |
| `timeout` | No answer in 2 minutes: a slow link, or a storage that does not answer |

Click **"Acknowledge"** on the alert's page, then check:

1. **The last runs:** `systemctl list-timers` shows when the backup timer last ran and runs next, `journalctl -u restic-backup -n 50` what it said.
2. **The repository as the agent sees it:** `sudo -u monitorflow env RESTIC_PASSWORD='…' restic -r /srv/restic snapshots --latest 1`.
3. **Space:** `df -h` on a local or sftp repository, the bucket's quota on a cloud one.
4. **A lock left by a crashed run** stops the next backups, not the check: `restic unlock` removes stale locks.

## Not using MonitorFlow yet?

MonitorFlow is free and open source. Install the central server on a Linux machine with one line:

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Then open **Settings › Add servers** in the web interface and paste the command it shows on each server. See [Installing the server](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) and [Installing the agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md).
