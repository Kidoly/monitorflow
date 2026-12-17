# ADR-0198: Files on a server, through the agent's connection

Date: 2026-12-16
Status: accepted

## Context

Administrators reach a server's shell from its page (ADR-0190) and, on Windows, its desktop, whose clipboard can carry files when administrators allow it (ADR-0192, off by default). To fetch a log, drop a configuration file or clear a full folder, they still need SCP, a share, or `base64` pasted into a terminal.

The file explorer adds this to the server's page: browse folders, download, send files (drag and drop), rename, move, create a folder, delete, and read a text file without changing it. Editing comes later.

It reaches the same files a terminal reaches, as the same account, so it follows the same model: the host consents in `agent.toml`, the central server decides who may use it and audits everything, and relays see only sealed frames. Three things differ from a terminal. A file is large, so it must not sit in memory on the central server or in the page. An operation is a request and an answer, which the public API should offer as plain HTTP, not a socket protocol. And each operation is an action worth its own audit entry, which a terminal's keystrokes are not.

## Decision

### Consent on the host, off by default

**`[remote] files`** in `agent.toml`, off by default, separate from `[remote] terminal`: sending a file is not typing a command, and a host may want one without the other. Only the host's administrator sets it, as for terminals (ADR-0190):

- Linux: `MF_REMOTE_FILES=1` with the installer, on a new or an installed agent; `0` takes it back.
- Windows: the MSI property `REMOTE_FILES=1`, at install and upgrade.
- Both: `monitorflow-agent remote-access files on|off`, which edits the file as `remote-access terminal` does, then a restart of the agent. No environment variable sets it.

The agent reports a new command kind, **`remote_files`**, `accepted` or `off`, in its `Hello` (ADR-0076). The Add servers page offers "Allow file transfers" beside "Allow a remote terminal", both unticked, and adds the variable or the MSI property to the command it shows.

### The account: the terminal's

The explorer acts as the account terminals run as, with no setting of its own: the agent's user by default (`monitorflow` on Linux, `NT SERVICE\MonitorFlowAgent` on Windows), or on Linux the `[remote] terminal_user` the host's administrator named. What that account may read, write or delete is the limit; the explorer adds no folder of its own to stay in.

File operations run in a **worker process**, `monitorflow-agent remote-files-worker`, never in the agent itself. The agent talks to it over its stdin and stdout, with the same `FileRequest` and `FileResponse` messages it receives sealed (below), length-prefixed. The worker is started:

- as the agent's user, by the agent, as a child process, when no `terminal_user` is set (and always on Windows);
- on Linux with `terminal_user`, through `sudo -n /usr/bin/monitorflow-agent remote-files`, one more exact sudo line, the signed `remote_files` command on its stdin. Like `remote-shell` (ADR-0190, ADR-0108), this root helper checks the command against its own anchor, for this machine, unexpired and never used, reads `agent.toml`, which root owns, refuses unless `remote.files` is on and an account is named, then runs `runuser -u <account> -- /usr/bin/monitorflow-agent remote-files-worker` with the same pipes. The central server cannot choose the account, and the agent's user alone cannot start the worker as that account.

One process, one code path for both accounts, and a session's end kills it with whatever it was doing.

### The session: the terminal's, with requests inside

A files session is a remote session of the kind `files`, opened by a signed **`remote_files`** command whose payload is `RemoteSessionOpen` with `kind = "files"`, a new field `max_transfer_bytes`, and the sizes at 0. The handshake, keys, sealed frames, counters, ends and limits are ADR-0190's, unchanged: the agent's handler for `remote_files` accepts only that kind, so a terminal's consent never opens a files session, nor the other way round. People logged in on the host are told who opened it and when it closes, as for terminals (`wall`, `msg *`).

Inside the sealed frames, `RemoteData` gains two variants (additive, `proto/` only):

- `FileRequest` (server to agent): a request number chosen by the server, and one of `roots`, `list`, `preview`, `download`, `upload_start`, `upload_chunk`, `upload_finish`, `rename`, `create_folder`, `delete`, `cancel`, `delivered` (flow control, below).
- `FileResponse` (agent to server): the request's number, and one of `roots`, `listing`, `preview`, `download_start` (size, modified), `chunk`, `done` (size, entries for a deletion), `delivered`, `error` (a code and a sentence).

Relays forward `RemoteFrame` envelopes as before and need no change; they cannot read a path, add a request, replay one or change a byte of a file. A relay older than ADR-0190 already drops these sessions.

**Paths.** Absolute, UTF-8, as strings. The central server refuses a path with a NUL byte, a `.` or `..` part, or, on Windows, anything but a drive letter path (`C:\…`): no `\\server\share`, no `\\?\` or `\\.\` device paths, as the virtual account would reach the network as the computer's account. The agent checks the same again. The path audited is therefore the path acted on, up to links the account follows. Names that are not UTF-8 (Linux allows them) are listed, marked, and can be neither opened nor changed here; the terminal handles them.

**What each operation does on the host.**

- `roots`: on Linux `/`, the account's home folder (from the system's account database), `/etc` and `/var/log`; on Windows each local drive (fixed, removable, optical), not network drives.
- `list`: name, kind (file, folder, link with its target, other), size, modified, and rights: on Linux the mode as `rwxr-xr-x` with the owner and group names (numbers when the name is unknown), on Windows the read-only, hidden and system attributes. At most 10,000 entries, then `truncated` with the count. A folder the account cannot read answers `permission_denied`.
- `preview`: the first 256 KiB of a regular file, refused as `not_text` when its first 8 KiB hold a NUL byte; invalid UTF-8 is shown with replacement characters. Read-only: there is no write path for previews.
- `download`: regular files only (no folders, devices or pipes), read in chunks to the end, stopped with `too_large` past `max_transfer_bytes` (files that report size 0, as under `/proc`, are read up to that limit).
- `upload`: written to a temporary file in the target folder (`.<name>.mf-upload-<random>`), synced, then renamed over the target at `upload_finish`, so a cut transfer never leaves half a file under the real name. An existing target is refused with `exists` unless the request says `overwrite`, which keeps the replaced file's mode on Linux. The temporary file is removed when the session ends before `upload_finish`.
- `rename`: one call for renaming and moving, `rename(2)` or `MoveFileExW` without replacing unless `overwrite`. Across file systems, a regular file under `max_transfer_bytes` is copied then removed; a folder is refused with `cross_device`.
- `create_folder`: one folder, its parent must exist.
- `delete`: a file or an empty folder; a folder with contents only with `recursive`, removed without following links (the standard library's `remove_dir_all`), answering how many entries and bytes went.

### Flow control and limits

Files cross the same stream as samples and results, and frames between central server instances are PostgreSQL notifications (ADR-0190), so:

- Chunks are at most `MAX_CHUNK`, 4 KiB, as terminal frames.
- A files session moves at most 2 MiB a second each way, as a desktop does.
- Each transfer keeps at most 128 chunks (512 KiB) in flight beyond what the other side acknowledged with `delivered`, sent every 32 chunks, as the desktop's window (ADR-0190). A slow browser slows the reading of the file on the host; a slow disk on the host slows the upload from the browser. Neither fills an inbox on the way.
- At most 4 requests at once per session; more wait on the central server.
- At most 4 files sessions per agent, counted apart from terminals and desktops.
- **`remote_access_settings.files_max_bytes`**, 1 GiB by default, from 1 MiB to 16 GiB: the largest file one transfer moves, set by global administrators in Administration › Server settings and `PUT /api/v1/settings/remote-access`, where it may be left out. The central server refuses an upload whose `Content-Length` is larger (413) before anything reaches the agent, and ends a download that passes it. The agent enforces it too, from the signed command, so a central server instance cannot be talked past it by a page.
- The same `idle_timeout_minutes` closes an idle files session, and the same 12 hours ends it whatever happens.

### On the central server: HTTP, not a socket

A person's requests reach any instance (ADR-0089). Each instance keeps **at most one files session per person and server**, opened on that person's first request on that instance and reused for the next ones, closed after the idle time. The instance runs it as it runs a terminal (`RemoteHub`), the sealed frames going through the registry or as PostgreSQL notifications to the instance holding the agent's stream. No WebSocket and no one-time token: each request is authenticated like any other API call, by the session cookie and the CSRF guard, or by an API key.

A file is never held whole: a download is read from the sealed frames into the HTTP answer as it comes, an upload from the HTTP body into the sealed frames, each bounded by the window above.

**Who.** The rules are the central server's, the page only follows them:

- the person's role on the server's site is at least `remote_access_settings.min_role`, as for terminals; viewers never; `null` lets nobody;
- the server reports `remote_files` accepted;
- the size and path rules above.

### The API

Under `/api/v1/servers/{id}/files`, in the OpenAPI document, in the same PR as the routes:

| Route | Does |
| --- | --- |
| `GET …/files/roots` | The shortcuts or drives, the account, the system, `files_max_bytes` |
| `GET …/files?path=` | The folder's listing |
| `GET …/files/preview?path=` | The start of a text file, as JSON |
| `GET …/files/content?path=` | The file, `application/octet-stream`, `Content-Disposition: attachment`, `Content-Length` when known |
| `PUT …/files/content?path=&overwrite=` | Sends a file: the raw body, `Content-Length` required |
| `POST …/files/move` | `{from, to, overwrite}`: renames or moves |
| `POST …/files/folders` | `{path}`: creates a folder |
| `DELETE …/files?path=&recursive=` | Deletes |

Errors carry `code`, as everywhere (ADR-0101): `not_allowed` (role), `files_off` (host's consent), `invalid` (path), `not_found`, `exists`, `permission_denied`, `not_text`, `too_large` (413), `cross_device`, `agent_offline`, `agent_busy` (the session could not open in 30 seconds, see Consequences). `Idempotency-Key` is ignored on uploads, as on multipart bodies, since its store keeps at most 64 KiB of a request; a retried upload without `overwrite` answers `exists`. Its other writes keep it.

### Audit

Each operation that reads or changes a file is an entry of `audit_log`, with the server, the session, the path (both paths for a move) and the size, never what the file holds:

- `remote_files.download`, `remote_files.preview`: written once the agent has opened the file and given its size, **before** the first byte goes to the person; a transfer the central server cannot audit does not start. A download cut short adds nothing; its entry already says it began.
- `remote_files.upload`: written before `upload_finish` is sent, with the size received; if it cannot be written, the upload is cancelled and the temporary file removed, so no file lands unaudited.
- `remote_files.rename` (same folder), `remote_files.move` (another folder), `remote_files.create_folder`, `remote_files.delete` (with `recursive`, and the entries and bytes removed): written when the agent answers, with the outcome, an error's code included, as a refused attempt is worth knowing.

Listings are not audited one by one: the session's `remote_session.start`, `.open` and `.close` (with `kind` `files`) say who browsed which server and when. Every files session is a row of `remote_sessions` with `kind` `files`, `recorded` false: its audit entries are its record.

### In the browser

A **Files** tab on the server's page, next to Terminal and Remote desktop, shown only where the agent reports `remote_files` accepted and the person may use it.

- At the top, the path as a `Breadcrumb` whose parts open their folder; clicking beside it turns it into a field to type a path. Next to it, the shortcuts from `roots`: on Linux `/`, Home, `/etc`, `/var/log`; on Windows the drives.
- A `DataTable`: Name, Size, Modified, Rights; folders first, then by name. A row's name opens a folder, or a text file's preview, read-only, in a panel beside the table. Each row's `RowMenu`: Download (files), Rename (in place), Move to… (a dialog browsing folders), Delete, which asks with `InlineConfirm` on the row, the button naming the target ("Delete nginx.conf", "Delete logs and everything in it").
- Selecting rows opens a `BulkBar`: Download (one file after another), Move to…, Delete.
- Dropping files on the table, or Send files, sends them to the folder shown, with progress per file; a name that exists asks to replace it. Folders cannot be dropped yet, the page says so.
- The line under the tabs names the account the files are seen as and the largest transfer.

Text in English and French, words from the glossary, `web/src/components/ui` only. Screenshots come from the demo (`docs/demo.md`), which gains fake listings.

### Rejected

- **One signed command per operation.** Commands wait in the agent's queue behind updates, and each listing would be a command row and an audit entry. The session is signed once; its requests are sealed with keys only the central server and the agent hold, which is what makes a terminal's keystrokes safe from relays.
- **A WebSocket from the browser, as for terminals.** Downloads would pass through the page's memory, and API clients would need a socket protocol of ours to fetch a file.
- **SFTP, or an SSH server reached through the tunnel.** An SSH server and keys on every host, and a protocol for the browser to speak.
- **File operations inside the agent's process.** Only the agent's user could act; the chosen account needs another process, and one code path for both is simpler to keep right.
- **A folder the explorer stays in, or hiding the agent's own files.** The terminal, as the same account, reaches the same files; a narrower explorer would only look safer. A host that wants less names a narrower `terminal_user`.
- **An account of its own for files.** Decided with the owner: one account per host for remote work.
- **Reusing the desktop's file transfer (`cliprdr`).** Windows only, needs a signed-in desktop, and goes through the person's Windows session.
- **Folders as a zip, resumed transfers, editing.** Later, if asked.

## Consequences

- Administrators fetch and send files, and tidy folders, on servers whose hosts allowed it, through relays, without a port, a share or a tool, and every change and every read of a file's contents is in the audit log with its path and size.
- A central server that is taken over can read and write, where hosts allowed it, what the chosen account may: what the consent allows, as for terminals. It cannot where they did not, cannot choose the account, and cannot pass the size the hosts' agents were signed.
- A relay sees sealed frames only.
- The first request of a person on an instance waits for a session to open, behind any command the agent is running; it answers `agent_busy` after 30 seconds and the page says to try again when the command ends.
- A download of 1 GiB takes about 9 minutes at 2 MiB a second; the limit is there to keep the agent's stream for its samples and results.
- `servers.command_kinds` gains `remote_files`. Older agents show no Files tab; they update by themselves. Relays need nothing.
- The sudoers file gains `MONITORFLOW_REMOTE_FILES`, `/usr/bin/monitorflow-agent remote-files`.
- Migration: `remote_sessions.kind` allows `files`; `remote_access_settings.files_max_bytes`.
