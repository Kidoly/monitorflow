# ADR-0237: Package exclusions

Date: 2026-12-21
Status: accepted; amends ADR-0031 (`ApplyUpdates`, `PackageReport`), ADR-0036 (the update helper), ADR-0140 (Flatpak and snap updates) and ADR-0188 (held updates and apps)

## Context

An update (`apply_updates`, ADR-0031), from a campaign or a server's own button, installs everything pending, the security updates, or named packages. Administrators also need the opposite: everything but some packages. A database server keeps `postgresql-16` until its owner moves it, a host with a hand-built module keeps its kernel (`linux-image-*`, `kernel*`), a fragile application stays on its Flatpak.

ADR-0188 gave Windows part of it, per campaign: `hold` (7) for KB numbers and update IDs, `ThirdPartySelection.hold` (3) for winget apps. Linux has nothing: the helper (ADR-0036) takes `all`, `security` or `named`, and refuses holds rather than ignore them. Holds an administrator sets by hand on a host (`apt-mark hold`, `dnf versionlock`) are obeyed by apt and dnf, but MonitorFlow does not show them, although `major_upgrade::checks` already reads them.

The owner decided: exclusions are set per site, per server and per campaign; MonitorFlow applies them at update time only; nothing is written on the hosts for them (no `apt-mark hold`, no version lock); and the holds on a host stay its administrator's.

## Decision

### Rules

An exclusion is `{"manager", "pattern"}` (`common::exclusion`):

| `manager` | `pattern` | Reaches |
| --- | --- | --- |
| `os` | A package name of the distribution or a pattern: letters, digits and `._+:-`, with `*` for any run of characters, starting with a letter, a digit or `*`, at most 128 bytes: `linux-image-*`, `kernel*`, `postgresql-16` | Debian and RHEL family servers (apt, dnf) |
| `os` | A KB number or update ID, exact: `KB5034441` | Windows servers |
| `winget` | A winget package ID, exact, compared without case as winget does | Windows servers |
| `flatpak` | An application ID or a ref, `*` allowed: `org.mozilla.firefox`, `app/org.example.*` | Linux servers |
| `snap` | A snap name, `*` allowed: `firefox`, `core*` | Linux servers |

The pattern says which platform an `os` rule is for, as `command::unfit_name` already does for named packages (ADR-0049): a KB number or update ID never reaches a Linux server, a package name never a Windows one. Windows rules take no `*`: they travel as ADR-0188's holds, which older agents compare exactly. A Flatpak rule matches a ref when it matches the ref itself or its application ID, so `org.mozilla.firefox` covers every arch and branch.

A site, a server and a campaign each hold at most 200 rules. `package_exclusions` (migration `20270113180000_package_exclusions`) stores the rules of sites and servers, one row each with either `site_id` or `server_id`; `campaigns.exclude` stores a campaign's. A rule applies to a server when it is its site's, its own or the campaign's: there is no way to lift a site's rule for one server, since a rule only ever leaves something alone.

### API

| Method | Path | Who | Body or answer |
| --- | --- | --- | --- |
| GET | `/api/sites/{id}/update-exclusions` | anyone who reads the site | `{"exclusions": [...]}` |
| PUT | `/api/sites/{id}/update-exclusions` | administrators of the site's customer | `{"exclusions": [...]}`, the whole list |
| GET | `/api/servers/{id}/update-exclusions` | anyone who reads the server | `{"exclusions": [...], "site_exclusions": [...]}` |
| PUT | `/api/servers/{id}/update-exclusions` | administrators of the server's customer | `{"exclusions": [...]}`, the server's own |

The same routes are under `/api/v1`, area `updates`. Changing them is the decision to queue updates (ADR-0029, ADR-0031), so the same people make it. A PUT that adds or removes anything is audited as `site.update_exclusions` or `server.update_exclusions` with `added` and `removed`; one that changes nothing writes no event. A campaign's rules are part of the campaign (`exclude` on create and edit, ADR-0179) and audited with it.

`GET /api/servers/{id}/packages` and `/third-party` mark each package `excluded` when a rule of its site or its own matches it, and `held` (OS packages) when the host holds it. They list them as before: what is pending, excluded or not, and the client decides what to count.

### The command

The server works out a server's rules when it builds its command: when a single update is queued, and for a campaign when the server's batch is queued, so a rule added during a campaign reaches the servers not yet sent. Each command carries its whole list, signed with it; the agent knows no rule of its own.

- **Windows.** `os` rules join `hold` (7), `winget` rules the `hold` of the winget selection when the update selects winget. Nothing changes for the agent: it applies holds since ADR-0188, and an agent before it gets no update while one applies (ADR-0188's error).
- **Linux.** `ApplyUpdates.exclude` (8), a list of `PackageExclusion {manager, pattern}`: `os` rules with `APT` on the Debian family and `DNF` on the RHEL family when the update includes the OS, `FLATPAK` and `SNAP` rules when it selects that manager. Rules for a part the update leaves out are not sent.
- **Named packages.** A named package, KB or app that a rule matches is left out of the command. When that leaves none of what the update named, the server gets no command: "every package named is excluded on this server". A rule of the campaign itself that matches one of its named packages is refused when the campaign is saved, as ADR-0188 refuses a name both named and held.

**Older agents.** An agent before this decision ignores `exclude` and would install what it names. Agents now report `Hello.applies_exclusions` (12), stored in `servers.applies_exclusions` at each `Hello`; a relay before it drops the field, so a server behind one counts as not applying them. A Linux server whose agent does not apply them gets no update while an exclusion concerns it: a campaign records "agent does not know package exclusions yet; update the agent first" for it, and a single update is refused with 400. Without an exclusion that concerns it, it is updated as before.

### The agent

The `packages update` helper reads `exclude` from the signed command (ADR-0108), checks each rule (the grammar above, `APT` only on the Debian family, `DNF` only on the RHEL family, Flatpak and snap anywhere) and refuses the command otherwise. It prints which exclusions it applies before running anything. Excluded packages never count as a failure.

| Manager | With exclusions |
| --- | --- |
| apt | `apt-get update`, then `apt-get -s dist-upgrade` lists what is pending (holds of the host already left out); the upgrades not excluded, of the security suites only for a security update and of the named ones for a named update, are upgraded by name with `install --only-upgrade`, and each excluded package with an upgrade pending is named at its installed version (`name=version`), so no other upgrade moves it. apt first simulates that line: a package whose upgrade needs a newer excluded one is left out, and the output says `libncurses6 not upgraded: needs libtinfo6 (= 6.3-2ubuntu0.4)`. It simulates again until the line holds, at most 10 times |
| dnf | `dnf -y upgrade [--security] [<packages>] --setopt=best=False --exclude=<pattern>...`, without `-q`: dnf leaves out what needs an excluded package and lists it under "Skipping packages with broken dependencies", with the reason above |
| Flatpak | The system installation's refs that no rule matches, by name, or none when every one is excluded |
| snap | The installed snaps that no rule matches, by name, or none when every one is excluded |

Without exclusions the command lines are ADR-0036's and ADR-0140's, unchanged. `install --only-upgrade` neither marks a package as installed by hand nor installs one asked for that is not there, so naming every pending package changes no state of the host beyond the upgrades. Like a named update it may install a new package an upgrade needs, which `apt-get upgrade` keeps back.

Limits. apt: a package that is not installed and that an upgrade newly needs is installed even if a pattern matches its name; an installed one is kept. Flatpak decides which runtimes an updated app takes along. snapd still refreshes snaps on its own schedule (ADR-0140): an exclusion only keeps MonitorFlow's updates off them.

A Windows agent refuses an `ApplyUpdates` that carries `exclude`, which the server never sends it, rather than ignore it: exclusions reach Windows as holds.

### Holds on the host

`PackageReport.held` (9) lists the OS packages the host holds: `apt-mark showhold`, or the names of the entries of `/etc/dnf/plugins/versionlock.list` (an entry's name is what precedes its version, entries starting with `!` left out). The agent reads them with each package report, without root. The server marks those packages `held` in `server_packages`, and the web interface shows them as "Held on the server". MonitorFlow never sets or lifts them; apt and dnf keep obeying them.

### What does not change

A major upgrade (ADR-0182) ignores exclusions, and its check that refuses held packages before an upgrade stays. Software installs and removals (ADR-0188) are not updates and ignore them too.

## Consequences

- "Everything but these" is one rule on a site, a server or a campaign, the same on Linux and Windows, and the server's Updates tab says what an update would leave alone.
- Nothing is written on a host for an exclusion: removing a rule takes effect at the next update, and a host taken out of MonitorFlow keeps no trace of it.
- On apt an update with exclusions names every package it upgrades, so its output is longer, and it may install new packages that a plain `upgrade` would keep back.
- A Linux server behind an agent or relay older than this decision is not updated while an exclusion concerns it, until both are updated.

## Alternatives considered

- **`apt-mark hold` and `dnf versionlock` around the update.** Simple on the host, but it writes state there; a helper killed between the two steps leaves the package held for good, which looks like an administrator's own hold.
- **A temporary APT preferences file pinning the excluded packages.** It would keep apt's `upgrade`, but it is a file to write and remove as root, and a pin cannot say "the installed version" for a pattern.
- **Rules kept on the agent.** The central server would have to push them, and a command's effect would depend on state the signed command does not show.
- **A site rule a server can lift.** Rarely wanted, and it makes "what does this server exclude" a computation; a site's rules are few, and moving a server's exceptions to its own rules keeps the list readable.
