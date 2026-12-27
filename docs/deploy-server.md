# Installing the server

## Getting started

1. On a Linux machine, as root:

   ```
   curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
   ```

   It installs Docker if it is missing, asks for the name browsers and agents use (and suggests one), generates the secrets, starts everything, offers to sign in to a Claude subscription for the AI (no by default, see [the guide](guides/use-your-claude-subscription.md)), and prints the address and a one-time link. Nothing to clone, build or edit.

2. Open the link and choose the administrator's name and password. You land on a site `main`, ready for servers.

3. Under Settings › Add servers, copy the install command and paste it on each server to monitor. They appear in the fleet within seconds.

Everything else happens in the web interface: Settings, at the bottom of the sidebar, gathers what can be changed, and each page says what it needs.

The rest of this page is reference. The server runs with Docker Compose: the server, the web interface behind Caddy, PostgreSQL, VictoriaMetrics and VictoriaLogs on one machine[^0051], and the updater that installs new releases from the web interface[^0056]. For agents, see [Installing the agent](deploy-agent.md).

## Requirements

- 2 vCPU and 4 GB of RAM for up to about 8,000 agents of 10 sensors each, as measured in the [load test](load-test.md) (more memory first beyond that), and disk for metrics and logs, kept 90 and 30 days by default (Settings › General changes that).
- Inbound ports: 443 and 80 for browsers, 7443 and 7445 for agents and relays (7445 for their first connection), 7480 (package mirrors and agent updates from the server's copy) for servers that use them, and UDP 2055, 6343 and 4739 for devices that send their traffic flows to the central server rather than to a relay (open only while one does, ADR-0184). The installer stops and names a port that is taken.
- For the installer and updates from the web interface: outbound HTTPS to `github.com` and the download hosts it sends to (`*.githubusercontent.com`), `ghcr.io` and Docker Hub, or to your own copy of the releases (see [Offline servers](#offline-servers)), and disk for the backups taken before each update.
- Every flow in and out, with the setting that changes its port, is in [Network flows](network-flows.md). The installer does not open the machine's firewall, and Docker's rules for published ports come before ufw's.
- For notifications on phones: outbound HTTPS, direct rather than through a proxy, to the push services of the phones' browsers (`web.push.apple.com` and its subdomains, `fcm.googleapis.com`, `updates.push.services.mozilla.com`, `*.notify.windows.com`). Without it, phones still work on the network but get no notifications; email and chat are not affected. See [How to get MonitorFlow alerts on your phone](guides/alerts-on-your-phone.md) and [ADR-0186](adr/0186-phones-and-push-notifications.md).
- The `updater` service mounts the Docker socket, `/var/run/docker.sock`, which gives it root on the machine. It has no listener and only installs releases signed by the project's key. With rootless Docker, set `DOCKER_SOCKET` in `deploy/.env` to your socket.
- OpenSSL 3, which the installer needs to check the release signature: Debian 12, Ubuntu 22.04, RHEL 9 and later have it[^0127].

The installer installs Docker with [Docker's official script](https://get.docker.com), which covers Debian, Ubuntu, Fedora, RHEL, CentOS and Rocky. On another distribution, install Docker Engine 23 or later and its compose plugin first, then run the installer.

## The installer

Everything lives in `/opt/monitorflow/deploy`: the compose file, and `.env` with the settings and the two database passwords. Commands on this page that start with `docker compose -f deploy/…` or `deploy/restore.sh` run from `/opt/monitorflow`.

- **Without a terminal**, as under automation, it uses `MF_PUBLIC_NAME`, or its guess: the machine's full name if that resolves to a public address, else its IP address. To choose: `curl … | sudo MF_PUBLIC_NAME=monitor.example.com sh`.
- **Run it again at any time.** Settings and secrets stay, the stack comes back up, and a newer release is installed through the updater, with a backup and a rollback. The compose file follows the release. After editing `.env`, run it again too.
- **Changing the name:** edit `DOMAIN` and `SERVER_NAMES` in `.env` and run the installer again. It chooses the browser certificate for the new name, and the server's certificate gets the new names as it starts. Keep the old name in `SERVER_NAMES` and in your DNS while servers and relays reach the central server by it: it is in their configuration (`upstream_url`). New install commands use the first name of `SERVER_NAMES`, unless Settings › General names another under Server address.
- **Moving to a new machine:** on the old one, take a backup (Settings › Backups, **Back up now**) and download it. On the new one, `curl … | sudo sh -s -- --restore monitorflow-backup-….tar.gz` installs, then restores the backup. Give the old server's name, so agents find it, and point that name to the new machine in your DNS; if agents reach the old server by its IP address, give the new machine that address. Then remove the old one.
- **Removing it:** `curl … | sudo sh -s -- --uninstall` removes the containers and, on a terminal, asks whether to delete the data. Without a terminal, or if you press Enter, the data stays in Docker volumes and `.env` stays too, and running the installer brings all of it back. `--uninstall --purge` deletes them without asking, but not a `BACKUP_DIR` outside `/opt/monitorflow`. Docker stays installed.
- It checks `SHA256SUMS.sig` against the release keys it carries, with OpenSSL 3, and so the compose files and the image digests of `images.json`[^0056]; on a machine without OpenSSL 3 it stops before installing anything[^0127]. `MF_VERSION=0.2.0` installs a given release, and `MF_DOWNLOAD_URL` a copy of the release files on your own https server, which then also serves updates.

On the first start the server creates its CA and its own certificate for `SERVER_NAMES` in the `serverdata` volume, and `db-certs` the certificates of the database link in `dbcerts`. `storage-certs` has that CA issue the certificate of VictoriaMetrics and VictoriaLogs, and creates their password, in `storagetls`; the server renews the certificate by itself[^0087]. A name added to `SERVER_NAMES` later gets a new server certificate at the next start. That certificate, which agents and relays connect to, lasts 90 days and is issued again only at a start that finds it within 30 days of its end. Updates and reboots restart the server; one that ran for two months without either needs `docker compose -f deploy/docker-compose.yml restart server`.

## Setup link

The installer prints the one-time setup link, and so does the server in its log while no user exists[^0071]. It works once and for 24 hours. The link is the whole address, with the part after `#`: the bare address leads to a page that says it has no setup link. To print a new one, run the installer again or, from any directory:

```
sudo docker compose -f /opt/monitorflow/deploy/docker-compose.yml exec server monitorflow-server setup-link
```

The same command line creates users and single-use tokens, for scripts: `monitorflow-server user add` and `token create`, with `--help`. To create the first administrator without a browser, `user add --username admin --role admin` asks for the password twice (or reads it from the first line of its input).

Release 0.16.1 lost the link's code when the browser's language was not English, and showed the page without a setup link; 0.16.2 fixes it. On 0.16.1, open the link in an English browser, or create the administrator with `user add`.

## Agent releases on the server

The server serves agent releases to servers at `https://<DOMAIN>/agent/<version>/` and `https://<DOMAIN>/agent/latest/`[^0054], and to self-updating agents[^0053]. It holds only the releases you import. In the web interface, open Settings › Server update, then under **Import a release** choose every asset of a release downloaded from its GitHub page, or give the URL of a directory holding them on a web server of your site. The import checks the release signature against the keys built into the server, then every file, and needs no Internet access.

From a shell, for scripts, copy the files to the central server first. The server's container is read-only, so they go through `tar`, as the installer sends them:

```
tar -C ./monitorflow-0.3.0 -cf - . | docker compose -f deploy/docker-compose.yml exec -T server \
  sh -c 'rm -rf /tmp/release && mkdir /tmp/release && tar -C /tmp/release -xf -'
docker compose -f deploy/docker-compose.yml exec server monitorflow-server agent-release import --dir /tmp/release
docker compose -f deploy/docker-compose.yml exec server monitorflow-server agent-release list
```

An update of the server from the web interface imports its release this way by itself ([Updating](#updating)).

Then choose "This server" as the default install source under Settings › Add servers, **Advanced options**, **Default install source**, or set `AGENT_INSTALL_SOURCE=central` in `deploy/.env`. Releases stay in the `mirrors` volume.

The web image's Caddy forwards `/agent/*` to the server like `/api/*`. With a reverse proxy of your own, forward both paths to the API listener.

## Browser certificate

The installer chooses from the name, says which it chose, and needs nothing from you[^0068]:

- **A name that resolves to a public address** gets a public certificate by ACME, which needs ports 80 and 443 reachable from the internet and outbound HTTPS to Let's Encrypt. If no certificate comes within two minutes, the installer says so and uses the server's own CA for now. Open the ports and run it again.
- **An IP address, an internal name like `.lan`, or a name with no public address** gets a certificate from the server's own CA. Open `http://<name>/trust/` once on each device: the page has the certificate and the steps for each system. It arrives unencrypted, so check that it shows the fingerprint the installer printed.

That CA belongs to the web service and lives in the `caddydata` volume, apart from the certificate authority agents and relays use. The web service renews its certificate by itself, from either source.

The choice is `WEB_CERTIFICATE` in `deploy/.env`. Running the installer again chooses again, so a name that gets public DNS later moves to ACME. Port 80 serves the ACME challenge and that page, and sends everything else to HTTPS.

## Data and backups

Volumes are prefixed with the project name, like `monitorflow_serverdata`.

| Volume | Holds |
| --- | --- |
| `serverdata` | The built-in CA, the server's certificate, the command signing key, the secrets key. Without it every agent and relay must be installed again, and the passwords and webhook URLs of notifications, integrations and AI entered again |
| `mirrors` | Package mirrors and their signing key, and the agent release cache. Tens to hundreds of GB once in use |
| `pgdata-19` | PostgreSQL 19's data: inventory, configuration, campaigns, incidents, audit log. One volume per major version: after a move to a new one, the previous volume (`pgdata` for PostgreSQL 17) stays 7 days[^0196] |
| `vmdata`, `vldata` | Metrics and logs |
| `dbcerts` | Certificates of the database link, created again when the volume is empty |
| `storagetls` | Certificate, key and password of the links to VictoriaMetrics and VictoriaLogs, created again when the volume is empty |
| `caddydata` | Caddy's certificates and CA. Not in backups: after a restore on a new machine, devices trust the new CA from `/trust/` |
| `backups` | Backups: daily, on request and before each update, the 7 newest kept; `BACKUP_DIR` in `deploy/.env` puts them in a directory of the machine instead, which the updater makes `root:root`, mode `0700`: copy them from there, as the page cannot download them[^0129] |
| `update`, `updater` | Update requests and status, and the updater's own state |
| `claude` | Claude Code and its sign-in, for AI through your Claude subscription[^0222]: empty until `monitorflow-server claude-login` runs. Not in backups, so no backup holds your Claude sign-in: after a restore on another machine, run that command again |

The updater backs up the database and `serverdata` every day and keeps the 7 newest backups[^0058]: the first one 5 minutes after it starts, then a day after the last one that succeeded, or an hour after one that failed. **Settings › Backups** shows the last one and when the next one runs, takes one now (**Back up now**) and downloads any of them. A backup holds the CA keys and the secrets key, which opens the passwords, webhook URLs, signing secrets and AI key stored in the database[^0125]: whoever has the file can impersonate the server and reach those services, so keep copies somewhere safe. A copy of the database alone does not reveal them. Metrics, logs, the mirror repositories and the `claude` volume are not in backups; the mirror signing key is.

To restore one, on a fresh install or on this one, copy it to the central server and run `deploy/restore.sh <file>` from `/opt/monitorflow`. It stops the server and the web interface, replaces the database and `serverdata`, and starts everything again; data written since the backup is lost. It refuses a backup taken by a newer release than the installed one. On a first central server that shares its database ([Adding a central server](#adding-a-central-server)), name both compose files: `COMPOSE_FILE=/opt/monitorflow/deploy/docker-compose.yml:/opt/monitorflow/deploy/docker-compose.shared.yml deploy/restore.sh <file>`. The server's database role and its rights are not taken from the backup: they are created again when the server starts, as at every start[^0109]. The audit log comes back as it was in the backup, with its hash chain, which still verifies: entries written after the backup are gone, and the chain cannot show it. A hash of the newest entry copied earlier from `audit verify` can: `SELECT seq, id FROM audit_log WHERE hash = decode('<hash>', 'hex')` finds the entry while it is still there. Restore whole backups only: tables restored apart, or audit rows loaded by hand, break the chain or rewrite its hashes[^0236]. A backup taken before the certificate authority changed brings the old one back, and the restore says so: servers and relays that moved cannot connect to it.

The certificate authority in `serverdata` lasts 10 years. **Settings › Certificate authority** changes it in one click (**Start the change…**), and the server starts a change by itself six months before it expires; every server and relay moves to the new one over its own connection, with nothing to do on them[^0088]. Use **Emergency change** if its key may have leaked. Install commands made before a change stop working after it: copy new ones. With added central servers, the change refuses while they run: see the end of [Adding a central server](#adding-a-central-server).

## Updating

### From the web interface

The server looks for a new release once a day. When it finds one, global administrators see a line above every page that leads to this update, and channels that cover everything get one notification. On a server without Internet access nothing happens and nothing complains. With a subscription, whose license key is under Settings › License, the server is offered tested releases, once they ran longer; without one, every release as soon as it is published[^0147].

In **Settings › Server update** (global administrators):

1. **Check for updates.** The server fetches the latest release from GitHub, or from `RELEASE_URL` when set (else `AGENT_DOWNLOAD_URL`), checks its signature and shows the version, the release notes and what changes: the server, the web interface, the updater and the agent release.
2. **Update to …**, then confirm. The updater:
   - verifies the release again with the keys built into it, and refuses anything that is not newer than the running server;
   - pulls the release's images by digest;
   - takes a backup (`monitorflow-backup-<time>-update.tar.gz`), as on the Backups page;
   - pins the images in `deploy/.env` (`SERVER_IMAGE`, `WEB_IMAGE`, `UPDATER_IMAGE`, `MIRROR_IMAGE`);
   - applies database migrations with the new version, as the role that owns the database (the `db-migrate` service)[^0109];
   - recreates `server`, `web` and the mirror tools (`mirror`) and waits until the server is healthy and reports the new version;
   - adds the release's agents to the server's cache, so agents can follow[^0053];
   - replaces itself last;
   - when the release changes `docker-compose.yml`, the new updater puts it in place, restarts what it changes, and checks that the server reaches its metrics and logs. If that fails, it puts the previous file back, and the page says so[^0087]. When the file moves to a new PostgreSQL major version, the database moves first: see [below](#a-new-postgresql-version).

The update is audited (`server.update`). The page follows it, keeps the last status while the server and the web interface restart, and shows the result; reload the page afterwards to get the new web interface. Pages open elsewhere show a banner to reload within five minutes. Agents and relays reconnect by themselves.

**Automatic update**, on the same page, does this by itself every day at the time you choose, in the time zone you choose[^0246]. It is off until you turn it on. When there is a new release, the server installs it as above, backup and rollback included, and restarts for a few minutes. If the release source or the updater does not answer, it tries again for an hour, then the next day. A version that was rolled back is not tried again by itself: use **Update to …**, or wait for the next release. The history shows these updates as asked by "automatic update". Leave it off with several central servers: each added one needs the installer after every update.

A deployment built from a checkout ([below](#from-a-checkout)) updates the same way: the first update switches it to the published images.

The compose file follows the release, data kept; local changes belong in `deploy/docker-compose.override.yml`. Compose reads that file only when a command names it, and the installer names only its own files: start the stack with `docker compose -f deploy/docker-compose.yml -f deploy/docker-compose.override.yml up -d --wait`, which updates from the web interface then keep, and run that again after each run of the installer. A checkout keeps its own: `git pull`, then `docker compose -f deploy/docker-compose.yml up -d --wait`.

### A new PostgreSQL version

PostgreSQL cannot read data that another major version wrote. A release whose compose file runs a new one, like PostgreSQL 19 after 17, moves the database during the update, by itself[^0196]. The new updater:

- stops the server and the web interface, and keeps other central servers out of the database;
- takes a backup, as on the Backups page, and starts the new version on a volume of its own (`pgdata-19`), where it loads that backup;
- counts the rows of every table on both versions, and goes on only if they are equal;
- starts everything on the new version.

The server is stopped for the time of a backup and a restore: minutes for most databases. The disk needs twice the database's size; with less free, nothing starts and the page says so. The page shows the move under **Database**: from and to which version, the tables and rows counted, and the previous version's volume, which stays as it was for 7 days and until a backup of the new database succeeds, then is removed.

If anything fails, the updater removes the new version and its volume, puts the previous compose file back and starts the previous version on its volume, which nothing wrote to: the server runs as before the update, and the page says why. The next update tries again. To try now, on the central server:

```
cd /opt/monitorflow
docker compose -f deploy/docker-compose.yml stop updater
docker compose -f deploy/docker-compose.yml run --rm --no-deps updater install-compose
docker compose -f deploy/docker-compose.yml up -d --wait
```

Running the installer again does the same. On a server that shares its database with other central servers, add `-f deploy/docker-compose.shared.yml` after the first file.

### The server's database role

The server runs on `monitorflow_app`, a PostgreSQL role that owns no table and is not a superuser: it can add to the audit log and the remediation history and read them, not change or delete them, nor switch off what protects them[^0109]. Both are hash-chained: each audit log entry carries the hash of the one before it and its own, so an entry changed, removed or added by whoever can switch those protections off breaks the chain[^0236]. To check it:

```
docker compose -f deploy/docker-compose.yml exec server monitorflow-server audit verify
```

It says "Audit log intact" with the hash of the newest entry, or which entry breaks the chain and why, and in that case exits 1. Copy that hash somewhere outside the server from time to time: the chain alone cannot show that someone with the owner's password removed the newest entries or rewrote every entry after a point, an old hash can. Entries written before the update that brought the chain have no hash of their own; they are covered together by the first chained entry, and a check says that one of them changed, not which. `monitorflow`, the role that owns the database, is used by the one-shot `db-migrate` service before each start, and by backups and restores. `deploy/.env` holds a password for each: `POSTGRES_PASSWORD` and `POSTGRES_APP_PASSWORD`. To change the second, edit it and run the installer again: the role follows.

A server installed before this gets there by itself. The first update from the web interface ends with the updater adding `POSTGRES_APP_PASSWORD` to `deploy/.env` and putting the new compose file in place, which creates the role and restarts the server on it; the installer does the same when run again. If that last step fails, the updater puts the previous compose file back and the server keeps running as before, on the owner role, with a warning in its log at each start. A checkout needs the line added by hand: compose stops with "set POSTGRES_APP_PASSWORD in .env" until then. Added central servers need a new join file, once: see [Adding a central server](#adding-a-central-server).

### When an update fails

If the new version does not become healthy, the updater puts the previous images back in `deploy/.env` and restarts them. Nothing else is needed when no migration ran: the page says that the previous version runs again with the same data.

Migrations are forward-only: a server refuses a database migrated by a newer version. If the new version had already migrated the database when it failed, the previous version cannot start on it, and the page says so and names the backup. Restore it as below. Data written between the backup and the failure is lost.

### Restoring after a failed update

Download the backup named on the page from **Settings › Backups** (with `BACKUP_DIR`, take it from that directory), then on the central server, from `/opt/monitorflow`: `deploy/restore.sh <file>`. That backup is kept until the next update, whatever its age.

### Offline servers

Without Internet access, Check for updates says that no update can be checked. Update by hand with the same updater, which still verifies the release, backs up the database and rolls back:

1. On a machine with access, download the release files into a directory: at least `SHA256SUMS`, `SHA256SUMS.sig`, `VERSION`, `images.json` and `monitorflow-server-compose.tar.gz`, and the agent files for the agent cache (`https://github.com/Kidoly/monitorflow/releases/download/v<version>/<name>`).
2. In that directory, pull the images of `images.json` and those of PostgreSQL, VictoriaMetrics and VictoriaLogs that the release's compose file names, for the server's platform, and save them:
   ```
   { jq -r '.images[]' images.json
     tar -xzOf monitorflow-server-compose.tar.gz deploy/docker-compose.yml \
       | sed -n 's/^ *image: \([^$]*@sha256:[0-9a-f]*\)$/\1/p'; } >images.txt
   for ref in $(cat images.txt); do docker pull --platform linux/amd64 "$ref"; done
   docker save --platform linux/amd64 -o monitorflow-images.tar $(cat images.txt)
   ```
3. Copy the directory to `/opt/monitorflow/release` on the server, and the archive next to it. From `/opt/monitorflow`, load the images and run the update:
   ```
   docker load -i monitorflow-images.tar
   docker compose -f deploy/docker-compose.yml run --rm -v "$PWD/release:/release:ro" updater update --dir /release
   ```
4. Put the release's compose files in place, which moves the database when they change PostgreSQL's major version[^0196], then start everything:
   ```
   docker compose -f deploy/docker-compose.yml stop updater
   docker compose -f deploy/docker-compose.yml run --rm --no-deps updater install-compose
   docker compose -f deploy/docker-compose.yml up -d --wait
   ```

Loaded images keep their digests only with Docker's containerd image store, the default of new installations since Docker Engine 29 (`docker info -f '{{.DriverStatus}}'` lists `io.containerd.snapshotter.v1`). With the older store the updater cannot find them by digest and tries to pull them, which fails offline; the update then stops before changing anything.

To serve releases to several offline servers, copy the release files to a web server of the site and set `RELEASE_URL` in `deploy/.env` (http or https: the signature protects the files). The images still come from the archive. A server with a subscription is offered tested releases: it also needs `tested.json` and `tested.json.sig` from the latest GitHub release in that directory, and finds no release without them; the release they name must be the one the directory holds.

### From a checkout

To run your own builds instead of the published images, you need Docker with the compose and buildx plugins (the images use BuildKit features):

```
git clone https://github.com/Kidoly/monitorflow.git && cd monitorflow
cp deploy/.env.example deploy/.env && chmod 600 deploy/.env
# Set DOMAIN, SERVER_NAMES, POSTGRES_PASSWORD and POSTGRES_APP_PASSWORD
# (openssl rand -hex 24, once for each), and WEB_CERTIFICATE=internal
# for an IP address or a name without public DNS.
docker compose -f deploy/docker-compose.yml up -d --build --wait
```

The first build compiles the server and the web interface, which takes several minutes. To update, `git pull` and run the last command again.

A checkout does not move the database to a new PostgreSQL major version: the volume of the new version starts empty. Before pulling one, take a backup (**Settings › Backups**, **Back up now**) and download it; after `up`, restore it with `deploy/restore.sh <file>`. The previous version's volume stays until you remove it.

The `db-migrate` service applies database migrations before the server starts. Remove the `*_IMAGE` lines from `deploy/.env` first if an update had pinned published images; going back to a build older than the release you ran is a downgrade, which the database refuses.

## Adding a central server

*Enterprise edition (ADR-0100).* A second central server on the same database keeps MonitorFlow working when one machine stops: agents, relays and browsers reach either under the same name, and alerts, notifications and updates go on from the other (ADR-0089). A single central server needs none of this, and no license key.

1. Install the license key of your Enterprise subscription under Settings › License. It says how many central servers it allows, the first one included.
2. On the first central server:

   ```sh
   curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh -s -- --add-server
   ```

   It checks that the license has room, publishes PostgreSQL, VictoriaMetrics and VictoriaLogs on this machine's address (ports 5432, 8428 and 9428, each with TLS and a password; `MF_SHARE_ADDRESS` picks another address), and writes `/root/monitorflow-join.tar`. That file holds the keys of the certificate authority, the secrets key and the password of the server's database role, not the database owner's: copy it to the new machine over SSH, and delete both copies once done. Allow only the added central servers to reach those three ports, on a firewall in front of the machine: Docker opens them ahead of ufw ([Network flows](network-flows.md#several-central-servers)).
3. On the new machine, with the file in the current directory:

   ```sh
   curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh -s -- --join monitorflow-join.tar
   ```

   It runs the server and the web interface only, on the first machine's database and stores. It never changes the database's schema: the first central server does, which is why that one is updated first. The server starts only if the license has a place for it; otherwise both commands say why and change nothing.
4. Add the new machine's address to the public name in your DNS, so the name has one address per central server. Agents and relays try each address; nothing changes on them.

Once added, a central server keeps running and restarting even after the license expires or is removed: expiry only stops adding others, and administrators see a notice. Settings › License lists the central servers added; removing one there frees its place for another.

A central server added before the server had a database role of its own[^0109] was given the database owner's password, which PostgreSQL no longer accepts from another machine. After updating the first central server, run `--add-server` on it again, copy the new file to each added machine and run `--join monitorflow-join.tar` there once. Until then the added central server cannot connect to the database, and the installer run on it with no option says so and changes nothing. Then change `POSTGRES_PASSWORD` on the first central server, since the old one was on those machines: `docker compose -f deploy/docker-compose.yml exec postgres psql -U monitorflow -c "ALTER ROLE monitorflow PASSWORD '<new>'"`, the same value in `deploy/.env`, and the installer again.

A central server added before the stored secrets were sealed[^0125] does not have the secrets key, and never makes one of its own. After updating the first central server, run `--add-server` on it again, copy the new file to each added machine and run `--join monitorflow-join.tar` there once. Until then the installer run on it with no option says so and changes nothing.

AI through a Claude subscription runs Claude Code on each central server, signed in on each: run `sudo docker exec -it monitorflow-server-1 monitorflow-server claude-login` on every machine[^0222].

What stays on the first central server: backups, updates from the web interface, package mirrors and the metric and log stores. After updating it, run the installer again on each added central server, with no option, to bring it to the same release. Changing the certificate authority refuses while several central servers run: stop the added ones, change it, then on each run the installer with `--uninstall --purge`, and `--join` with a new join file.

## Other settings

Settings › General changes these with no file and no restart, each change in the audit log. Each default suits most servers.

| Setting | Default | Locks it in `deploy/.env` |
| --- | --- | --- |
| Server address, in install commands | The first name of `SERVER_NAMES` | None |
| Package address | `http://DOMAIN:MIRROR_PORT` | `MIRROR_PUBLIC_URL` |
| Sign out after | 12 hours | `SESSION_LIFETIME`, in seconds |
| Sign out when idle for | 30 minutes | `SESSION_IDLE_TIMEOUT`, in seconds |
| Data retention, metrics | 90 days | `METRICS_RETENTION` |
| Data retention, logs | 30 days | `LOGS_RETENTION` |

The default install source of agents is under Settings › Add servers, **Advanced options**, **Default install source**: GitHub, or the custom URL when `AGENT_DOWNLOAD_URL` is set. `AGENT_INSTALL_SOURCE` locks the source, and `AGENT_DOWNLOAD_URL` the custom URL.

A locked value shows as locked, with the line to remove[^0069]. After editing `.env`, run the installer again. Retention takes effect by restarting VictoriaMetrics and VictoriaLogs for a few seconds, through the updater; a shorter value deletes older data.

Every other server setting has a `MONITORFLOW_*` variable (see `deploy/config/server.example.toml`). `deploy/.env` fills in only the variables the compose file names: set the others in the `environment` of `server` in `deploy/docker-compose.override.yml`, started as [Updating](#from-the-web-interface) says. For sections that need files, like `[ai]` with its `api_key_file`, which then takes precedence over the web interface, or `[[proxmox.clusters]]`, mount your own `server.toml` at `/etc/monitorflow/server.toml`, and the files it names, in the same override file. The variables the compose file sets still apply on top.

## Limits

- VictoriaMetrics and VictoriaLogs are reached over TLS with a certificate of the built-in CA, and a password[^0087], on an internal Docker network that is never published[^0051]. PostgreSQL is reached over TLS, by a role that cannot change the schema or rewrite the audit log[^0109]; its owner role is accepted only from the Docker networks of the database container.
- The API listens in plain HTTP on the `front` network, reached by the web service only; its `X-Forwarded-For` is believed from that service alone, so a local user who reaches the API directly is counted as their own address by the sign-in limits[^0110].
- The server image trusts the release keys of `deploy/release-keys.pem` at build time; imports of releases signed with another key are refused.
- Whoever has root on the machine, the Docker socket or `deploy/.env` has the database owner's rights and can rewrite the audit log. The server's database role only bounds what the server process and its SQL can do.

[^0051]: [ADR-0051: Production compose and the server's storage links](adr/0051-production-compose.md)
[^0053]: [ADR-0053: Signed releases and agent self-update](adr/0053-agent-self-update.md)
[^0087]: [ADR-0087: TLS to the metric and log stores](adr/0087-tls-to-the-metric-and-log-stores.md)
[^0054]: [ADR-0054: Agent install sources](adr/0054-agent-install-sources.md)
[^0246]: [ADR-0246: The server updates itself at a chosen time](adr/0246-the-server-updates-itself-at-a-chosen-time.md)
[^0056]: [ADR-0056: Updating the central server from the web interface](adr/0056-server-update.md)
[^0058]: [ADR-0058: Daily backups and restore](adr/0058-backups.md)
[^0068]: [ADR-0068: Browser certificate without a terminal](adr/0068-browser-certificate.md)
[^0069]: [ADR-0069: Settings page](adr/0069-settings-page.md)
[^0071]: [ADR-0071: First-run setup in the browser](adr/0071-first-run-setup.md)
[^0088]: [ADR-0088: Changing the certificate authority](adr/0088-changing-the-certificate-authority.md)
[^0109]: [ADR-0109: The server runs on a database role that owns nothing](adr/0109-database-roles.md)
[^0110]: [ADR-0110: Trusted proxies for the client's address](adr/0110-trusted-proxies.md)
[^0125]: [ADR-0125: Outbound secrets are sealed at rest](adr/0125-secrets-sealed-at-rest.md)
[^0127]: [ADR-0127: The server installer always checks the release signature](adr/0127-server-installer-requires-signature.md)
[^0129]: [ADR-0129: A host backup directory belongs to root alone](adr/0129-private-host-backup-dir.md)
[^0147]: [ADR-0147: Subscription tiers, their license key and the tested channel](adr/0147-subscription-tiers-and-the-tested-channel.md)
[^0196]: [ADR-0196: Moving the database to a new PostgreSQL major version](adr/0196-postgresql-major-versions.md)
[^0222]: [ADR-0222: AI through a Claude subscription](adr/0222-ai-through-a-claude-subscription.md)
[^0236]: [ADR-0236: The audit log is hash-chained](adr/0236-hash-chained-audit-log.md)
