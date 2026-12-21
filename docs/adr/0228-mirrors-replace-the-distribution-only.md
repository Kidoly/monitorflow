# ADR-0228: The mirrors replace the distribution's entries only

Date: 2026-12-21
Status: accepted; amends ADR-0032 (package source configuration)

## Context

"Use the mirrors" on a server or a site (ADR-0074), pinned campaigns in `replace` mode (ADR-0038) and the mirrors put back after a major upgrade (ADR-0182) all send `configure_sources` in `replace` mode. Under ADR-0032 the root helper then moved `sources.list` and every `sources.list.d/*.list|*.sources` of apt into the backup, and wrote `enabled=0` in every section of dnf's other `.repo` files. Every third-party repository went with them. On a Proxmox VE host the Proxmox repository was set aside, and the Proxmox packages (kernel, QEMU, web interface) stopped getting updates; the same held for Docker CE, PostgreSQL's PGDG and any vendor repository. The web interface said so ("Its other package sources are set aside"), but the owner does not want the mirrors to cost a server its third-party updates.

## Decision

`replace` sets aside only the host's entries of the distribution the mirrors replace, recognised by their address. Third-party repositories stay on.

**The addresses.** `ConfigureSources` gets `replaces` (field 7): URL prefixes. The server fills it in `replace` mode with the upstream URL of each mirror of the spec and, for a mirror of the catalog (ADR-0067), every repository URL of its distribution and the usual addresses of that distribution:

| Distribution | Usual addresses |
| --- | --- |
| Debian | `*.debian.org/debian` (`deb.debian.org`, the `ftp.<country>.debian.org` mirrors), `*.debian.org/debian-security`, `security.debian.org`, `http.debian.net/debian`, `cdrom:` |
| Ubuntu | `*.archive.ubuntu.com/ubuntu` (the country and cloud mirrors), `security.ubuntu.com/ubuntu`, `cdrom:` |
| Rocky Linux | `mirrors.rockylinux.org/mirrorlist`, `dl.rockylinux.org/pub/rocky`, `dl.rockylinux.org/$contentdir`, `dl.rockylinux.org/vault/rocky` |
| AlmaLinux | `mirrors.almalinux.org/mirrorlist`, `repo.almalinux.org/almalinux`, `vault.almalinux.org` |

The agent compares them with each entry: an apt entry's URI, a dnf section's `baseurl`, `mirrorlist` and `metalink`. `http` and `https` are one; the host is compared without case, user or port, and a host written `*.debian.org` also matches the names under it; the path matches whole segments (`/debian` is not `/debian-security`), without the query; a bare scheme like `cdrom:` matches every URI of that scheme, so a leftover installation disc entry does not break `apt-get update` beside the mirror. The values are only compared, never written to a file; the agent refuses more than 64 of them, or one that is not such a prefix.

**Entry by entry.** In the files where they are, the helper switches off:

- apt, one-line format: the entry is commented out, after the line `# Disabled by MonitorFlow, which serves it from its mirror:`;
- apt, deb822: the stanza gets `Enabled: no`, after the same comment. A stanza is the distribution's when one of its URIs is;
- dnf: `enabled=0` in the sections at one of the addresses only, as before for every section.

A file keeps its mode and owner, and is recorded in the manifest as `disabled`, with its copy, as dnf's files were. An entry already off is left alone, so applying the same spec twice changes nothing. Entries of the distribution that the mirrors do not carry (Debian's `backports`, `contrib` and `non-free`, Rocky Linux's and AlmaLinux's `extras` or CRB) are at the same addresses and are switched off with the others, as they were before: the address tells the distribution from a vendor, a suite or a component does not (Proxmox and Docker name their suites `bookworm` too).

**The backup does not change.** Same directory, manifest, copies synced before the first change, revert byte for byte and rollback on a failed post-check (ADR-0032). The manifest also records the `replaces` it was made with: a spec with another list starts again from the originals, as another family or mode does. A server set on the mirrors before this decision therefore gets its third-party repositories back at its next `configure_sources`: the helper restores every file it set aside, then switches off the distribution's entries alone.

**Without `replaces`**, `replace` sets every other source aside as before: that is what an older server sends. An older agent ignores the field and keeps the old behaviour; the web interface does not tell them apart, and the deployment guide says so.

**Payloads sent again.** A campaign puts back a server's last `configure_sources` made outside campaigns (ADR-0038, ADR-0182). When that payload predates this decision, `replace` without `replaces`, the server adds the addresses before queuing it again, from the mirrors it names, so a campaign does not set the third-party repositories aside again.

**Campaigns.** A campaign pinned in `add` mode, as software installs from a mirror are (ADR-0188), is unchanged. A campaign pinned in `replace` mode follows the same rule: the third-party repositories stay on during its update, and their packages are updated with the others, at what their vendor serves, where before they were not updated at all.

**Major upgrades (ADR-0182).** On Debian, the helper now finds the third-party entries of a server on the mirrors in its files: it switches them off for the upgrade and leaves them off, with its own comment, as on a server without mirrors, and lists them beforehand in `third_party_sources`. The distribution's entries MonitorFlow switched off are comments or `Enabled: no` stanzas, which it leaves as they are; the copies in the backup still move to the new release, so going back to the server's own sources gives it the new release. Ubuntu and the RHEL family go back to their own sources first, as before; once upgraded, the mirrors of the new release switch off the distribution's entries only, and third-party ones stay as the upgrade tool left them (`do-release-upgrade` switches them off, leapp leaves them).

## Consequences

- A Proxmox VE, Docker or PGDG host on the mirrors keeps its vendor's updates.
- On a site without Internet, a third-party repository that stays on and cannot be reached makes `apt-get update` warn and dnf fail (`skip_if_unavailable` is off by default since EL 8): switch it off on the server, or copy it to a mirror.
- An entry of the distribution at an address MonitorFlow does not know, like a local cache or a `mirror+file:` list, stays on beside the mirror.
- A line added by hand to a file whose entries MonitorFlow switched off is lost when the sources are put back, as with dnf before: a source of its own file is kept.
- The list of usual addresses lives in the server's catalog, so a new one needs a server release, not an agent release.

## Rejected

- **Recognising the distribution by suite or component.** Vendors use the distribution's codenames, so `bookworm` alone would switch Proxmox off.
- **The agent's own list of addresses.** It would need an agent release for each new address and would not know the mirrors added with `mirror add`, whose upstream only the server has.
- **Moving the files that hold only the distribution's entries, and editing the others.** Two ways of doing the same thing, and a revert that differs by file.
- **Keeping every source aside for pinned campaigns.** `replace` would mean two things, and each campaign would swap a server between two kinds of backup, with a post-check each time.
