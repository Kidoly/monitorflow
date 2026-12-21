# ADR-0235: One sensor row per container or node

Date: 2026-12-21
Status: accepted; extends ADR-0183 (ready-made application checks) and ADR-0015 (the server's sensor list)

## Context

A server's Sensors tab shows one row per sensor and instance of the metric that stands for it (ADR-0015): one per disk for disk space, with its status, its last hour and its last value. The metric is picked by kind, in `sensor_values.rs` on the server and `web/src/lib/sensors.ts` in the web interface. The ready-made application checks of ADR-0183 (PostgreSQL, MySQL, SQL Server, Redis, JMX, Docker, Kubernetes) had no such metric: each showed one row, "Waiting", without a value or a curve, whatever its containers or nodes did. A stopped container showed only through its incident.

The owner wants Docker and a cluster watched as simply as the other sensors: the same list per server, one row per container, its interval and thresholds changed by clicking it. Proxmox (nodes, storages) and more Docker metrics are being added at the same time, so the answer has to come from the templates, not from code per kind.

## Decision

**Each template names its primary metric.** `Template` gets `primary`, the suffix of one of its metrics (checked by a test). When that metric is `per` something (its `Metric::per`, already declared), the check has one row per instance, and `per` names what each is. No other field is needed: the instance label is the one the metric already declares.

| Kind | Primary | One row per |
| --- | --- | --- |
| `postgresql`, `mysql`, `mssql` | `connections_ratio` | None |
| `redis` | `memory_used_bytes` (`memory_usage_ratio` exists only with `maxmemory`) | None |
| `jmx` | `heap_usage_ratio` | None |
| `docker` | `container_running` | container |
| `kubernetes` | `node_ready` | node |

**The server queries it like any primary metric.** `GET /api/servers/{id}/sensor-values` takes the template's primary for an application kind. Each sparkline point is the worst value of its step, and the worst side comes from the template's default alert on that metric: `>` takes the highest, `<` the lowest, no alert the last value. A metric with one row per instance is not filtered by the check's own instance, which for a check run from a probe is the probe (ADR-0148): containers and nodes name their instances, as SNMP interfaces do (ADR-0149).

**The API says it.** Each sensor of `GET /api/servers/{id}/sensors` (and the site's) for an application kind has `primary`: `{"suffix": "container_running", "per": "container"}`, absent for other kinds. `GET /api/check-templates` gives each template's `primary` as a full metric name. Both are additive; `/api/v1` and the OpenAPI document have them.

**The Sensors tab shows a row for the check, then one per instance.** A check with one row per instance gets a row of its own: its title, the number of instances ("3 containers"), the worst status of its instances and of its incidents not on one of them (the engine not answering, `docker_up`), and the rule for every instance. Its link opens the sensor page with every instance on one chart. Under it, one row per instance ("Container web"), slightly indented, with its status, last hour, value and rule, as a disk's. Its link opens `/servers/sensor/?id=&sensor=&instance=`, where the interval and the thresholds are edited as for one disk of several: "Apply to" this container, every container of the server, or the site. The interval belongs to the check, so it applies to all its containers, as the form already says. Turning one container off mutes its alert, as for a disk; turning the check's row off stops the check. The list sorts each check as a block: by the check row's status, then title, its instances under it by status, then title.

A check without instances keeps one row, now with its value and curve.

**Words.** States of the new primaries read in words, as `_active` does: a `_running` state is "running" or "stopped", a `_ready` state "ready" or "not ready" (a count such as `containers_running` stays a number). Their alert reads as a service's, an event: "critical when it stops", "Critical when container web is not running", edited by choosing the severity. The web interface translates the nouns it knows (container, node); another `per` is shown as the template writes it until a translation is added.

## Consequences

- A new template must declare `primary`: the field is required, so it does not compile without one. Proxmox picks the metric whose instances deserve a row (nodes, or storages).
- A host with 40 containers gets 41 rows. The table pages at 50 rows, as before.
- Incidents on another metric of a container (its health, its restarts) show on that container's row, as an incident on a disk's inodes shows on the disk's row.
- Nothing is stored: the primary metric comes from the template at each request.

## Alternatives considered

- **Several instance groups per check** (a Proxmox cluster's nodes and its storages): one more level in the list and in the API. One per check keeps the table simple; a second check of the same kind can watch the other group if needed.
- **A row that folds its instances.** The Sensors tab has no such pattern, and the check's row already sums them up. Left for when a host's containers make the list too long.
- **The primary metric per kind in the web interface,** as for built-in kinds. Each new template would need web code, which is what this avoids.
- **`up` as the primary of every application check.** Always written, but its curve is flat and says less than the connections or memory it would hide; its incident still shows on the check's row.
