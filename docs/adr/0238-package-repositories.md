# ADR-0238: Package repositories of any kind

Date: 2026-12-21
Status: accepted; implemented, except the link with discovery (see the end); amends ADR-0030, ADR-0032 and ADR-0142

## Context

The owner: "I don't want to be held back by MonitorFlow; I want to add any repository I like."

Before this decision, MonitorFlow knew two kinds of package source. The interface added the eight distributions of the catalog (ADR-0067); anything else was `monitorflow-server mirror add` on the command line, checked against one shared keyring, `<mirror_dir>/upstream-keyring.gpg`, that an administrator filled by hand. Upstreams that need a login were refused (ADR-0030, "a follow-up"), and `ConfigureSources` (ADR-0032) could only point a server at the mirrors of this install. Real fleets also install from vendors: Proxmox, Docker, PostgreSQL, EPEL, Grafana, Zabbix, a distribution the catalog lacks, and some of them need a subscription login.

## Decision

### A repository

A **repository** is one apt source (URL, suite, components, optional architectures) or one dnf repository (URL), with a name to show and a short **slug** that names its files on servers (`monitorflow-<slug>`). It has:

- **Its signing key**, one OpenPGP primary key, pasted or fetched from a URL by the central server, armored or binary as vendors publish them. Its fingerprint is always shown with its user IDs, and the person confirms it: the API takes the key with the fingerprint the person confirmed and refuses them when they differ. The key is stored re-armored from the checked packets (`common::openpgp`, the parser of ADR-0032 moved where the server can use it). Secret key material is refused.
- **Optional credentials**, a login and a password (Proxmox Enterprise, a vendor's subscription), sealed like the other secrets (ADR-0125, column `package_repositories.secret`). No answer ever returns them, only whether there are some. They never appear in a URL, a log, the audit log, a command row or the AI's context. A repository with credentials needs an https URL, so they never travel in clear.

Checks are technical only: a valid http or https URL without userinfo, query or fragment, words apt and dnf accept, a key that reads and the confirmed fingerprint. A dnf URL may use `$releasever`, `$basearch` and `$arch`, so one repository serves several releases. Anything else is the administrator's call.

### Two ways to deliver it

- **Direct**: servers download from the upstream themselves. A direct repository belongs to one customer and is managed by that customer's administrators, since it reaches only their servers (owner's decision 7).
- **Through the mirror**: the central server copies it as a mirror (ADR-0030), on demand by default (ADR-0142), with snapshots for campaigns and copies on relays. Such a repository is shared by every customer, like every mirror, so only global administrators manage it. Its credentials are used by the central server's own downloads only: the index sync and each package fetched on demand read them from the database, so a renewed subscription applies at the next download, and send them to the upstream alone, never to a distribution's historical archives nor into `.origin` or a snapshot, which relays copy. A mirror in full mode runs `aptly` and `reposync`, which would keep a login in their own files, so a repository with credentials is mirrored on demand only.

### A keyring per mirror

A mirror has its own upstream keys in `mirror_upstream_keys`. Before each sync the server writes them to `<mirror_dir>/keyrings/<mirror>.gpg`, a binary keyring rebuilt from the database each time, and `aptly mirror create|update -keyring=` and the on-demand `gpg --verify` (ADR-0142) use that file and nothing else. A mirror without keys keeps the shared `upstream-keyring.gpg`, so the catalog and existing installs are unchanged. With one shared keyring, the key of one vendor would vouch for every other vendor's repository; with one per mirror, a key only vouches for its own upstream.

`monitorflow-server mirror add --key-file <file>` (repeatable) creates a mirror with its own keys, and a mirror's detail lists their fingerprints. A dnf upstream's `repomd.xml` is still not checked by a signature (ADR-0142); for dnf the key matters on the servers, which check each package's signature with it, so a server's spec carries the vendor's key with MonitorFlow's.

### Templates and the free form

Templates fill the form for common vendors: Proxmox VE (without subscription and Enterprise), Proxmox Backup Server, Ceph, Docker CE, PostgreSQL (PGDG), EPEL, Grafana and Zabbix, then GitLab, GitLab Runner, Kubernetes, HashiCorp, Node.js (NodeSource), Microsoft, MariaDB, MySQL, MongoDB, Elastic, Redis, nginx, Caddy, Tailscale, Jellyfin and Wazuh. They are declarative files compiled into the server and added by pull request, never loaded at runtime (as the owner decided for discovery rules). Each gives the vendor's URL, suite and components, the URL of its key and the key's fingerprint, taken from the vendor's own documentation and cited in the file, and the distributions it serves with the URL and suite of each. A vendor that publishes no fingerprint is said so: it was then read from the key at the documented URL, which signs the repository. `scripts/check-repository-templates.py` checks a template with its real key and repository in containers of its distributions, and a template is added only after it passes. The person still sees and confirms the fingerprint of the key the server actually fetched. The free form takes everything else, a distribution the catalog lacks included.

### Assigning repositories

A repository is assigned to a site or a server, from the section "Additional repositories" of its Updates tab. A server gets the repositories of its site and its own. Its sources are then its distribution's mirrors when it uses them (`replace`, ADR-0074) plus its repositories, or its repositories alone next to its own sources (`add`). Each change sends every server concerned a `configure_sources`, or a `revert_sources` when nothing is left, through the backup and rollback of ADR-0032: a repository the post-check cannot reach puts the server back as it was. A server whose sources a campaign holds is skipped and told; its repositories are applied after the campaign. Campaigns pin mirrors only, a mirrored repository included; a direct repository has no snapshot to pin and is left out of a campaign's spec, so packages from it wait for the campaign's end.

The central server compares what each server should have with what the last command that succeeded gave it, a digest of its repositories kept in the command (field 10 below). A loop on the leader (ADR-0089) looks every minute and queues what is missing, so every cause is covered in one place: an assignment, a changed repository, a renewed login, an agent updated to a version that takes direct repositories, a server moved to another site or customer, a campaign that ended. The API runs the same step at once for the servers a request concerns. A change that failed on the server is told with the server's own words and not sent again until something changes or a person asks; one that expired because the server was offline is sent again when it is back.

Changes from other places keep the repositories: "use the mirrors", going back to its own sources, and the mirrors of the new release after a major upgrade. A major upgrade switches third-party repositories off, so those still assigned are sent again after it: assign the ones of the new release and remove the old ones.

A server that cannot take a repository says why and gets the others: another package family, Windows, no package manager, an agent too old. Assigning such a repository to the server itself is refused with the reason; to its site, the other servers get it. A site and a server each have at most 16.

### Protocol

Mirrored repositories need nothing new: they are mirrors, in `apt` and `dnf` of `ConfigureSources`. Direct ones are `ConfigureSources.direct` (field 8): URL, suite, components, architectures, their own key and optional credentials. Each direct repository names its own key only (`Signed-By` of its stanza, `gpgkey` of its file). apt then trusts the key for that repository alone; dnf adds it to rpm's keys at the first package it installs from there, where it counts for every package and stays after the repository is removed. Credentials go to files of mode 0600 owned by root: `/etc/apt/auth.conf.d/monitorflow-<slug>.conf` (`machine`, `login`, `password`), or two dnf variables in `/etc/dnf/vars` that the repository file names (`username=$monitorflow_…`). The dnf repository file itself stays readable: the agent is not root, and dnf leaves out a repository whose file it cannot read, so its updates would never be reported.

Fields 9 and 10 are the central server's own reading of what it sent: which mirrors are assigned repositories rather than the distribution's, and a digest of what was assigned. Agents ignore them. Fields 11 and 12 are kept for this decision.

A repository that does not work must not take the others with it: when the post-check fails, the agent puts the server back as the change found it, mirrors and other repositories included, and not only back to its original sources as before (ADR-0032). After a direct repository is added, apt must also still read all the server's sources together: the same repository already there by hand with another key would stop apt altogether, and is refused with apt's own words.

A major upgrade (ADR-0182) treats a direct repository like any third-party one.

The command queued in `commands` carries the repository's ID and says it needs a login, never the login itself: the dispatcher fills it in from the sealed column when it signs the command (ADR-0031), so the signed command holds it and the stored row does not. A repository removed before its command is sent leaves the login empty, which the agent refuses before touching anything.

An agent that does not know field 8 would skip it and report success. The agent says it writes direct repositories in `Hello.direct_repositories` (field 14), and the server sends them only to agents that say so; the Updates tab tells why otherwise.

### Rights and audit

Every creation, change, removal, assignment and unassignment is audited (`repository.create`, `repository.update`, `repository.delete`, `repository.assign`, `repository.unassign`), with the key's fingerprint and never the credentials. A repository is removed only once it is assigned to no site and no server. Whoever reads a site reads its repositories; the customer's administrators change them. Every route is in `/api/v1`, in the "updates" area of API keys, and in the OpenAPI document.

### Discovery

When discovery finds a Proxmox node, it would also recommend the Proxmox repository. Not done: discovery (ADR-0134) recommends checks only, and accepting one adds a check. A repository needs its key confirmed by a person and a place to go to, so it takes a kind of recommendation of its own.

### Rejected

- **Credentials in the URL** (`https://user:password@…`): apt prints source URLs, aptly keeps them in its database and they end up in logs.
- **Storing the password in the command row**: `commands` is read by the API, the audit details and the AI's context. Encrypting it to each agent's key needs a key agreement for no gain, as the command already travels over mTLS.
- **Templates in the database or fetched at runtime**: their URLs and fingerprints deserve a review, which a pull request gives.
- **A placeholder for the release's codename in apt suites**: one repository per codename is explicit and needs no mapping from versions to names.
- **Client certificates** (Red Hat's CDN entitlements): not covered. A host registered with `subscription-manager` already has its Red Hat repositories.

## Consequences

- Any apt or dnf repository can be used from the interface and the API, direct or through the mirror, with or without a login.
- Keys are pinned by fingerprint at every step: on the central server before a mirror sync, on agents before a key is installed (ADR-0032).
- A direct repository makes servers reach its upstream: a site without Internet access uses the mirror.
- The shared `upstream-keyring.gpg` remains for the catalog and for mirrors added without keys.

## Stages

1. `common::openpgp`, the per-mirror keyring and `mirror add --key-file`.
2. Repositories: model, sealed credentials and API.
3. Templates, and repositories through the mirror.
4. Direct repositories and credentials on agents (`ConfigureSources.direct`, `Hello.direct_repositories`), assignments.
5. The Repositories page and the Updates tab section.
6. Guides.

All six are done. The link with discovery is left out, for the reason given above.
