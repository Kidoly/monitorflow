---
title: "How to keep packages out of updates"
description: "Leave a kernel, a database or an app at its version when MonitorFlow updates your Linux and Windows servers: exclusions per site, per server and per campaign, with nothing written on the servers."
slug: exclude-packages-from-updates
lang: en
translation: exclure-des-paquets-des-mises-a-jour
---

# How to keep packages out of updates

Some packages must not move with the rest: a kernel you only reboot into once a quarter, the PostgreSQL version an application was tested with, a Flatpak app your users check first. MonitorFlow leaves them out of its updates, single or from a campaign, and writes nothing on the servers for it.

## What a rule names

- **Operating system**: a Linux package name or pattern, like `postgresql-16`, `linux-image-*` or `kernel*`, or on Windows a KB number, like `KB5034441`.
- **winget**: a winget package ID, like `Mozilla.Firefox`.
- **Flatpak**: an application ID or a ref, like `org.mozilla.firefox`.
- **Snap**: a snap name, like `lxd` or `core*`.

In Linux, Flatpak and Snap rules, `*` stands for any run of characters. KB numbers and winget IDs are named exactly, in any case. A rule made only of `*` is refused: to update nothing, run no update.

## Exclude on a site or a server

- **For every server of a site**: open the site's page, section **Exclusions**.
- **For one server**: open the server, **Updates** tab, section **Exclusions**. The site's rules are listed under the server's own, marked "From the site".

Choose the kind, type the name or pattern and click **Add**; **Remove** takes a rule out. Administrators of the customer can change them, and each addition and removal goes to the audit log.

In the server's **Updates** tab, a pending package that a rule matches is marked **Excluded** and no longer counts among the updates left to install.

## Exclude in a campaign

In the campaign form, under **What to install**:

- **Linux settings**: **Excluded packages**, and **Excluded Flatpak apps** and **Excluded snaps** when the campaign updates those apps. Separate names with spaces or commas.
- **Windows settings**: **Held updates** for KB numbers and **Held apps** for winget IDs, as before.

A campaign's rules add to those of each server and of its site. A package cannot be both named by the campaign and excluded by it: the form says so before saving. The campaign's page lists its exclusions.

## What happens on the server

MonitorFlow puts the rules of the site, the server and the campaign in the signed command, when it sends it: a rule added after a campaign was planned applies to its next batches.

- **Debian and Ubuntu**: apt upgrades every pending package except the excluded ones, which stay at their installed version. An upgrade that needs a newer version of an excluded package is left out too, and the command's output says which one and why, like `libncurses6 not upgraded: needs libtinfo6 (= 6.3-2ubuntu0.4)`.
- **RHEL, Rocky and Alma**: dnf runs with an `--exclude` for each rule.
- **Flatpak and Snap**: only the apps no rule matches are updated.
- **Windows**: KB rules join the held updates and winget rules the held apps.

Nothing stays on the server: no `apt-mark hold`, no `dnf versionlock`. An update run by hand on the server installs everything.

## Packages held on the server

Holds set by the server's own administrator (`apt-mark hold`, `dnf versionlock`) stay theirs. apt and dnf keep obeying them, and the **Updates** tab shows those packages as **Held on the server**. MonitorFlow never sets or lifts them: change them on the server.

## Older agents and relays

A Linux agent must know exclusions to apply them. As long as a rule concerns a server whose agent or relay is older, that server gets no update, and the campaign or the API says why: "agent does not know package exclusions yet; update the agent first". Update the agent and the relay first, under **Updates › Agent updates**. A server no rule concerns is updated as before.

## Over the API

Everything above is in the public API (`/api/v1`), described in its OpenAPI document:

- `GET` and `PUT /api/v1/sites/{id}/update-exclusions` and `/api/v1/servers/{id}/update-exclusions` read and replace a site's or a server's rules; a server's answer also lists its site's.
- A campaign takes its own rules in `exclude`, as `{"manager": "os", "pattern": "linux-image-*"}`; `manager` is `os`, `winget`, `flatpak` or `snap`.
- A single update, `POST /api/v1/servers/{id}/commands` with `apply_updates`, applies the server's and its site's rules, and the command's parameters list them in `exclude`.
