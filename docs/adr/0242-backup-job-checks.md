# ADR-0242: Backup job checks

Date: 2026-12-21
Status: accepted; extends ADR-0183 (ready-made application checks), ADR-0150 (sealed check secrets), ADR-0153 (a no-data rule among the default alerts) and ADR-0146 (what the importer moves)

## Context

The first question a managed service provider asks each morning is whether last night's backups worked. MonitorFlow could not answer it. The cron guide shows a script that alerts when no file in a folder is newer than 26 hours: one status for the whole server, nothing about which job failed, how long it ran or how much it wrote, and a script to copy onto every host. People moving from PRTG or Zabbix had Veeam sensors there that the importer marked "cannot be moved".

The owner asks, for each backup job: did its last run succeed, when was its last success, how long did it take and how much did it write. An alert opens when the last run failed or when the last success is too old, with a delay that can differ per job, and missing data must not look like a success. The first tools are Veeam Backup & Replication and Veeam Agent, Windows Server Backup, Proxmox Backup Server, restic and borg. The state is read from the tool itself (its API, its PowerShell module, `restic snapshots --json`, `borg list --json`), never by reading its log files. Accounts are read-only and secrets are sealed per check (ADR-0150).

Before adding kinds of check, the owner asked whether what exists is enough: catalogue entries over the script and PowerShell checks (ADR-0024, ADR-0048, ADR-0057), check plugins (ADR-0103), or kinds of `monitorflow-apps` (ADR-0183). The lightest one that gives each job's state without the administrator writing a script wins.

## Decision

### Kinds of application check, not scripts or plugins

**Catalogue entries over the script check** would add no agent code, but they cannot meet the goal:

- The central server cannot send a script to an agent: it names a file that the host's administrator installed (ADR-0024). Every host would need the script copied, made executable, and updated by hand when it changes; on Windows, its folder first needs an explicit ACL (ADR-0048). The administrator would not write the script, but would install and maintain it on every host.
- A script writes `name=value` gauges for its own configured instance only. One check row would be one job, so a Veeam server with forty jobs would need forty rows, each added by hand and missed when a job is added. Giving scripts instances changes the output contract of every script.
- No secret reaches a script. Arguments are plain words, refused unless the host allows them (ADR-0112) and shown to operators. restic and borg need the repository's password, which would then sit in a file on each host, outside the sealed secrets of ADR-0150.

**A check plugin** runs in a WebAssembly sandbox whose only capability is HTTP, and plugin checks have no secret settings in their first version (ADR-0103). It cannot run `restic`, `borg` or PowerShell, and it could read Proxmox Backup Server's or Veeam's REST API only without their password.

**A kind of `monitorflow-apps`** has everything the goal needs already: a password or token sealed per check and given only to whoever runs it (ADR-0150, ADR-0183), templates with metrics and default alerts added in the check's transaction, one row per instance on the Sensors tab (ADR-0235), the agent or a probe as the place it runs, with `sensors.port_targets` and the central server's refusal of link-local addresses, the form's "Add the recommended alerts" switch, and the importer's mapping to kinds. A new tool is one module, its template, its form fields and its guide: no new route, table or protocol message.

So each tool becomes a kind of application check. What it costs:

- Agent code per tool, kept up to date when a tool changes what it prints or answers. Each kind reads the tool's documented JSON, API or module, and its tests read answers captured from the real tool, so a change shows in a test rather than in production.
- An agent older than the kind refuses it as unknown, which shows in the acknowledgement as for any new kind (ADR-0150); the check runs once the agent is updated.
- Tests against the real tools need them installed: restic, borg and Proxmox Backup Server run in containers in a script like `scripts/apps-test.sh`, outside CI; Windows Server Backup and Veeam are tested against captured answers and a fake API only.

One kind per tool rather than one kind `backup` with a `tool` parameter: where a check may run (an agent, a probe, Windows only) is decided per kind everywhere (the agent's registry, the probe's kinds, the API, the form), and each tool's parameters differ. The kinds share their metrics and alerts instead.

| Kind | Tool | Runs on | Reads |
| --- | --- | --- | --- |
| `restic` | restic 0.14 or later | The agent of a Linux server | `restic snapshots --json --no-lock` |
| `borg` | BorgBackup 1.2 to 1.4 | The agent of a Linux server | `borg list --json`, then `borg info --json` of the last complete archive |
| `pbs` | Proxmox Backup Server 3 or later | A probe: the central server or a relay | Its REST API with an API token |
| `windows_backup` | Windows Server Backup | The agent of a Windows server | The `WindowsServerBackup` PowerShell module |
| `veeam` | Veeam Backup & Replication 12 or later, and the Veeam Agent jobs it manages | The agent of the backup server, or a probe | Its REST API (port 9419) with a read-only account |
| `veeam_agent` | Veeam Agent for Linux, standalone | The agent of a Linux server | `veeamconfig job list`, `session list` and `session info` |

### One job model for every tool

Each kind reads its tool into a list of jobs, and shared code (`crates/apps/src/backup.rs`) turns them into samples, so every backup check has the same metrics, units, labels and alerts. A **job** is what the tool runs again and again and what a person thinks of as "the backup of X": a Veeam job, the scheduled backup of Windows Server Backup, a backup group of Proxmox Backup Server (`vm/100` in a datastore) and its sync and verify jobs, a restic host and its paths, a borg repository.

Metrics, prefixed with the check's name as for every kind (ADR-0015), so `monitorflow_restic_job_status` for a check named `restic`:

| Metric | Instance | Value |
| --- | --- | --- |
| `up` | None | 1 when the tool answered with the account given; 0 with labels `reason` (`connect`, `timeout`, `tls`, `login`, `permission`, `protocol`, or `not_installed` for a program or module missing on the host) and `error` |
| `response_seconds` | None | How long reading the tool took |
| `jobs` | None | Jobs read, including those that never ran |
| `job_status` | The job | The result of its last finished run: 0 succeeded, 1 succeeded with warnings, 2 failed. Label `error` with the tool's message for 1 and 2, cut to 200 bytes |
| `job_success_age_seconds` | The job | Seconds since the end of its last run that succeeded, with or without warnings |
| `job_duration_seconds` | The job | How long its last finished run took |
| `job_written_bytes` | The job | What its last successful run added to the backup, as the tool counts it; absent when the tool does not say |

Instances are the job's name as the tool shows it, made unique within the check: a reader of the Sensors tab recognizes "Job nightly-vms", not an ID. Renaming a job starts new series; the old one stops, which the no-data rule below reports. Labels carry what helps in an incident without changing the series: the job's kind (`type`, as Veeam names it), its target (`repository`, `datastore`).

**A run that is still going** does not change the job's samples: they describe the last finished run, so a long backup does not flip its job to failed or hide the previous result. A failure is a sample, not a sensor error, as for the other application kinds: a tool that cannot be read writes `up 0` and alerts.

**A job that never finished a run** counts in `jobs` and writes nothing else until its first run ends: it has no result and no success to measure from. Its row appears on the Sensors tab then. The tools themselves show jobs that never ran; MonitorFlow does not guess when a run was due.

**What "written" means** depends on what the tool reports, and the guide of each tool says it: the data a restic snapshot added (`data_added_packed`, restic 0.17 or later), the deduplicated size of a borg archive, the transferred size of a Veeam session, the size of a Proxmox Backup Server snapshot. A tool that does not report it leaves the metric out rather than guessing.

### Default alerts

Every backup kind's template has the same alerts, added with "Add the recommended alerts" as ordinary thresholds named after the check (ADR-0183):

| Metric | Warning | Critical | For |
| --- | --- | --- | --- |
| `up` | None | Under 1 | 30 minutes |
| `job_status` | 1 or more (warnings) | 2 (failed) | At once |
| `job_success_age_seconds` | Over 26 hours | Over 50 hours | At once |
| `job_status`, no data (ADR-0153) | After 1 day | None | |

- **The last run failed**: the incident opens at the first collection that sees the failure and resolves at the first success, as the job's status stays until its next run.
- **The last success is too old**: 26 hours leaves a nightly job two hours of slack, and 50 hours is two nights missed. A weekly job, or one every hour, gets its own delay on its own row: the job's page edits its thresholds for "this job only", every job of the check, or the site, as a container's are (ADR-0235). The age is the check's primary metric, so the row shows "last success 3 h ago" and its rule, and a failed run's incident shows on the same row.
- **No data**: the tool not answering is `up 0` (30 minutes, about three collections, so a reboot of the backup server does not wake anyone). A job that stops reporting while its check still reads the tool (deleted, renamed, or no longer visible to the account) opens a warning after a day, long after `up` has said so if the whole tool is unreadable. A job deleted on purpose leaves that incident to be resolved by hand (ADR-0225). A check that stops running altogether is the agent's or probe's offline incident, or shows as refused in the acknowledgement.

`Alert` of `templates` gains `kind` (`value` by default, or `nodata`), and `GET /api/check-templates` returns it; the server writes the threshold's kind with it (ADR-0153). It is additive.

Backup checks run **every 10 minutes** with a **2-minute timeout** by default, set by the form and by `GET /api/check-templates` (`interval_ms`, `timeout_ms`, additive, in milliseconds as the check routes take them): a backup runs once a day or once an hour, listing a remote repository costs requests, and some tools take seconds to answer.

### Each tool

**restic.** Parameters: `repository` (a local path, or `sftp:`, `rest:`, `s3:`, `b2:` or `azure:`; `rclone:` is refused, as rclone's connection strings can name a program to run, and so are `gs:` and `swift:`, whose credentials are a file or several variables), `password` (sealed), the storage's credentials as `storage_user` and `storage_key` (sealed with the password), which the agent gives restic as the backend's own variables (`RESTIC_REST_USERNAME` and `RESTIC_REST_PASSWORD`, `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`, `B2_ACCOUNT_ID` and `B2_ACCOUNT_KEY`, `AZURE_ACCOUNT_NAME` and `AZURE_ACCOUNT_KEY`), and `group_by` (`host,paths`, restic's own default for `forget`). The agent runs `restic snapshots --json --no-lock --no-cache --latest 1` grouped by `group_by`, and reads each group's latest snapshot: its time, and from restic 0.17 on, its `summary` (`backup_start`, `backup_end`, `data_added_packed`). The instance is the group (`web-1:/etc,/home`). restic records successes only: a run that fails leaves no snapshot, so a failure shows as a last success too old, not as `job_status 2`. The guide adds the existing `systemd` check on the backup's own unit, whose `failed` metric reports the failed run itself. The guide creates a key of MonitorFlow's own (`restic key add`), so it can be removed alone, and read-only backend credentials where the backend has them (an S3 policy with `s3:GetObject` and `s3:ListBucket`, a B2 key with read rights). `--no-lock` lets the check read while a backup runs and with read-only credentials, and `--no-cache` keeps nothing on the host: restic reads the snapshot files only, a few kilobytes each.

**borg.** Parameters: `repository` (a local path, `ssh://user@host:port/path` or `user@host:path`), `password` (the passphrase, sealed; empty for an unencrypted repository) and `glob` (`--glob-archives`, to watch one series of archives of a shared repository). One check is one job: the repository, or the series `glob` selects. The agent runs `borg list --json --consider-checkpoints` with the repository's lock bypassed, for the newest archives, then `borg info --json` of the newest complete one for its duration and deduplicated size (not `borg info --last 1`, which counts checkpoints as archives). An archive named `.checkpoint` newer than the last complete one means the last run did not finish: `job_status 2`, once that checkpoint is over an hour old, as a run still going writes one every 30 minutes by default and replaces the last. borg writes its times without an offset, in the time zone of the process, so the agent runs it with `TZ=UTC`. borg keeps its cache and the repositories it knows in the home folder of the agent's user, where `borg info` builds the cache on its first read: a large remote repository can take longer than the timeout once.

**Proxmox Backup Server.** Run by a probe, on a device or on the backup server's own row with "Checked from" a relay or the central server, against `https://host:8007`, like the Proxmox VE check (ADR-0233): an API token (`monitorflow@pbs!monitorflow`, its secret sealed) with the built-in `Audit` role on `/` and `RemoteAudit` on `/remote` (without it, the sync jobs are not listed), given to the token and its user alike, read-only, and the certificate checked by the machine's roots or a pinned fingerprint during the handshake. A collection lists the datastores, each one's backup groups and their last snapshot (time, size, verification state), the backup tasks of the last week for each group's last run and its result, and the sync and verify jobs with their last run. Instances are `datastore/vm/100` (with the namespace when there is one), `sync/<id>` and `verify/<id>`. A snapshot whose verification failed makes its group's status 2: the backup exists but cannot be trusted. A backup that fails leaves no snapshot, only its task; tasks name a group without its namespace (`store:vm/100`), so a group found in two namespaces of a datastore is read from its snapshots alone.

**Windows Server Backup.** Run by the agent of a Windows server, with a script built into the agent like the Hyper-V check (ADR-0156): `Get-WBSummary`, `Get-WBPolicy` and `Get-WBJob -Previous 1` of the `WindowsServerBackup` module, printed as JSON. No parameter and no secret. Windows answers only Administrators and Backup Operators: the agent's account must join Backup Operators, a deliberate step written in the guide and in the check's error, as for Hyper-V and Docker (ADR-0183), since that group may read and restore any file. The error names the group by its SID (`S-1-5-32-551`), as its name is translated on Windows in other languages. The check itself only reads. The server's backup is one job, `scheduled`: its last run and last success from the summary, its duration from the last backup operation when that operation is the same run. Backups that `wbadmin start backup` runs from a scheduled task count as the same job, as Windows counts them in the same summary; a server without a scheduled backup that never ran one has none. Windows Server Backup says neither what a backup wrote nor that it ended with warnings: `job_written_bytes` is left out, and a run succeeded or failed.

**Veeam Backup & Replication.** Its REST API (port 9419, from version 12, asked with the API version 12 serves, which later versions still accept), from the agent of the backup server against `127.0.0.1` or from a probe: `POST /api/oauth2/token` with the account's user and password (sealed), then `GET /api/v1/jobs/states` and the sessions of the last eight days (`GET /api/v1/sessions`) for each job's last run, last success, duration and transferred size, the size from each job's last successful session read alone (`GET /api/v1/sessions/{id}`, its `progress.transferredSize`); it signs out at the end of each collection (`POST /api/oauth2/logout`). A job whose last session is older than the sessions read falls back on its state: the result of its last run, dated from when that run started, without duration nor size. A job that failed for over eight days has no success read and so no age: its failure alert covers it. The API version asked is `1.1-rev0`, Veeam Backup & Replication 12.0's, which 13 still lists. The account has the least role that reads jobs and sessions through the API, Backup Viewer, and changes nothing. The API's certificate is self-signed by default: it is trusted by the machine's roots or a pinned fingerprint, as for Proxmox and Jolokia, never skipped. Veeam Agent jobs and policies managed by the backup server are jobs there, so a Veeam Agent that backs up to a Veeam repository is watched through this check, which is how most providers run it. Rejected: the `Veeam.Backup.PowerShell` module, which needs the agent on the backup server, is slow to load at every collection, and gives the same data.

**Veeam Agent for Linux, standalone.** `veeamconfig job list` and `veeamconfig session list`, run by the agent of the server, then `veeamconfig session info --id` for each job's last run and last success, which gives their start and end to the second and what the success transferred (`session list` gives minutes only, and no size). `veeamconfig` prints tables, not JSON, and widens each column to its longest value: the check verifies the column headers, reads each row around its `{...}` ID, checks the closing `Total amount: N` against the rows read, and refuses anything else with `up 0` and `protocol`, so a format change shows instead of reading wrong values. It runs `veeamconfig` with `TZ=UTC`, as it prints times in the machine's zone without saying which. Only `Backup` sessions count. Why a run failed is only in its session log, which the check does not read: the message names the `veeamconfig session log --id` command that shows it. The agent's account must join the `veeam` group, as `veeamconfig` is a link to a program only `root` and that group may run; the group may also start backups and restores: a deliberate step, as above. That program, `veeamworker`, acts by the name it is started as (as itself, it tries to be the service): the agent checks the file the link leads to, as for any program, and starts it under the name `veeamconfig`. All of this was checked against Veeam Agent for Linux 6.3.2, whose free edition allows one job. **Veeam Agent for Windows, standalone, is not covered**: it has no PowerShell module or command line for its sessions, only its event log and its log files, which this decision does not read. The guide says to point it at a Veeam repository, where the `veeam` check reads it, or to keep an Event Log check on its event 190.

### Programs the agent runs

`restic`, `borg` and `veeamconfig` are run by the agent, so ADR-0024's rule holds for them: the central server never names a program or a path to one. The agent looks for each in fixed places (`/usr/bin` and `/usr/local/bin`, where the tools' packages and releases put them), checked like a script (a regular file owned by root, not writable by group or other), and writes `up 0` with `not_installed` when none is there. It runs it with a fixed subcommand and fixed options, the repository as one argument (never starting with `-`), no shell, an empty environment apart from `PATH`, `LC_ALL=C` and the tool's own variables (the password, the backend's credentials, the folder where borg keeps its cache under the agent's data folder), in a process group killed at the deadline, as scripts are (ADR-0024). Secrets go in environment variables, which only the agent's user and root can read, never in arguments, which `ps` shows to everyone.

A repository's host (`sftp:`, `rest:`, `ssh://`, an S3 endpoint) is checked against the agent's `sensors.port_targets` when it sets one, as the address of a database check is. The programs connect by themselves, so the agent cannot check the addresses they resolve, as it does for its own connections: the list is checked by name.

### Secrets

Each kind's secret parameters are sealed together in `sensor_configs.secret` (ADR-0125, ADR-0150), never returned (rows say `secret_set`), never in the audit log, given only to the agent or probe that runs the check, scrubbed from errors, and kept by an update without them only while the repository, or the host and port, stay the same, as for the other application kinds. A restic or borg repository's password opens every file of every backup in it: the guides say so, recommend a key of MonitorFlow's own where the tool has several (restic), and read-only credentials for the storage.

### Moving from another tool

The importer (ADR-0146) maps PRTG's "Veeam Backup Job Status" and "Veeam Backup Job Status Advanced" sensors of a device to one `veeam` check of that device, approximated: PRTG reads Veeam Backup Enterprise Manager, one job per sensor, and the check reads the backup server's own API, every job, on its own port. Zabbix's "Veeam Backup and Replication by HTTP" template becomes the `veeam` check of its host, where `{$VEEAM.API.URL}` says, with the user of `{$VEEAM.USER}`: it read the same API, jobs' states and sessions. "Veeam Backup Enterprise Manager by HTTP" becomes the same check at the address of `{$VEEAM.MANAGER.API.URL}`, without its port or user, approximated: it read Enterprise Manager's totals of job runs. Passwords are never exported: "enter the password on the check". So that an imported check exists before its password, a `veeam` check is valid without its account, as a `kubernetes` check without its token: until a person enters it, it says `login` ("no account given") without connecting. The import plan adds a template's no-data rule beside its value rule on the same metric, as `default_alerts` does. PRTG and Zabbix have no built-in sensor or template for Windows Server Backup, Proxmox Backup Server, restic or borg; their script sensors stay "cannot be moved", as today.

### In the interface and the API

The catalogue gets a "Backups" purpose with one entry per tool, under "Application check". The form asks for the few fields of each kind and offers the rest under "More options". The Sensors tab shows a row per check ("8 jobs") and one per job under it ("Job nightly-vms", "last success 3 h ago"), with its incidents; the job's page charts its age, its duration and what it wrote. The glossary gets "Backup job" ("Travail de sauvegarde").

The checks use the existing `sensor_configs` routes of `/api/v1`. The OpenAPI document lists each kind's parameters, and `GET /api/check-templates` its metrics, alerts, interval and timeout. Every change goes through those audited routes, scoped to the customers and sites the user may change, as for any check.

### Delivery

One pull request per tool, each with its guide in English and French in `docs/guides/`: restic first, with the shared job model, the no-data alert in templates and the "Backups" purpose; then borg, Proxmox Backup Server, Windows Server Backup, Veeam Backup & Replication with the importer, and Veeam Agent for Linux. Each one completes this record if it finds a detail different from what is written here.

## Alternatives rejected

- **Scripts shipped with the agent package and run by the script check.** It removes the copy to each host but keeps the other limits above (no instance per job, no secret), and makes scripts part of the agent's release without the checks a kind gets.
- **A password file on the host for restic and borg**, named by a parameter. No secret would leave the host, but the agent's account would need to read a file that root keeps, the server would name a path to read, and the owner asked for secrets sealed per check.
- **Reading the tools' logs or event logs.** Messages change with versions and languages, a line missed is a backup believed good, and the owner excluded it.
- **The Veeam PowerShell module, or Veeam Backup Enterprise Manager's API.** The module only runs on the backup server and is slow to load; Enterprise Manager is a separate product many providers do not install. The backup server's own REST API needs neither.
- **One series per restic snapshot or borg archive.** Snapshot names change at every run, which makes series without end; one series per job says what matters.
- **Computing "late" from the tool's schedule.** Each tool keeps schedules differently (Veeam's, systemd timers, cron, Proxmox VE's jobs that Proxmox Backup Server does not see), and some have none. A delay per job is one number a person understands and sets once.

## Consequences

- Every backup job of the six tools is a row on its server's Sensors tab with its last result, last success, duration and size, and the same three alerts, without a script.
- The agent runs three more programs it finds on the host, always read-only commands, with the same rules as scripts.
- MonitorFlow's database holds, sealed, passwords that can read backups. The guides say what each one can do and how to limit it.
- restic cannot say that a run failed, only that no success came: its failures are seen through the age of the last success, or through a `systemd` check on the backup's unit.
- Standalone Veeam Agent for Windows is not read; a person keeps it in a Veeam repository or watches its event log.
- Windows Server Backup and Veeam Agent for Linux need the agent's account in a group with more rights than reading. A person adds it, knowingly.
- A fleet-wide page of every backup job, across servers and customers, is a possible follow-up; the per-server rows and the incidents come first.
