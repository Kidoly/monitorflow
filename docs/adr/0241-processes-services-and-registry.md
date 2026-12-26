# ADR-0241: Processes, services and the registry of a server, from its page

Date: 2026-12-21
Status: accepted; follows the model of ADR-0198 (files) and ADR-0190 (terminals)

## Context

To see what runs on a server, end a process that took every processor, restart a service or change a registry value, administrators open a terminal (ADR-0190) or, on Windows, a remote desktop, and type. The Files tab (ADR-0198) showed that a tab made for one job, with its own consent and an audit entry per change, is safer and quicker than a shell for that job.

Three tabs follow on the server's page:

1. **Processes**, Linux and Windows: name, process ID, user, processor, memory and command line, sorted and filtered, refreshed while the tab is open. One action: end a process and what it started.
2. **Services**, systemd units and Windows services: state and start at boot. Actions: start, stop, restart, start at boot or not.
3. **Registry**, Windows only: browse keys and read values. Actions: create, change and delete a value or a key.

Event logs and journals are not part of this decision, nor any analysis of logs.

Three things make these tools harder than files:

- **Reading tells secrets.** A command line can carry a password (`--password=…`), and registry values hold credentials (`Winlogon\DefaultPassword`) and keys. Browsing files reads only what the terminal's account may read; here even the list is sensitive.
- **Changing needs more than the agent's account.** The agent's user cannot end another account's process or stop most services, and its Windows account cannot write most of the registry. Changes need root on Linux and LocalSystem on Windows, which the agent reaches only through helpers that act on signed commands (ADR-0108, ADR-0181) and the update service (ADR-0049). Never a free root command.
- **Some targets must stay out of reach.** Stopping the agent cuts the host off; stopping Defender or the firewall is what ADR-0084's forbidden rules exist to prevent, from the AI and so from anyone else.

## Decision

### Consent on the host: one key per tool, reading and changing apart

Three keys in `agent.toml`, absent by default, each `"off"`, `"read"` or `"change"`:

- **`[remote] processes`**: `read` shows the processes, `change` also ends them.
- **`[remote] services`**: `read` shows the services, `change` also starts, stops, restarts them and sets their start at boot.
- **`[remote] registry`**: `read` browses the registry, `change` also writes it. Windows only; a Linux agent reports it unsupported whatever the file says.

**One key per tool.** Each tool gives something different. A list of services tells little; a process list shows every command line; writing the registry as LocalSystem is the power of an administrator of the machine (a service's `ImagePath`, a `Run` value). A host gives each one apart, as it gives terminals, desktops and files apart.

**Reading apart from changing.** Reading shows secrets but changes nothing; changing acts as root or LocalSystem. A host can let people look, which is most of a diagnosis, without letting anyone act, and its administrator chooses knowing that a command line or a value may hold a password. `change` includes `read`: nobody changes what they cannot see. The words on screen are those of API keys' access (ADR-0101): "Read only", "Read and change".

Only the host's administrator sets them, as for files (ADR-0198):

- Linux: `MF_REMOTE_PROCESSES=read|change` and `MF_REMOTE_SERVICES=read|change` with the installer, on a new or an installed agent; `off` (or `0`) takes it back.
- Windows: the MSI properties `REMOTE_PROCESSES`, `REMOTE_SERVICES` and `REMOTE_REGISTRY`, `read`, `change` or `off`, at install and upgrade.
- Both: `monitorflow-agent remote-access processes|services|registry off|read|change`, which edits the file as `remote-access files` does, then a restart of the agent. No environment variable sets them.

The Add servers page offers one choice per tool beside "Allow file transfers": "Processes", "Services" and, for Windows, "Registry", each "Not allowed" (the default), "Read only" or "Read and change", and adds the variables or the MSI properties to the command it shows.

### What the agent reports (ADR-0076)

Six new command kinds in `Hello`:

| Kind | Accepted when | Otherwise |
| --- | --- | --- |
| `remote_processes`, `remote_services`, `remote_registry` | the tool is `read` or `change` | `off`; `remote_registry` is `unsupported` on Linux |
| `process_change`, `service_change`, `registry_change` | the tool is `change`, and on Linux the sudo rules know the helper (`sudo -n -l`, as for root actions, ADR-0181) | `off` when the tool is `read` or `off`; `unsupported` without the sudo line, and `registry_change` on Linux |

The first three open sessions (below). The last three are the kinds of the signed changes, which travel inside those sessions only: a `process_change` that reaches the agent's command queue is refused. The server's page shows a tab where the first is accepted and its actions where the second is.

### Reading: in the agent, as its own account

Unlike files, reading needs no account of its own: listing processes or services as another account shows the same or less. The agent reads in a thread of the session, as its user (`monitorflow` on Linux, `NT SERVICE\MonitorFlowAgent` on Windows), without a worker process or a helper.

- **Processes.** Linux: `/proc`, every process with its user, its command line, its resident memory and its processor time (a `hidepid` mount shows the agent's own only, and the tab says so). Windows: `NtQuerySystemInformation`, which lists every process with its memory and processor time without opening it; the user and the command line come from opening each process, and stay empty where the agent's account may not (other accounts' and protected processes). Each process also has its parent's ID and when it started. Linux keeps 15 bytes of a name: the rest comes from the file name of the program, or of the script its interpreter runs, never from another argument; the central server does the same for agents that send the cut name.
- **Processor.** The share of all the machine's processors a process used since the previous list of the session, 0 to 100 %, the way Task Manager counts it; the first list of a session measures over one second.
- **Services.** Linux: `systemctl list-units --type=service --all` and `list-unit-files --type=service`, so units that exist but are not loaded show too: name, description, state (`active`, `inactive`, `failed`…, with systemd's sub-state) and start at boot (`enabled`, `disabled`, `static`, `masked`…). Windows: the Service Control Manager, Win32 services only (not drivers): name, display name, state, start type (`automatic`, `automatic (delayed)`, `manual`, `disabled`), the account it runs as and its process ID.
- **Registry.** Two roots, `HKEY_LOCAL_MACHINE` and `HKEY_USERS`, written `HKLM\…` and `HKU\…`; the others are views of these two. A key's subkeys and values, at most 10,000 together and 6 MiB of names and data, then `truncated`; each value's name, type, size and data, data cut at 64 KiB. The 64-bit view of the registry. What the agent's account may not read answers `permission_denied`, as a folder does in the Files tab; `HKLM\SAM` and `HKLM\SECURITY` are refused outright.

A process list has at most 5,000 processes, a service list 5,000 services. Command lines are cut at 4 KiB.

### Changing: a signed command, checked again where it runs

Each change is a **signed command** of the central server, kind `process_change`, `service_change` or `registry_change`, signed for this machine, living two minutes, as every command (ADR-0031). It does not go through the command queue: it travels inside the session's sealed frames. So it does not wait behind an update, and relays never read a registry value someone writes; its signature is what the privileged side checks.

1. The agent checks that the session is of the tool the command changes, and that the tool is `change`.
2. It passes the command, as the central server signed it, to the privileged side:
   - Linux: `sudo -n /usr/bin/monitorflow-agent remote-change`, one more exact sudo line, the signed command on its stdin. As root, it checks the command as every helper does, against its own trust anchor, for this machine, of one of the three kinds, unexpired and never used (ADR-0108); reads the tool's consent from `agent.toml`, which root owns, without the environment, and refuses unless it is `change`; checks the payload; acts; and answers on its stdout.
   - Windows: the update service, which runs as LocalSystem (ADR-0049), with a new step on its pipe for each kind (`process_change`, `service_change`, `registry_change`). It checks the command against its own anchor and the consent in its own copy of `agent.toml`, as for software (ADR-0188). A service older than this decision refuses the unknown step, and the page says the server updates by itself.
3. The answer goes back to the central server in the session: what was done, or a code and a sentence.

The update service handles one request at a time: a change asked while it installs updates waits, and fails after a minute with `busy` ("the update service is installing updates; try again when it ends").

**Ending a process.** The request names the process ID and when it started, as the list gave them. The privileged side refuses when that ID now names a process started at another time (`changed`: it ended, and its ID may be another's). It then ends the process and every process it started, found by their parent's ID and started after their parent: on Linux `SIGTERM` to each, then `SIGKILL` to those left after 5 seconds; on Windows `TerminateProcess`. It answers how many ended.

**Changing a service.** `start`, `stop`, `restart`, `enable` (start at boot) and `disable` (not at boot). Linux: `systemctl start|stop|restart|enable|disable -- <unit>` by full path, for a unit name of systemd's grammar ending in `.service` (an instance `name@x.service`, never a template), waiting for the job at most 90 seconds. Windows: the Service Control Manager; `restart` stops, waits for the service to stop, then starts it; `enable` sets the start type to automatic and `disable` to manual, so a service turned off at boot can still be started by hand (`disabled` is for the host's administrator).

**Changing the registry.** Set a value (create or replace) of type `REG_SZ`, `REG_EXPAND_SZ`, `REG_MULTI_SZ`, `REG_DWORD`, `REG_QWORD` or `REG_BINARY`, at most 64 KiB; delete a value; create a key (its parent must exist); delete a key, with what it holds only when the request says `recursive`, as a folder in the Files tab. Before a change, the service reads what is there, which the answer carries back for the audit (below).

### What stays out of reach

The privileged side refuses, whatever the command says, and the central server refuses first with the same lists from `monitorflow_common`:

- **Processes**: process IDs 0 and 1, the Windows `System` process (4) and the processes Windows marks critical (`smss`, `csrss`, `wininit`, `services`, `lsass`…, whose end stops the machine); Linux kernel threads; the agent, its helpers and the update service, and what runs in their systemd unit or as their Windows service; the processes of the protected services below. A request whose process tree holds one of them is refused, naming it.
- **Services**: `stop`, `restart` and `disable` of the agent and its update service (`monitorflow-agent`; `MonitorFlowAgent`, `MonitorFlowUpdate`), and of what ADR-0084's `forbidden.defender` rule protects: Defender (`WinDefend`, `WdNisSvc`, `Sense`, `SecurityHealthService`, `wscsvc`, `MDCoreSvc`) and the firewall (`MpsSvc`, `BFE`; on Linux `firewalld`, `ufw`, `nftables`, `iptables`, `ip6tables`, `netfilter-persistent`). Starting them and setting them to start at boot stay possible.
- **Registry**: any change in `HKLM\SAM` and `HKLM\SECURITY`, under the keys of Defender (`HKLM\SOFTWARE\Microsoft\Windows Defender`, `…\Windows Advanced Threat Protection`, and their `Policies` counterparts), of the firewall (`…\Services\SharedAccess\Parameters\FirewallPolicy`, `HKLM\SOFTWARE\Policies\Microsoft\WindowsFirewall`), and under the service key of every protected service above (`HKLM\SYSTEM\…\Services\<name>`); deleting a key that holds one of them, or a first-level key (`HKLM\SOFTWARE`). Names are compared without case, with `CurrentControlSet` and every `ControlSetNNN` read as one, and `Wow6432Node` as the key it mirrors.

These lists say what must not move; they do not make a change safe. Ending `sshd` or writing a `Run` value is possible where the host allowed changes; that is why the consent is the host's, and why every change is audited.

### Sessions: one per tool, sealed as for files

A tool session is a remote session of the kind `processes`, `services` or `registry`, opened by a signed `remote_processes`, `remote_services` or `remote_registry` command whose payload is `RemoteSessionOpen` with that `kind`. Handshake, keys, sealed frames, counters, ends, idle time and the 12 hours are ADR-0190's; the agent's handler for each kind accepts only its own, so one tool's consent never opens another's session. At most 4 sessions of each tool run on one agent, counted apart from terminals, desktops and files. People logged in on the host are told who opened it and when it closes (`wall`, `msg *`), as for terminals.

Inside the sealed frames, `RemoteData` gains two variants (additive, `proto/` only): `ToolRequest` (server to agent) and `ToolResponse` (agent to server). Each carries a request number chosen by the server and a **part** of an encoded `ToolCall` or `ToolAnswer`, with `last` on the final part: a sealed frame holds at most `MAX_CHUNK`, 4 KiB, of it, so that a frame between central server instances stays within a PostgreSQL notification (ADR-0190), and a list of thousands of processes crosses in parts. Either side refuses an answer or a call larger than 8 MiB. A session sends at most 2 MiB a second, as files do.

- `ToolCall`: `list_processes`, `list_services`, `list_key` (a path, empty for the roots), or `change` (the signed command).
- `ToolAnswer`: `processes`, `services`, `key` (for the empty path, the roots as its subkeys), `changed` (what was done, and for the registry what was there before), or `error` (a code and a sentence).

Relays forward `RemoteFrame` envelopes and need no change.

On the central server, as for files: no WebSocket. Each instance keeps at most one session per person, server and tool, opened at the person's first request there and reused, closed when idle; the instance signs each change with the CA's key when the person asks for it. Requests are authenticated as any API call.

**Who.** The person's role on the server's site is at least `remote_access_settings.min_role`, as for terminals and files; viewers never; `null` lets nobody. The server reports the tool's session kind accepted, and its change kind accepted for a change. One setting for reading and changing, as files have one for listing and deleting.

### The API

In `/api/v1` and its OpenAPI document, in the PR of each tool:

| Route | Does |
| --- | --- |
| `GET /servers/{id}/processes` | The processes, the machine's processors and memory, and whether this person may end them |
| `POST /servers/{id}/processes/end` | `{pid, started_at_ms}`: ends the process and what it started |
| `GET /servers/{id}/services` | The services, and whether this person may change them |
| `POST /servers/{id}/services/actions` | `{name, action}`: `start`, `stop`, `restart`, `enable`, `disable` |
| `GET /servers/{id}/registry?key=` | The key's subkeys and values; without `key`, the roots |
| `PUT /servers/{id}/registry/values` | `{key, name, type, data}`: creates or replaces a value |
| `DELETE /servers/{id}/registry/values?key=&name=` | Deletes a value |
| `POST /servers/{id}/registry/keys` | `{key}`: creates a key |
| `DELETE /servers/{id}/registry/keys?key=&recursive=` | Deletes a key |

Errors carry `code` (ADR-0101): `forbidden` (role), `processes_off`, `services_off`, `registry_off` (the host's consent), `changes_off` (the tool is `read`), `unsupported` (an agent, an update service or sudo rules older than the tab), `invalid`, `not_found`, `protected` (the lists above), `changed` (the process is not the one listed), `permission_denied`, `busy` (the update service), `agent_offline`, `agent_busy` (the session could not open in 30 seconds, ADR-0198), `tool_session_closed` (the session ended before an answer) and `tool_failed` (anything else the agent could not do).

### Audit

Each change is an entry of `audit_log`, with the server and the session, written once the agent answers, with the outcome, an error's code included; when no answer comes (the session ended), the entry is written all the same with the outcome `unknown`, since the signed command was sent:

- `remote_processes.end`: the process ID, its name, its user, when it started, and how many processes ended. Never its command line.
- `remote_services.start`, `.stop`, `.restart`, `.enable`, `.disable`: the service's name.
- `remote_registry.set_value`, `.delete_value`, `.create_key`, `.delete_key`: the key and the value's name, and **before and after**: the type and data that were there (or that there was none) and the type and data written, each cut at 1 KiB. Data goes through the redaction rules of AI context (ADR-0040), and a value whose name says it holds a secret (`password`, `secret`, `token`, `credential`, `passphrase`, `key` as a whole word) is written as `[redacted]`: the audit log keeps what changed without becoming a store of secrets. A key deleted with its contents records how many subkeys and values went.

Reading is not audited request by request: a list refreshed every few seconds, and a registry browsed key after key, would bury the changes. The session's `remote_session.start`, `.open` and `.close`, with `kind` `processes`, `services` or `registry`, say who looked at which server and when. Every tool session is a row of `remote_sessions` with its kind, `recorded` false.

### In the browser

Three tabs on the server's page after Files: **Processes**, **Services** and, on Windows, **Registry**, shown where the agent reports the session kind accepted and the person may use it.

- **Processes**: a `DataTable` of Name, PID, User, Processor, Memory and Command line, sorted by processor at first, any column sortable, a filter field over name, user and command line. It refreshes every 5 seconds while the tab is open and the page is visible, and pauses otherwise. Each row's `RowMenu` offers End process where changes are allowed, which asks with `InlineConfirm` on the row: "End nginx and what it started".
- **Services**: a `DataTable` of Name (the description under it), State and Start at boot, plus the account it runs as on Windows, filtered by text and by state, refreshed every 15 seconds and with Refresh. The failed ones come first. Templates, aliases and static units are hidden, except failed ones, until "Show everything"; the counts of the state filter follow what is listed. Each row's `RowMenu`: Start, Stop, Restart, Start at boot, Do not start at boot, each shown only where it applies; Stop and Restart ask with `InlineConfirm`. Protected services offer only Start and Start at boot, and say why under their name.
- **Registry**: the key's path in clickable parts, as in the Files tab, each opening its key, a field to type a path, the subkeys then the values (Name, Type, Data). New value, New key, a value's Change and Delete, a key's Delete (with what it holds: "Delete Example and everything in it") where changes are allowed.
- The line under the tabs names the account the tool reads as, and says when changes are not allowed on this server, with the line that allows them.

Text in English and French, words from the glossary, `web/src/components/ui` only. The demo (`docs/demo.md`) gains fake lists.

### Rejected

- **One key for the three tools, or one switch for reading and changing.** See above: they give different things, and reading alone is worth giving.
- **Changes through the command queue.** A process would end after the update in progress, and a registry value written would cross every relay in clear text inside its payload. The session already has sealed frames; the signature is what the privileged side needs.
- **Reading as root or LocalSystem.** The update service and the helpers act only on signed commands; a read path for the agent's account would give it every process's command line and every registry value it cannot read itself, and the update service, busy for an hour with updates, would freeze the tab.
- **A signed command per read.** Each refresh would be a command to sign, check and record as used, for what the session's own signature already covers.
- **`kill -9`, or `TerminateProcess` on the process alone.** A service's workers or a shell's children would be left behind, or restarted by their parent.
- **`disabled` for "not at boot" on Windows.** It also stops anyone from starting the service by hand, which the host's administrator decides in Windows.
- **Hiding protected rows.** People should see Defender and the agent running; only the actions are refused.
- **Auditing each read of a key.** See Audit; `HKLM\SECURITY`, where Windows keeps its secrets, is out of reach anyway.
- **The event logs and the journal.** Out of scope; MonitorFlow's log collection covers them (ADR-0091).

## Consequences

- Administrators see and act on processes, services and, on Windows, the registry of servers whose hosts allowed it, without a terminal or a desktop, and every change is in the audit log with what it touched.
- A central server that is taken over can, where hosts allowed changes, end processes, stop services and write the registry as LocalSystem, which on Windows is the machine. It cannot where they allowed reading only, cannot stop the agent, Defender or the firewall, and cannot change a host that did not consent.
- Reading on Windows shows the user and the command line of the agent's own processes and of those its account may open, not of every process.
- A relay sees sealed frames only. Lists are cut in 4 KiB parts, so sessions work across several central server instances.
- `servers.command_kinds` gains the six kinds. Older agents show none of the tabs; they update by themselves. Existing Linux servers need the install command run again for the sudo line, as for root actions; until then the change kinds report `unsupported` and the tabs read only.
- The sudoers file gains `MONITORFLOW_REMOTE_CHANGE`, `/usr/bin/monitorflow-agent remote-change`.
- Migration: `remote_sessions.kind` allows `processes`, `services` and `registry`.

## Stages

Each stage is one pull request, stacked on the one before; a tool's pull requests never carry another tool's code.

1. This decision, the roadmap and the glossary.
2. The consents: the keys, `remote-access`, the installer, the MSI, the six kinds in `Hello` and on the server, and the Add servers page.
3. Tool sessions: the protocol, the agent's session loop, the `remote-change` helper and the update service's steps without actions yet, and the central server's session with its parts and signed changes.
4. Processes: on the agent (Linux and Windows, listing and ending), then the API, then the tab.
5. Services: the same.
6. Registry: the same.
