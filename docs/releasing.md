# Releasing

How a maintainer publishes releases: the agent and relay files (ADR-0052, ADR-0055), the server, web and updater images (ADR-0056), and keeps the release signing key (ADR-0053).

## The signing key, once

Agents install a new binary only when `SHA256SUMS.sig` verifies against a key in `deploy/release-keys.pem`, compiled into them. The private key stays off every server and host. GitHub Actions reads it from the `release` environment. Only a job running on a `v*` tag can use that environment, and only after the maintainer approves the job (ADR-0128).

### The environment and the tag rule

Once per repository, as an admin. Create the `release` environment: the maintainer must approve each job, and only `v*` tags may use it:

```
gh api -X PUT repos/Kidoly/monitorflow/environments/release --input - <<JSON
{"reviewers": [{"type": "User", "id": $(gh api users/Kidoly -q .id)}],
 "prevent_self_review": false,
 "deployment_branch_policy": {"protected_branches": false, "custom_branch_policies": true}}
JSON
gh api -X POST repos/Kidoly/monitorflow/environments/release/deployment-branch-policies \
  -f name='v*' -f type=tag
```

`prevent_self_review` stays off because the maintainer who pushes the tag is also the one who approves it.

Then protect `v*` tags: only admins may create, move or delete them.

```
gh api -X POST repos/Kidoly/monitorflow/rulesets --input - <<'JSON'
{"name": "Release tags", "target": "tag", "enforcement": "active",
 "conditions": {"ref_name": {"include": ["refs/tags/v*"], "exclude": []}},
 "rules": [{"type": "creation"}, {"type": "update"}, {"type": "deletion"}],
 "bypass_actors": [{"actor_type": "RepositoryRole", "actor_id": 5, "bypass_mode": "always"}]}
JSON
```

(`actor_id` 5 is the Admin role.) Check with `gh api repos/Kidoly/monitorflow/environments/release` and `gh api repos/Kidoly/monitorflow/rulesets`.

### The key

On a trusted machine, with OpenSSL 3:

```
umask 077
openssl genpkey -algorithm ed25519 -out monitorflow-release.pem
openssl pkey -in monitorflow-release.pem -pubout >>deploy/release-keys.pem
gh secret set RELEASE_SIGNING_KEY --repo Kidoly/monitorflow --env release <monitorflow-release.pem
```

Never set it as a repository secret (without `--env`). Every workflow run on any pushed branch can read a repository secret. `gh secret list --repo Kidoly/monitorflow` must not list it, and `gh secret list --repo Kidoly/monitorflow --env release` must.

Then:

1. Keep `monitorflow-release.pem` offline, for example encrypted on two separate media (`openssl pkey -in monitorflow-release.pem -aes256 -out monitorflow-release.enc.pem`), and delete the clear copy. Without it nobody can publish a release the agents accept; with it anyone can.
2. Commit `deploy/release-keys.pem` with the new public key, in a pull request like any other change. Releases built from that commit trust it.

Check the pair before the first release: `openssl pkey -in monitorflow-release.pem -pubout` must print the key you committed.

### Moving a repository secret to the environment

A repository set up before ADR-0128 has the key as a repository secret. Create the environment as above, then, from the offline copy of the key:

```
gh secret set RELEASE_SIGNING_KEY --repo Kidoly/monitorflow --env release <monitorflow-release.pem
gh secret delete RELEASE_SIGNING_KEY --repo Kidoly/monitorflow
```

Do this before `release.yml` asks for the environment, or the next tag fails at signing.

## The license key pair

License keys (ADR-0100, ADR-0147) are signed with a key pair of their own, never the release key: whoever holds one must not be able to sign the other. The private key stays on the owner's machine. It never goes to GitHub, CI, a server or anyone else.

Once, on that machine, with OpenSSL 3:

```
scripts/license-keypair.sh ~/monitorflow-license
```

It writes `~/monitorflow-license/license-signing.pem`, readable by you only, and prints the public key. Append that block to `ee/license-keys.pem` and merge it like any change: releases built from that commit accept the licenses it signs. Keep the private key offline with a backup, encrypted as for the release key.

### Issuing a license key

For each subscription, on the same machine, with OpenSSL 3 and jq:

```
scripts/license-sign.sh --key ~/monitorflow-license/license-signing.pem \
  --customer "Example Corp" --tier standard --managed-servers 100 \
  --support support@example.com --expires 2027-11-30 --out example-corp.license
```

- `--tier`: `basic`, `standard`, `premium` or `enterprise`.
- `--managed-servers`: the servers the subscription covers. Above it, nothing stops: the License page shows a calm note.
- `--central-servers N`: Enterprise only, the central servers allowed, the first one included (2 allows one additional server). 1 by default.
- `--support`: an email address or an `https://` address, shown on the License page.
- `--expires`: the last day it is valid, in UTC. Monitoring never stops after it: the server goes back to the regular update channel and no central server can be added.
- `--format 1`: an Enterprise key in the format of ADR-0100, for a customer whose servers are older than ADR-0147 and say "this license needs a newer version of MonitorFlow".

The script reads the private key, never copies it, and checks the signature with its public half before writing. Send the file: the customer pastes or uploads it under Settings › License, or installs it with `PUT /api/v1/license`.

### Rotating it

Append the new public key to `ee/license-keys.pem`, keep the old one, and release. Issue new licenses with the new key. Remove the old public key once every license it signed has expired and every customer runs a release that trusts the new one: a server stops accepting a license whose key it no longer has.

## Publishing

1. Set `version` in `[workspace.package]` of `Cargo.toml`, and the other files that carry it, in the same pull request:
   - `Cargo.lock`: the `version` of every MonitorFlow crate;
   - `plugins/Cargo.lock`: the `monitorflow-plugin-sdk` entry;
   - `.github/ISSUE_TEMPLATE/bug_report.yml`: the `placeholder` of the version field;
   - `docs/deploy-agent.md`: the version in its example commands and file names.

   `cargo metadata --format-version 1 >/dev/null`, run at the root and in `plugins/`, rewrites the two lock files without building anything. Then merge it.
2. Tag the merge commit `v<version>` and push the tag: `git tag v0.2.0 && git push origin v0.2.0`. Use a lightweight tag, not `git tag -a`: the release page then shows the merge commit's verified signature, which an unsigned annotated tag hides. Only an admin can push it.
3. `release.yml` checks that the tag matches `Cargo.toml`, builds the files and the images, pushes the images to GHCR and writes `images.json`. The `release` job then waits for approval: open the run in the Actions tab, Review deployments, tick `release`, Approve. It signs `SHA256SUMS` with `RELEASE_SIGNING_KEY` and publishes the GitHub Release. It fails without the secret in the environment, or when the secret's public half is not in `deploy/release-keys.pem`. A version with a suffix, like `0.2.0-rc.1`, is published as a pre-release, which `releases/latest` never names.

## The tested channel

Central servers with a valid license key follow the tested channel (ADR-0147): they are offered the release the owner promoted, not the latest one. Promote a release once it has run long enough without a regression, typically a few weeks on reference servers:

```
gh workflow run release.yml --repo Kidoly/monitorflow --ref v0.7.0 -f promote=true
```

Run it on the tag of the release to promote. The `promote` job waits for approval in the `release` environment like a release: open the run, Review deployments, tick `release`, Approve. It builds nothing. It writes `tested.json` (`{"channel": "tested", "version": "0.7.0", "promoted": "<today>"}`), signs it with `RELEASE_SIGNING_KEY` into `tested.json.sig`, checks the signature against `deploy/release-keys.pem`, and uploads both to the promoted release and to the latest release, replacing older ones. Servers read `releases/latest/download/tested.json`; each new release copies the current file forward from the release that was latest, so promoting is needed only when the tested channel should move.

A pre-release or a draft is never promoted. Check what the channel offers:

```
base=https://github.com/Kidoly/monitorflow/releases/latest/download
curl -fsSLO "$base/tested.json" -O "$base/tested.json.sig" && cat tested.json
mkdir channel && mv tested.json tested.json.sig channel/ && deploy/channel-file.sh verify channel
```

Until the first promotion there is no `tested.json`: servers on the tested channel find nothing to install and their check says so. A self-hosted release directory (`release_url`) needs the two files copied next to the release they name.

## Images

Each release pushes `ghcr.io/kidoly/monitorflow-server`, `monitorflow-web`, `monitorflow-updater` and `monitorflow-mirror`, tagged with the version, each a multi-platform index for `linux/amd64` and `linux/arm64` built on native runners. `images.json`, a release file listed in `SHA256SUMS`, names them by the digest of that index:

```
{"version": "0.2.0", "images": {"server": "ghcr.io/kidoly/monitorflow-server@sha256:…", "web": "…", "updater": "…", "mirror": "…"}}
```

Servers install a release's images by those digests only, after checking the signature (ADR-0056); the version tags are for people. The `release` job publishes nothing when an image fails to build, so a release always has its images.

GHCR creates each package as private on its first push. After the first release, make the four packages public, once: on GitHub, Packages, each `monitorflow-*` package, Package settings, Change visibility, Public. Until then servers cannot pull them without credentials, and their updates fail at the pull, with nothing changed.

A run without a tag builds the images for both platforms without pushing them, and its `images.json` names the amd64 builds, which no registry holds.

Check a published release by hand:

```
base=https://github.com/Kidoly/monitorflow/releases/download/v0.2.0
curl -fsSLO "$base/SHA256SUMS" -O "$base/SHA256SUMS.sig"
openssl pkeyutl -verify -pubin -inkey deploy/release-keys.pem -rawin -in SHA256SUMS -sigfile SHA256SUMS.sig
```

(`-inkey` reads the first key of the file; with several, put the one to check in a file of its own.)

If a release changes the systemd unit or the sudo rules, say in its notes that hosts must run the installer again: a self-update replaces the binary only. A change to `deploy/docker-compose.yml` needs no note: since ADR-0087 the updater puts the release's compose files in place after an update from the web interface, and puts the previous ones back if they do not work. It cannot pin an image `.env` lacks: a release whose compose file needs a new image must still say that servers run the server installer again.

The first release with the mirror tools (ADR-0067), 0.2.0, was such a release. Its notes said:

> **Existing servers: run the server installer again.** Package mirrors need a new compose file, which an update from the web interface does not change. `curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh` refreshes it, pins and starts the mirror tools, and keeps your settings and data; it also installs this release if the server does not run it yet. It opens port 7480 for package mirrors: set `MIRROR_PORT` in `deploy/.env` first if that port is taken. Until then the server works as before, and Add a mirror says the tools are not running.

The server installer (ADR-0065) is the asset `install-server.sh`. It installs what `monitorflow-server-compose.tar.gz` holds, the files listed in `deploy/release-files.sh`. Add a file there when `deploy/docker-compose.yml` starts to need one, and to `deploy/docker/updater.Dockerfile` and `FILES` in `crates/updater/src/compose_file.rs`, which carry the same files for updates from the web interface, and a key to the `images.json` of the workflow when it starts to need an image: the installer pins every key `name` as `NAME_IMAGE`. Since a release's `install-server.sh` lands at `releases/latest/download/` as soon as it is published, a release without images, or with private packages, breaks new installs: make the packages public right after the first one.

Sites without Internet access import the assets of the release, all of them, into their central server (`monitorflow-server agent-release import`, ADR-0054). Keep the asset names fixed: the server, the installer and the token page's commands look for them by name.

## Rotating the key

1. Generate the new key as above and append its public half to `deploy/release-keys.pem`; keep the old one.
2. Release with the **old** key. Agents updated to this release trust both keys.
3. Once the fleet runs it, `gh secret set RELEASE_SIGNING_KEY --env release` with the new key, remove the old public key from `deploy/release-keys.pem`, and release.

Agents older than the release of step 2 must update through it, or be reinstalled with the installer, which carries the keys of its own release. If the old key leaked, do the same without waiting, and reinstall hosts that cannot update through step 2: whoever holds the old key can sign for every agent that still trusts it.
