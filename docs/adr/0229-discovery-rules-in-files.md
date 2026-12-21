# ADR-0229: Discovery rules in files, compiled in

Date: 2026-12-21
Status: accepted; amends ADR-0134 (check recommendations)

## Context

ADR-0134 recommends checks from what an agent sees: running systemd services, listening ports and network shares. Its rules were a table in `crates/server/src/recommend.rs`, 19 entries of the same five fields, and it refused rules in files that administrators edit.

The next steps add many rules at once: Windows services, Docker and Podman, Proxmox, Kubernetes, web servers, the application checks of ADR-0183 with their alerts, and later whatever the community runs. Each is data (a name, services, ports, the checks it calls for), and several threads of work add theirs at the same time. A Rust table makes each addition a code change in one shared file, with its test in another; it is also out of reach of a contributor who knows a piece of software but not Rust.

What ADR-0134 refused still holds: a rule decides what a recommendation proposes, so it must be reviewed, tested and shipped like code, and an administrator must not be able to make one propose something the release did not.

## Decision

**One TOML file per software, compiled in.** The rules live in `crates/discovery-rules/rules/`, one file per software named after its key (`postgresql.toml`), with a README that describes the format. The crate `monitorflow-discovery-rules` holds them, their format and how they match: its `build.rs` lists the files and includes each with `include_str!`, so adding a rule is adding a file, and nothing is read from the disk at run time. The server depends on the crate; the agent will, for the probes of a later step. The files sit in a crate rather than at the repository's root so that they build with the code that reads them, in every build context that copies `crates/`.

**The format.** A rule has a `key` (the file's name, which recommendations and their dismissals are known by), a `name` in English and French, the `systems` it applies to (`linux`, `windows`), and `detect`: systemd units (matched exactly or as a template, as before), Windows service names (regardless of case), TCP ports, and `port_alone` when a port is enough without a service. For each service and port found it proposes a service check or a port check on 127.0.0.1, each with a critical alert once down for a minute, as adding them by hand does; then its own `[[check]]` entries, each a kind and its parameters as the API takes them, an optional interval and optional alerts (warning, critical, duration). A check without alerts of its own comes with its kind's recommended alerts (ADR-0183). A `[[check]]` lists in `asks` the parameters a person gives before it works, like a database's `password`. `port_checks = false` keeps the ports found as evidence without a port check each, for a rule whose own check connects to that port. An optional `note` in both languages holds a step a person takes by hand; with `if_unusable`, it shows only when one of the rule's sockets exists and the agent's user may not use it. Unknown fields are errors.

**Probes.** A rule can also be found by files and Unix sockets that exist and by read-only commands that succeed (`detect.files`, `detect.sockets`, `detect.commands`). The agent looks at those the rules for its system name, and nothing else: a stat per path; per socket, whether its user may connect, asked of the kernel with `faccessat` rather than by connecting, which could start a socket-activated service; and each command run without a shell, with only `PATH` and `LC_ALL=C`, no input, a 10-second limit, killed on timeout, as its own unprivileged user (ADR-0021). A command must be one of `COMMANDS`, a closed list in the crate where each entry is reviewed as read-only; a test refuses a rule that names another. The agent sends what it found in `DiscoveryReport.probes` (field 5): paths that exist, sockets with whether they are usable, commands that exited with 0. The server keeps only the paths and commands that the rules of its own release name, once each, and counts the rest as dropped, so an agent cannot store anything else there. An older agent sends nothing, and a relay older than this drops the field; the rules then find what they find by services and ports. No `Hello` field is needed: the field's presence says the agent probed.

**Access the agent lacks.** Docker's socket and Podman's rootful one give whoever uses them root on the machine, so the agent's user has neither, and the installer never adds it to the `docker` group (owner's decision). When the agent finds one of these sockets and may not use it, the recommendation proposes the containers check anyway, with a note that gives the command (`sudo usermod -aG docker monitorflow`, or a `SocketGroup` for `podman.socket`), says plainly that it amounts to root, and that MonitorFlow never does it. The evidence says "/var/run/docker.sock exists but the agent may not use it". The person decides; until then the check reports why it cannot read the engine.

**Order.** Rules are looked at in the order of their keys, those marked `fallback` last (`web`, a web server nothing else recognised). A port goes to the first rule that finds it, as before, and a check an earlier recommendation proposes is not proposed again. With Apache and nginx both running, ports 80 and 443 now go to Apache rather than nginx, and recommendations are listed by key; nothing else changes for the 19 rules moved from the table.

**Every rule is tested.** `build.rs` makes one test per file: it parses, it is valid (each error names the file, the line when TOML points at one, and what is wrong), and each of its `[[example]]` facts proposes exactly the checks it lists, written `kind name=value …`. A rule needs one example that proposes something. A server test runs every check that the examples propose through the API's validation of a new check, so a rule cannot propose a kind or parameter the API would refuse.

**The API.** A recommended check now carries what a rule can say: `params` is an object of strings (the shape it already had in JSON), and `interval_ms` (null for the site's interval) and `alerts` (metric by suffix, comparison, warning, critical, `duration_s`) are added. Each check also lists what it `asks`, and a recommendation carries its rule's `note` in English and French (null otherwise). Accepting a recommendation (ADR-0230) whose check asks for a parameter needs a change that gives it, or the request is refused, so a check never starts without the password it needs. On the server's page, the note shows under the recommendation in the reader's language, and a recommendation that asks opens its form from **Add** rather than adding at once, with the asked fields required. The server knows which system a server runs from its `os_family`, and applies only the rules for it.

**What covers a proposal.** As before, a service check covers its unit and a port check its host and port, any name of the machine counting as 127.0.0.1. A `windows_service` check covers each service it names, regardless of case. A check of any other kind covers a proposed one of the same kind that watches the same thing: the same `host`, `port`, `instance`, `engine` and `url`, each with its kind's template default when absent (ADR-0183), so a `postgresql` check on `localhost` covers one proposed on 127.0.0.1 and port 5432, and any `docker` check of the default engine covers a proposed one.

## Consequences

- A new piece of software is a file and its examples, reviewed in a pull request; no Rust, no table to keep in order.
- Rules change only with a release, as before: an administrator cannot add or edit one.
- An agent runs a command only when a rule of its release names it, and only from the reviewed list; with today's rules it runs none.
- The web interface still builds the alerts of an added check itself; the alerts in the API let a client add a recommendation in one step with the same values.

## Alternatives considered

- **Files at the repository's root (`rules/discovery/`).** Visible, but outside the crate that reads them, so every build context and package would have to copy one more directory.
- **Loading the files from the disk.** It would let administrators change what is proposed without a release, which ADR-0134 refused and the owner confirmed: rules are compiled in for the first version.
- **A priority field for the order.** One more thing to get right in every file, for a single case (two web servers on one machine) where neither answer is wrong.
