# ADR-0232: How often agents look, and "Scan now"

Date: 2026-12-21
Status: accepted

## Context

An agent looks at what runs on its machine every 5 minutes, a constant of the agent (ADR-0134). Some sites want it rarer (a thousand quiet servers), others want to see a service they just installed without waiting. Nothing lets a person change the interval, or ask for a look now, short of restarting the agent.

The central server already sends agents what they must do on their stream: sensor configurations after `Hello` and on every change (ADR-0016), inventory requests (ADR-0187). What it sends here changes nothing on the machine: a look runs one `systemctl` and reads three files of `/proc`. The design has to keep that cheap at 1,000 servers, work with several server instances (ADR-0089), and tell people when an agent is too old to follow it.

## Decision

**The setting is per site.** `sites.discovery_interval_s`, 300 by default, 60 (1 minute) to 86400 (24 hours), enforced by the schema and the API. `GET` and `PUT /api/sites/{id}/discovery-interval` with `{"interval_s"}`; operators of the site change it, audited as `site.discovery_interval` with the old and new values. It is shown in the site's settings. A server takes its site's; there is no per-server value.

**Envelope.** A new `DiscoverySettings` variant (field 30) goes from the server to the agent: `interval_seconds`, and `scan_id`, set while a "Scan now" waits. It is sent after `Hello` and whenever either value changes, each one replacing the last. An agent that applies it says so in `Hello.discovery_settings` (field 11), which the server keeps in `servers.discovery_settings` at each `Hello`. Older agents leave it false and ignore the envelope, as they ignore any payload they do not know; an older relay on the way drops both, and its agents count as older too.

**The agent bounds what it gets.** Settings are not signed like commands: they change nothing on the machine, and only the interval of a read-only look is at stake. A relay could forge them, so the agent brings the interval within 1 minute to 24 hours, ignores a malformed scan ID, and takes a look the server asks for no sooner than 10 seconds after its previous one. It still looks at once when it starts, before any setting arrives, so a server just installed shows its recommendations within seconds of its first connection: the report goes up right after `Hello`, and the server stores the first report of a stream at once. A new interval counts from the last look; a scan ID is answered once.

**Answering a scan.** The agent looks and sends a full `DiscoveryReport` that carries the scan ID back (field 141), even when nothing changed. The server takes such a report even within the minute it otherwise waits between two reports of a stream (ADR-0134), at most one every 10 seconds, and marks the scan answered when the ID is the one it sent. Since two reports of a stream can now be written at once, a report older than the stored one no longer replaces it. A report is stored under the stream's verified identity as before: an answer cannot reach another server's row.

**"Scan now".** `POST /api/servers/{id}/discovery/scan` writes a new scan in `discovery_scans` (one row per server, replaced: the scan ID, when, and when answered) and answers 202 with the server's discovery state, the same body as `GET /api/servers/{id}/discovery` (interval, whether the agent takes settings, the last scan). Operators of the site may, audited as `discovery.scan`. It answers 409 when the agent does not take settings (too old, a Windows agent before it reports) or is not connected: the request would wait unseen. A scan not answered within 10 minutes is no longer sent. The recommendations box has the button; it shows the scan waiting, then the new report.

**Delivery.** One task per server instance, as for sensor configurations (ADR-0016): every 10 seconds, and at once when a stream opens on this instance or the API changes a value here, it reads in one query the site interval and the waiting scan of the agents connected here that take settings, and sends `DiscoverySettings` to those whose values differ from what their connection last got. Polling keeps delivery right across instances and lost notifications; the API's wake makes it immediate when the agent is on the same instance, which a single server always is. A failed send or query is retried at the next tick.

## Consequences

- A site can look once a minute, or once a day; the hourly report that says how fresh the last look is stays (ADR-0134).
- "Scan now" shows a service just installed within seconds, without restarting the agent.
- An outdated agent keeps looking every 5 minutes; the interface says to update it for "Scan now" and the site's interval.
- A compromised relay can make its agents look once a minute and send reports more often, which costs them one `systemctl` and the server at most one write every 10 seconds per stream. It can neither run anything else nor reach another site's rows.
- One more indexed query every 10 seconds per instance, over the agents it holds.
