---
title: "How to add a package repository: Docker, GitLab or your own"
description: "Add a vendor's apt or dnf repository to MonitorFlow in a few clicks, or any other one from its address and signing key, and choose whether servers download from it directly or through the mirror."
slug: add-a-package-repository
lang: en
translation: ajouter-un-depot-de-paquets
---

# How to add a package repository: Docker, GitLab or your own

Your distribution does not carry everything: Docker, GitLab, PostgreSQL and many others publish their packages in repositories of their own. MonitorFlow knows the common ones, and takes any other apt or dnf repository.

Repositories are on **Updates › Package repositories**, also reached with **Docker, GitLab and others** on the **Linux mirrors** page. Administrators of a whole customer or of everything can add them.

## Example: Docker on Debian 13

1. Click **Add a repository**, then **Docker CE**.
2. In **Distribution of your servers**, choose **Debian 13**. MonitorFlow fills the address and reads the signing key at Docker's.
3. Check the fingerprint, then turn on **I trust this key**.
4. Click **Add the repository**.

It is named "Docker CE, Debian 13"; **Details** lets you change that. Servers on another release need their own repository: do it again for Ubuntu 24.04. On RHEL and its derivatives, one direct repository serves every release, and the form says which.

## Install it on your servers

Once the repository is added, MonitorFlow asks where to install it: choose a site or a server, then click **Install**. **Install on…** in the menu of its row does the same later.

- A site gives it to all its servers that can use it, those added later included.
- The list offers only the servers of its package format. Choose those of the distribution it is made for: Docker's repository for Debian 13 is not the one for Ubuntu 24.04.

**See where it stands** opens the server or the site, whose **Additional repositories** say whether it is in place. [How to put a package repository on your servers](put-repositories-on-servers.md) explains each state, what is written on the server and how to remove it.

## Example: GitLab

Choose **GitLab CE**, **GitLab EE** or **GitLab Runner**, then the distribution. GitLab signs its apt and dnf packages with different keys: MonitorFlow reads the right one.

Software with several supported versions, such as Kubernetes, MariaDB or Node.js, also asks for the **Version**. A repository gives the updates of that version only: for the next one, add its repository.

## Example: your own repository

Click **Another repository…**, then:

1. Say whether your servers run **Debian or Ubuntu**, or **RHEL, Rocky, AlmaLinux or Fedora**, and give a name, such as "Internal tools".
2. Give the **Address**. With apt, you can paste the whole line of the installation page, and the suite, components and architectures are filled from it:

   ```
   deb [arch=amd64] https://packages.example.com/debian trixie main
   ```

   With dnf, it is the `baseurl` of the `.repo` file, such as `https://packages.example.com/el/$releasever/$basearch`.
3. Give the **Signing key**: its address, such as `https://packages.example.com/key.asc`, or its text. Click **Read the key**, compare the fingerprint with the one the vendor publishes, then turn on **I trust this key**.
4. If the repository is private, turn on **This repository asks for a login**. The address must then start with `https://`. The login is kept encrypted and never shown again.

## The signing key

Servers install from a repository only the packages signed with its key, so the key matters more than the address. MonitorFlow always shows its fingerprint and saves nothing until you have confirmed it.

For the ready-made repositories, MonitorFlow compares the key with the one it knows and refuses any other. Some vendors publish no fingerprint: the form then says so, and that MonitorFlow checked that the key signs the repository.

## Direct or through the mirror

| | Direct | Through the mirror |
|---|---|---|
| Who downloads | Each server, from the vendor | This MonitorFlow server, once; servers take packages from it or from their relay |
| Good for | Servers with Internet access | Servers without Internet access, and campaigns that freeze versions |
| Who can use it | The servers of one customer | The servers of every customer |
| Who adds it | An administrator of the customer | A global administrator |

Through the mirror, the list says where the copy stands: **Up to date**, **Syncing** or **Last sync failed**. **Open its mirror** in the row's menu gives the details. A mirror copies one release and one processor type at a time. A repository without a suite, such as Kubernetes for Debian and Ubuntu, is direct only.

## Change or remove it

Both are in the menu at the end of the row. The address and the key of a mirrored repository cannot change, since the mirror's snapshots come from them: add another repository instead. A repository is removed only once nothing uses it, and its mirror goes with it.

## Over the API

Everything above is in the public API (`/api/v1`), described in its OpenAPI document:

- `GET /api/v1/repositories/templates` lists the ready-made repositories, with the address and suite for each distribution.
- `POST /api/v1/repositories/key` reads a key and answers its fingerprint, without saving anything.
- `GET` and `POST /api/v1/repositories`, then `GET`, `PATCH` and `DELETE /api/v1/repositories/{id}`, list, add, change and remove them.
