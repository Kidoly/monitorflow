---
title: "How to monitor Proxmox VE"
description: "Watch a Proxmox VE node or cluster through its API: quorum, nodes online, each node's processor and memory, each storage's use, high availability errors and VMs that should run, with a read-only token."
slug: monitor-proxmox-ve
lang: en
translation: surveiller-proxmox-ve
---

# How to monitor Proxmox VE

A Proxmox VE node carries many virtual machines and containers: when the cluster loses quorum, a node drops out, a storage fills up or a VM fails to start, all of them suffer. MonitorFlow reads the cluster through the Proxmox API with a read-only token, and watches the node itself like any Linux server.

## Why it matters

Proxmox problems start small. A storage fills with snapshots and backups until VMs freeze on write. A node's memory is overcommitted and the kernel kills a VM. A corosync link fails, the cluster loses quorum and its configuration turns read-only: nobody can start, stop or migrate a VM. A node reboots after an update and the VM marked to start at boot stays off. A highly available VM fails to start twice and Proxmox leaves it in `error`, waiting for a person.

## What MonitorFlow checks

The **"Proxmox VE"** check reads the cluster's API on port 8006, once a minute by default. One check covers the whole cluster, nodes and storages included, so add it on **one** node, or from a relay (below), not on every node.

| What | Instance | Metric (`proxmox_...`) | Alert by default |
| --- | --- | --- | --- |
| Quorum | | `quorate`: 1 while the cluster has quorum. A node alone has none to lose, so it has no `quorate` | Critical when lost, for 2 minutes |
| Nodes online | | `nodes`, `nodes_online` | |
| Each node | `pve-01` | `node_online` | Critical when offline, for 5 minutes |
| | | `node_cpu_usage_ratio`, `node_memory_used_bytes`, `node_memory_total_bytes`, `node_memory_usage_ratio` | Memory: warning over 90%, critical over 95%, for 10 minutes |
| Each storage | `pve-01/local-zfs`, or the storage's name alone when shared (NFS, Ceph) | `storage_active`, `storage_used_bytes`, `storage_total_bytes`, `storage_usage_ratio` | Warning over 85% full, critical over 95%, for 5 minutes |
| High availability | | `ha_resources`, `ha_resources_error`: resources in the `error` state, named in label `resources` | Critical at once |
| VMs and containers | | `guests`, `guests_running` (templates left out), `guests_onboot_stopped`: those set to start at boot (`onboot`) that are stopped, named in label `guests` | Warning, for 10 minutes |
| The API | | `up`: 1 when it answered and took the token; `response_seconds` | Critical when it does not answer, for 2 minutes |

A shared storage is one instance, as every node sees the same space: one full NFS share is one alert, not one per node. When a node cannot reach it, `storage_active` is 0 and its label `unreachable_from` names that node. Storages and VMs of an offline node are left to that node's alert.

The agent on the node also gives, with nothing to add:

- **Disk space** of each mounted file system: warning over 85% full, critical over 95%, for 5 minutes. See [disk space](monitor-disk-space.md).
- **Memory** and **CPU** of the node itself, and an **offline** alert when it has not reported for 5 minutes. See [CPU and memory](monitor-cpu-memory.md) and [server down alerts](server-down-alerts.md).

The catalogue also has **"Proxmox web interface running"** (`pveproxy`), **"Proxmox web interface answers"** (port 8006) and **"Proxmox cluster service running"** (`pve-cluster`), each critical when it fails for 1 minute, for the services the API check depends on.

## Give MonitorFlow a read-only token

The check needs an API token with the built-in **PVEAuditor** role: it reads the configuration and state of nodes, storages and VMs, and can start, stop or change nothing. As root on any node of the cluster, create a user for MonitorFlow, without a password, so nobody signs in with it:

```sh
pveum user add monitorflow@pve --comment "MonitorFlow, read only"
pveum acl modify / --users monitorflow@pve --roles PVEAuditor
```

Then its token, with privilege separation (the default), and the same role for the token itself:

```sh
pveum user token add monitorflow@pve monitorflow --privsep 1 --comment "MonitorFlow check"
pveum acl modify / --tokens 'monitorflow@pve!monitorflow' --roles PVEAuditor
```

`pveum user token add` prints `full-tokenid` (`monitorflow@pve!monitorflow`) and `value`, the secret. **Copy `value` now**: Proxmox shows it only this once. With privilege separation, the token can never do more than both its user and its own permissions allow.

Use this token for the check only. The token of [snapshots](#snapshots-before-changes) can roll VMs back; it does not belong in a monitoring check.

## Trust the node's certificate

The API is HTTPS only, and Proxmox signs each node's certificate with the cluster's own authority, which no other machine trusts. MonitorFlow checks the certificate before it sends the token, so you confirm the certificate once, by its SHA-256 fingerprint. Read it on the node, either way:

- In the Proxmox web interface, select the node, then **System › Certificates**: the **Fingerprint** of `pveproxy-ssl.pem` when there is one, else of `pve-ssl.pem`.
- In the node's shell: `openssl s_client -connect 127.0.0.1:8006 </dev/null 2>/dev/null | openssl x509 -noout -fingerprint -sha256`, and copy what follows `Fingerprint=`.

If you add the check without it, its first run fails and its error shows the fingerprint it met: compare it with the node's before you trust it.

A node whose certificate comes from a public authority (ACME, set under **System › Certificates**) needs no fingerprint: check it by the name in its certificate instead of `127.0.0.1`. A pinned fingerprint would fail at every renewal, every two to three months. Proxmox's own certificate lasts two years.

## Set it up

1. Install the agent on the node: open **Settings › Add servers** and paste the command in the node's shell. Proxmox has no `sudo` by default: as root, remove the word `sudo` from the command.
2. Open **Fleet**, click the node, open its **"Sensors"** tab and choose **"Add a check"**.
3. In **"Find a check"**, type `proxmox` and pick **"Proxmox VE"**.
4. Keep **"Address"** at `127.0.0.1` and **"Token ID"** at `monitorflow@pve!monitorflow`, the token made above.
5. Paste the secret in **"Token secret"**, and the fingerprint in **"Certificate fingerprint"**.
6. **"Checked from"**: keep **"This server's agent"**. If its administrator set port targets (`sensors.port_targets` in `agent.toml`), `127.0.0.1:8006` must be among them.
7. Under **"Add to"**, keep **"This server only"**: one node reads the cluster.
8. Leave **"Add the recommended alerts"** on and click **"Add check"**.

Once the agent runs, the node's **"Sensors"** tab may already say "Proxmox VE is running" under **"Recommended checks"**, with how to make the token. **"Add 3 checks…"** opens the three checks it proposes, filled in: the `pveproxy` service, port 8006 and this check, each with its alerts. Under **"Proxmox VE"**, paste the secret and the fingerprint as in step 5, then click **"Add 3 checks"**. Nothing is added until the secret is there.

The secret is kept sealed on the central server, never shown again, never written in the audit log, and given only to the agent or relay that runs the check, over its encrypted link.

**From outside the cluster.** When the node that runs the check is down, nothing reads the cluster until it is back (its own offline alert still fires). To keep watching, run the check from a relay of the site instead: in **"Checked from"**, choose the relay, and in **"Address"** a node's address, or its name when it has a public certificate. A cluster without the agent can also be a device (**Fleet › Add › Add a device**, with a node's address), whose **"Proxmox VE"** check runs from the central server or a relay.

### Through the API

The public API adds the same check: `POST /api/v1/servers/{id}/sensor_configs`, with `default_alerts` to add the recommended alerts, and `probe` set to `central` or a relay's ID to run it from outside. `GET /api/v1/check-templates` lists every metric and alert.

```json
{
  "kind": "proxmox",
  "interval_ms": 60000,
  "params": {
    "host": "127.0.0.1",
    "token_id": "monitorflow@pve!monitorflow",
    "token": "3f2a7c1e-5b4d-4e8a-9c6f-0123456789ab",
    "fingerprint": "AB:CD:...:EF"
  },
  "default_alerts": true
}
```

The answer says `"secret_set": true` and never returns the token. An update without `token` keeps it, as long as `host` and `port` stay the same: a kept token never follows the check to another address. An update with a new `fingerprint` keeps it too, which is how to trust a renewed certificate without typing the token again.

A check without `token` is refused (400). To accept the recommendation instead (`POST /api/v1/servers/{id}/recommendations/accept`), give the Proxmox check's change its `params` with `token`.

## Snapshots before changes

MonitorFlow can also take a Proxmox snapshot of a server's VM or container before an AI remediation command or an update campaign changes it, so the change can be rolled back. This uses the Proxmox API from the central server, and is off by default: turn it on in the `[proxmox]` section of the central server's `server.toml`, with one `[[proxmox.clusters]]` entry per cluster (any node's API address and an API token). Give that token `VM.Snapshot`, `VM.Snapshot.Rollback` and `VM.Audit` on the VMs and containers, and `Datastore.Audit`; its secret goes in a file that only the central server reads. It is a different token from the check's: it can change VMs, so it stays out of the database. [`server.example.toml`](https://github.com/Kidoly/monitorflow/blob/main/deploy/config/server.example.toml) lists every setting. Each server is matched to its VM or container by itself; the **"Rollback"** line of the server's **"Details"** shows the match and corrects it.

## Change the alert

The recommended alerts are ordinary alerts. On the node's **"Sensors"** tab, the Proxmox VE check has a row of its own, with how many nodes it sees and the worst state among them, and under it one row per node, **online** or **offline**. To change an alert, open a row's menu (**⋯**) and choose **"Edit"**. **"Warning at"** and **"Critical at"** set the levels in percent, **"For at least"** how many minutes the problem must last, and **"Apply to"** this server only or every server of the site, so a storage that runs full by design can get its own levels. To change how often the cluster is read, click the check. For a site, use **"When to alert"** on its **"Alerts and checks"** page.

## Where the alert goes

Every alert shows in **Monitoring › Incidents** and on the node's page. To be told, add a channel under **Settings › Notifications**: email, webhook, Slack, Teams or Discord, for everything, one customer or one site; **"Send test"** checks it. A critical alert nobody acknowledges within 15 minutes also goes to the nearest administrators who set how they are reached on the **On call** page.

## When the alert fires

```
Critical: proxmox_quorate is 0 on pve-01 (paris)
Critical: proxmox_node_online pve-03 is 0 on pve-01 (paris)
Warning: proxmox_storage_usage_ratio pve-01/local-zfs is 0.87 on pve-01 (paris)
Warning: proxmox_guests_onboot_stopped is 1 on pve-01 (paris)
```

Ratios are fractions: `0.87` is 87%. By email, the subject is this line after `[MonitorFlow]`, and the body links to the alert. When `proxmox_up` is 0, its `reason` label says why, and its `error` label gives the details:

| `reason` | What to check |
| --- | --- |
| `connect` | Nothing answers on the address and port: `systemctl status pveproxy`, a firewall, or the agent's port targets |
| `tls` | The certificate is not trusted, or it changed since its fingerprint was confirmed: the error gives the fingerprint it met. Compare it with the node's, then give the check the new one |
| `login` | No token, or Proxmox refused it (401): check the token ID and secret, and that the token was not removed and did not expire |
| `permission` | The token may not read the cluster (403): give both the user and the token the PVEAuditor role on `/`, as above |
| `timeout` | The API did not answer in time |
| `protocol` | The API answered with an error |

When `up` is 1 but has an `unread` label, the check read the cluster without the high availability state or some VMs' settings, and says why: usually a token without PVEAuditor on `/`.

Click **"Acknowledge"**, then check:

1. **Quorum lost:** `pvecm status` shows the votes; `journalctl -u corosync -n 50` on each node shows which link failed.
2. **A node offline:** whether it answers at all, then `pvecm nodes` from a node that has quorum.
3. **A storage full:** `pvesm status` lists use per storage; old backups and snapshots are the usual cause. On ZFS, `zfs list -o space` shows what holds the space.
4. **A high availability resource in error:** `ha-manager status` names it. Fix the cause in its task log, then `ha-manager set vm:100 --state disabled` and `--state started`: Proxmox leaves `error` only through `disabled`.
5. **A VM that should run:** the incident's `guests` label names it (`101 (db-01)`). `qm start 101`, or `pct start 105` for a container, and the task log of its last start say what stopped it.
6. **A node's memory:** `free -h`; on ZFS, the ARC counts as used memory and gives it back under pressure.

## Not using MonitorFlow yet?

MonitorFlow is free and open source. Install the central server on a Linux machine with one line:

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Then open **Settings › Add servers** in the web interface and paste the command it shows on each server. See [Installing the server](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) and [Installing the agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md).
