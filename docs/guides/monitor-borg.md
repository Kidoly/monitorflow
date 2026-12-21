---
title: "How to monitor Borg backups"
description: "Know whether the last Borg backup finished, when it last succeeded, how long it took and what it added, and get alerted when a backup stops halfway or is too old, with MonitorFlow's ready-made borg check."
slug: monitor-borg
lang: en
translation: surveiller-borg
---

# How to monitor Borg backups

A backup nobody watches fails quietly. The passphrase changed, the storage box is full, the SSH key was rotated, the timer was turned off after a migration: Borg stops writing archives, and you find out the day you need to restore. MonitorFlow reads the repository itself every 10 minutes, and tells you when the last backup stopped halfway or is too old.

## Why it matters

Borg writes an archive only when a backup finishes. A run that stops after a while leaves a checkpoint archive (`web-1-2026-12-22.checkpoint`), and one that fails at once leaves nothing. Checking that `borg create` or borgmatic exits with 0 is not enough either: the timer may not run at all. What matters is in the repository: the time of the last complete archive, and whether a checkpoint came after it.

## What MonitorFlow checks

### The borg check

The **"Borg backups"** entry of the catalogue (an **"Application check"**, under **"Backups"**) works with BorgBackup 1.2 to 1.4 on a Linux server, and with repositories that borgmatic or Vorta write. One check watches one **backup job**: a whole repository, or the series of archives whose names match **"Archives"**, like `web-1-*` in a repository several servers share. Every 10 minutes, the agent runs the `borg` program installed on the server:

```
borg list --json --bypass-lock --consider-checkpoints --last 50
borg info --json --bypass-lock ::<the newest complete archive>
```

It never parses a log. From the newest complete archive it reads when it ended, how long it took, and its deduplicated size: what it added to the repository. A checkpoint newer than that archive means the last run stopped before its end, once the checkpoint is over an hour old: a run still going writes one every 30 minutes and replaces the last.

Metrics are named after the check. The form names it after its series, or else the last folder of its repository: `web-1-*` gives `borg_web_1`, and these metrics, with the job as instance:

| Metric | What it is |
| --- | --- |
| `monitorflow_borg_web_1_up` | 1 when borg opened the repository; 0 with labels `reason` and `error` |
| `monitorflow_borg_web_1_jobs` | 1: the check watches one job |
| `monitorflow_borg_web_1_job_status` | 0: the last run finished; 2: it stopped before its end, label `error` naming its checkpoint |
| `monitorflow_borg_web_1_job_success_age_seconds` | Seconds since the newest complete archive ended |
| `monitorflow_borg_web_1_job_duration_seconds` | How long that backup took |
| `monitorflow_borg_web_1_job_written_bytes` | What that backup added to the repository, after deduplication and compression |

With **"Add the recommended alerts"** on, these alerts come with it:

| Metric | Warning | Critical | For |
| --- | --- | --- | --- |
| `monitorflow_borg_web_1_up` (borg opens the repository) | None | Under 1 | 30 minutes |
| `monitorflow_borg_web_1_job_success_age_seconds` | Over 93,600 (26 hours) | Over 180,000 (50 hours) | At once |
| `monitorflow_borg_web_1_job_status` | 1 or more | 2 | At once |
| `monitorflow_borg_web_1_job_status`, no data | After 1 day | None | |

The age alert suits a backup that runs once a day: a night missed gives a warning, two give a critical alert. The status alert is critical as soon as a run is seen to have stopped halfway. The no-data alert fires when the job writes nothing for a day: every archive of the series was pruned, or the series changed name.

### A run that fails at once

A run that fails before its first checkpoint, like a wrong passphrase or a full disk at the start, leaves nothing in the repository: the age alert fires, the next day. To know at once, watch the unit that runs the backup, like `borgmatic.service` or `borg-backup.service`, as "The failed run itself" in [How to monitor restic backups](monitor-restic.md) explains: the **"A service is running"** check without its usual alert, and an alert on its `failed` metric.

## Give it access to the repository

The agent runs borg as its own user, `monitorflow`, whose home is `/var/lib/monitorflow/agent`, with an empty environment apart from `PATH`, `LC_ALL=C` and borg's own variables. It reads with the repository's lock bypassed, so it never writes to the repository and reads while a backup runs.

1. **Install borg** in `/usr/bin` (from your distribution's packages) or `/usr/local/bin`. The agent runs only a `borg` owned by root and not writable by others, like a script.
2. **Access to the repository:**
   - **A local folder:** the `monitorflow` user needs to read it: for example `setfacl -R -m u:monitorflow:rX /srv/borg` and `setfacl -R -d -m u:monitorflow:rX /srv/borg` for the files borg writes later.
   - **Over SSH:** an SSH key of the `monitorflow` user, with the repository server's host key in its `known_hosts`: without a known host key, ssh refuses to connect, as nobody can answer its question. On the repository server, restrict that key in `authorized_keys`: `command="borg serve --append-only --restrict-to-repository /srv/borg/web-1",restrict ssh-ed25519 AAAA...`. Borg 1.x has no read-only mode: `--append-only` keeps this key from deleting or changing archives. BorgBase lets you mark a key append-only in its settings.
3. **The passphrase.** A Borg repository has one passphrase, which opens every file of every backup in it: the check keeps it sealed, and nothing else on the server needs it. An unencrypted repository has none: leave **"Passphrase"** empty.
4. **The key, with `keyfile` encryption only.** The key is then on the server that backs up, not in the repository: give the agent's user a copy with `borg key export /srv/borg | sudo -u monitorflow borg key import /srv/borg -`. With `repokey` (the default), there is nothing to do.

If the server's agent has port targets (`sensors.port_targets` in `agent.toml`), the host and port of an SSH repository must be among them.

**Borg's cache.** `borg info` needs borg's cache, which borg keeps in the agent's home (`.cache/borg`) and builds on the first read. For a large remote repository that can take longer than the check's 2 minutes: build it once by hand, and the check then only updates it:

```sh
sudo -u monitorflow env BORG_PASSPHRASE='…' borg info --bypass-lock ssh://backup@nas.example.com/./borg
```

## Set it up

1. Open **Fleet**, click the server that backs up, and stay on its **Sensors** tab.
2. Click **"Add a check"** and type `borg` in **"Find a check"**.
3. Pick **"Borg backups"**, the **"Application check"**.
4. In **"Repository"**, write the repository as borg takes it: `/srv/borg`, `ssh://backup@nas.example.com/./web-1`, `backup@nas.example.com:web-1`, or `ssh://u123456@u123456.your-storagebox.de:23/./backups/web-1`. Enter its passphrase in **"Passphrase"**.
5. When several servers or jobs share the repository, write the names of this job's archives under **"More options"**, in **"Archives"**: `web-1-*` for borgmatic's `{hostname}-{now}` names. Add one check per series.
6. Leave **"Add the recommended alerts"** on, then click **"Add check"**.

The passphrase is kept sealed on the central server, encrypted like its other secrets. It is never shown again, never written to a log, and the API only says whether it is set. Through the API, an update that changes `repository` must carry the passphrase again, so a kept passphrase never goes to another repository.

The check runs every 10 minutes, with 2 minutes to answer.

### Through the API

```json
POST /api/v1/servers/{id}/sensor_configs
{
  "kind": "borg",
  "name": "borg_web_1",
  "interval_ms": 600000,
  "timeout_ms": 120000,
  "params": {
    "repository": "ssh://backup@nas.example.com/./borg",
    "password": "the-repository-passphrase",
    "glob": "web-1-*"
  },
  "default_alerts": true
}
```

Each check on a server needs a name of its own. `GET /api/v1/check-templates` lists every metric and alert of each kind.

## Change the alert

The recommended alerts are ordinary alerts, one per metric. To give a weekly backup a longer delay, change the age alert of its check: open it from its incident, click **"Edit"**, and set **"Warning at"** and **"Critical at"** in seconds, like 691,200 and 1,296,000 (8 days and 15 days). Through the API, add an alert with the job's name as instance, as the alert shows it:

```json
POST /api/v1/servers/{id}/thresholds
{
  "metric": "monitorflow_borg_web_1_job_success_age_seconds",
  "instance": "web-1-*",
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
Critical: borg_web_1_job_status web-1-* is 2 on backup-1 (paris)
Warning: borg_web_1_job_success_age_seconds web-1-* is 100800 on backup-1 (paris)
Critical: borg_web_1_up is 0 on backup-1 (paris)
```

When `borg_web_1_up` is 0, its `reason` label says why, and its `error` label gives borg's own words, the passphrase never included:

| `reason` | What to check |
| --- | --- |
| `not_installed` | No `borg` in `/usr/bin` or `/usr/local/bin` |
| `permission` | The `borg` program belongs to another user or others can change it, or the `monitorflow` user cannot read the repository or write its own cache (`Permission denied`) |
| `login` | Wrong passphrase (`passphrase supplied in BORG_PASSPHRASE ... is incorrect`), or no key for a `keyfile` repository (`No key file for repository`) |
| `connect` | borg could not open the repository: wrong path, `Repository ... does not exist`, server unreachable, SSH key refused or host key unknown |
| `timeout` | No answer in 2 minutes: a slow link, or borg building its cache for the first time |

Click **"Acknowledge"** on the alert's page, then check:

1. **The last runs:** `systemctl list-timers` shows when the backup timer last ran and runs next, `journalctl -u borgmatic -n 50` what it said.
2. **The repository as the agent sees it:** `sudo -u monitorflow env BORG_PASSPHRASE='…' borg list --bypass-lock --consider-checkpoints --last 3 ssh://backup@nas.example.com/./borg`.
3. **Space:** `df -h` on the repository's disk, or the storage box's quota.
4. **A lock left by a crashed run** stops the next backups, not the check: `borg break-lock` removes it, once no backup runs. `borg prune` removes old checkpoints.

## Not using MonitorFlow yet?

MonitorFlow is free and open source. Install the central server on a Linux machine with one line:

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Then open **Settings › Add servers** in the web interface and paste the command it shows on each server. See [Installing the server](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) and [Installing the agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md).
