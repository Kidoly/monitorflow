---
title: "How to put a package repository on your servers"
description: "Add an apt or dnf repository next to the distribution's on one Linux server or on a whole site, with its own signing key and an optional login, see where it is in place, and take it back out."
slug: put-repositories-on-servers
lang: en
translation: mettre-des-depots-sur-les-serveurs
---

# How to put a package repository on your servers

A distribution does not carry everything: Docker, GitLab, PostgreSQL, Grafana and many others publish their packages in repositories of their own, and you may have yours. MonitorFlow adds such a repository to your Linux servers, next to their distribution's, and its packages then appear among the updates of each server.

## Before you start

The repository must exist in MonitorFlow, with its address, its signing key and a login if it needs one. It is added on **Updates › Package repositories** (see [How to add a package repository](add-a-package-repository.md)), or over the API. From there, **Install on…** puts it on a site or a server too. A repository that servers download from directly belongs to one customer; one copied through the mirror is shared by all of them.

## Add it to a server or a site

- **For one server**: open the server, **Updates** tab, section **Additional repositories**. The repositories of its site are listed too, marked "From the site".
- **For every server of a site**: open the site's page, section **Additional repositories**. Servers added to the site later get them as well.

Choose the repository and click **Add**. Administrators of the customer can do it, and each addition and removal goes to the audit log. A site and a server take at most 16 each.

A server's list offers only the repositories of its package format, apt or dnf. A repository is still made for one distribution and often one release: Docker's for Debian 13 is not the one for Ubuntu 24.04.

## Where it is

| State | What it means |
|---|---|
| In place | The server read the repository and installs from it |
| On its way | The server gets it at its next contact |
| Waiting | Something comes first: a campaign that has the package sources, a server that is offline, a mirror still being copied |
| Failed | The server could not use it. Its own words are shown, and its sources were put back as they were |
| Not possible | The reason is given: another package format, Windows, or an agent or relay that is too old |

A failure is not sent again by itself. Fix the cause, then click **Try again**. On a site, **Servers without it yet** lists the servers still to come and why.

## Remove it

Click **Remove** on its line. The server deletes the repository's file, its key and its login, and what MonitorFlow never touched stays. Packages already installed from it stay installed, without updates. A repository can be deleted from MonitorFlow only once no site and no server has it.

## What is written on the server

- **Debian and Ubuntu**: a file in `/etc/apt/sources.list.d`, its key in `/etc/apt/keyrings`, and the login, if any, in `/etc/apt/auth.conf.d`.
- **RHEL, Rocky and Alma**: a file in `/etc/yum.repos.d`, its key in `/etc/pki/rpm-gpg`, and the login, if any, in `/etc/dnf/vars`.

All their names start with `monitorflow`. Files that hold a login are readable by root only, and the login never appears in the commands, the audit log or the logs. On Debian and Ubuntu, each repository is trusted for its own key only: Docker's key does not vouch for GitLab's packages. On RHEL, Rocky and Alma, dnf adds a repository's key to rpm's own at the first package installed from it, and rpm then accepts that key for any package. It stays there after the repository is removed, like the packages: `rpm -qa 'gpg-pubkey*'` lists the keys, `rpm -e` removes one.

If the same repository is already on the server, set up by hand with another key, apt refuses to read both: remove the hand-made one first.

## During campaigns and major upgrades

A campaign pinned to a mirror snapshot sets these repositories aside while it runs, then puts them back: their packages wait for the end of the campaign. A major upgrade switches off every third-party repository, and MonitorFlow sends the ones still assigned again once it is done. Remove the repository of the old release and add the one of the new release.

## Over the API

Everything above is in the public API (`/api/v1`), described in its OpenAPI document:

- `GET` and `POST /api/v1/servers/{id}/repositories` list and add a server's repositories; `DELETE /api/v1/servers/{id}/repositories/{repository_id}` removes one.
- `POST /api/v1/servers/{id}/repositories/apply` tries again.
- The same routes exist under `/api/v1/sites/{id}/repositories`.
