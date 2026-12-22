# Discovery rules

Each file here teaches MonitorFlow to recognise one piece of software from what an agent sees on its machine, and says which checks to recommend for it (ADR-0229). The server shows them on the server's page under "Recommended checks"; a person adds them or dismisses them, nothing is added by itself (ADR-0134).

The files are compiled into MonitorFlow: they are never read from the disk, and a new rule reaches users with a release. To add one, add a file here in a pull request; no Rust to write.

## A rule

One file per software, named after its key: `postgresql.toml` holds the rule `postgresql`.

```toml
# PostgreSQL, from its packages (`postgresql@16-main` on Debian) or by its
# port alone, as in a container.
key = "postgresql"
name = { en = "PostgreSQL", fr = "PostgreSQL" }
systems = ["linux"]

[detect]
units = ["postgresql"]
ports = [5432]
port_alone = true

[[example]]
units = ["postgresql@16-main.service"]
ports = [5432]
proposes = ["systemd units=postgresql@16-main.service", "port host=127.0.0.1 port=5432"]

[[example]]
units = ["postgresql-backup.service"]
proposes = []
```

| Field | Required | What it is |
| --- | --- | --- |
| `key` | yes | The file's name without `.toml`: lowercase letters, digits and hyphens. Recommendations and their dismissals are known by it, so never rename one. |
| `name.en`, `name.fr` | yes | The software's name in English and French, at most 64 characters: "PostgreSQL", "MySQL or MariaDB" and "MySQL ou MariaDB". It reads in "PostgreSQL is running". |
| `systems` | yes | Where it runs: `"linux"`, `"windows"` or both. |
| `fallback` | no | `true` for a rule looked at after all the others, which only gets the ports they left (`web.toml`). |
| `port_checks` | no | `false` when the ports found are evidence only, without a port check each: when a `[[check]]` of the rule connects to that port already, like a database's. |
| `detect` | yes | What shows the software is there; see below. |
| `[[check]]` | no | Checks to propose besides the services and ports found; see below. |
| `note.en`, `note.fr` | no | A step a person takes by hand, at most 600 characters, shown with the recommendation: creating the account a check signs in with. |
| `note.if_unusable` | no | Sockets of `detect.sockets`: the note shows only when one of them exists and the agent's user may not use it, as for Docker's (`docker.toml`). Always shown without it. |
| `[[example]]` | yes | What the rule proposes on example facts; at least one that proposes something. |

### `detect`

| Field | What it matches |
| --- | --- |
| `units` | Running systemd services, by name without `.service`. `postgresql` matches `postgresql.service` and the template instance `postgresql@16-main.service`, never `postgresql-backup.service`. Needs `"linux"` in `systems`. |
| `windows_services` | Running Windows services, by service name (not the display name), regardless of case. A name ending in `$` matches every instance: `MSSQL$` matches `MSSQL$SQLEXPRESS`, never `MSSQLSERVER`. Needs `"windows"` in `systems`. |
| `ports` | Listening TCP ports that a check on 127.0.0.1 reaches. |
| `port_alone` | `true` when one of `ports` listening is enough without a service: only for a port nothing else uses, like a database's in a container. Ports 80 and 443 are not: any web server has them. |
| `files` | Absolute paths that exist, like `/etc/pve`. Needs `"linux"` in `systems`. |
| `sockets` | Unix sockets that exist, like `/run/docker.sock`, whether the agent's user may use them or not. Needs `"linux"` in `systems`. |
| `commands` | Commands that exit with 0, each a list of words: `[["docker", "ps", "--quiet"]]`. Only the commands of `COMMANDS` in `src/lib.rs` are allowed: read-only, run without a shell, as the agent's own unprivileged user, with `LC_ALL=C` and a 10-second limit. A new one is added there, with a review of what it does. |

A rule finds the software when one of its services runs, one of its files, sockets or commands is found, or, with `port_alone`, when one of its ports listens.

The agent looks at the files, sockets and commands that the rules for its system name, and nothing else; the server keeps only those too. A rule found by them alone, without a service or port, proposes its `[[check]]` entries only.

## What a rule proposes

- Each service found: a check of that service (`systemd` with the unit as reported, or `windows_service`), with a critical alert once it is stopped for a minute.
- Each port found: a port check on 127.0.0.1, with a critical alert once it is closed for a minute, unless `port_checks = false`.
- Then each `[[check]]`:

```toml
[[check]]
kind = "redis"                                 # a kind of check, as the API takes it
params = { host = "127.0.0.1", port = 6379 }   # its parameters, as the API takes them
interval_s = 60                                # optional; the site's interval when absent
asks = ["password"]                            # optional; what a person gives before it works

[[check.alert]]                                # optional; the kind's recommended alerts when absent
metric = "up"                                  # the check's metric, by its suffix
comparison = "<"                               # <, <=, > or >=
critical = 1                                   # warning, critical or both
duration_s = 60                                # how long it must hold, in seconds
```

A check with `asks` is not added as proposed: the recommendation's button opens its form prefilled, and the person gives those parameters first, like the token of `proxmox.toml`'s check (a password or a token is kept sealed, ADR-0183). The rule's `note` says where to find them.

What the server checks already is left out, and so is a check an earlier recommendation proposes (nginx and Apache on one machine propose one website check); a recommendation with nothing left is not shown. A check of the same kind covers a proposed one when it watches the same thing: the same service, the same port, or for other kinds the same `host` (`localhost` and `::1` count as 127.0.0.1), `port`, `instance`, `engine` and `url`, with the kind's defaults when absent.

Rules are looked at in the order of their keys, those with `fallback` last. A port goes to the first rule that finds it, so one port gets one check: on a machine running Apache and nginx, ports 80 and 443 go to `apache`.

## Examples are the tests

Each `[[example]]` gives facts and the checks the rule proposes for them, the rule alone:

| Field | What it is |
| --- | --- |
| `system` | `"linux"` or `"windows"`; the rule's first system when absent. |
| `units` | Running services, full names: `nginx.service`. |
| `windows_services` | Running Windows services. |
| `ports` | Listening ports that a check on 127.0.0.1 reaches. |
| `files`, `sockets` | Paths and sockets that exist. |
| `usable_sockets` | Those of `sockets` the agent's user may use. |
| `commands` | Commands that exited with 0, their words joined by spaces: `"docker ps --quiet"`. |
| `proposes` | The checks proposed, each written `kind name=value …` with its parameters in alphabetical order; `[]` when the rule finds nothing. |
| `note` | `true` or `false`: whether the rule's note shows. Not checked when absent. |

Give one example of what the rule finds, and one of what it must not find when there is a near miss (a service with a similar name, a port shared with other software). A rule with `note.if_unusable` gives one example with the socket usable and one without, each with `note`.

A note that gives the agent more rights says what they amount to, and the person runs it: MonitorFlow never grants them by itself. Using Docker's or Podman's socket is being root on the machine.

Run the tests before opening the pull request:

```
cargo test -p monitorflow-discovery-rules           # each file is valid and its examples hold
cargo test -p monitorflow-server --lib recommend    # each proposed check is one the API accepts
```

Each file is its own test, `rule_<key>`. A broken file fails it with the file's name, the line and what is wrong: an unknown field, a port out of range, a `key` that is not the file's name, an example that proposes something else.
