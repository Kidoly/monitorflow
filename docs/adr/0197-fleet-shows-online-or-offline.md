# ADR-0197: The fleet shows whether a server is online, incidents stay on the Incidents page

Date: 2026-12-09
Status: accepted; amends ADR-0130 (the fleet's status and problem columns, its order and its bulk acknowledgement), ADR-0152 (the fleet no longer says why a server is unreachable) and ADR-0177 (the fleet no longer shows acknowledgements); the strip's Critical and Warning counts open the incidents since ADR-0224

## Context

ADR-0130 gave the fleet one status per server, worst first (critical, warning, offline, acknowledged, silenced, OK), and a Problem column with the worst open incident, its severity, who acknowledged or silenced it and why, or a late certificate. The fleet and the Incidents page then said the same things twice, in two orders, with two ways to acknowledge. The owner wants the fleet to answer one question, whether each machine can be reached, and every alert, warning and acknowledgement to live on the Incidents page.

## Decision

- **One word per server**, from the glossary's words for a server: Online, Offline, Unreachable (behind something that is down, ADR-0152) or Waiting for agent (made by an import, ADR-0146). An agent is online while it is connected; its incidents, severity, acknowledgements and silences do not change the word.
- **A device is offline while its ping fails.** A device has no agent, so `status` says `device`. `GET /api/servers` and `GET /api/v1/servers` gain `ping_failing`: whether a ping check of the device has a critical incident open, the same condition that makes a device down for what depends on it (ADR-0152). It is `false` for an agent, for a device without a ping check, and absent from older central servers, where the fleet shows the device online as the central server counts it. The field is additive; `status` and `state` do not change.
- **No Problem column, no "Has incidents" filter.** The table has the server, its status, its site when there are several, and its last contact, which says since when an offline server is silent. A Status filter (Online, Offline, and the other two when present) takes the place of "Has incidents".
- **Offline first, then by name.** Unreachable and waiting servers follow the offline ones, online ones come last. A site where every server is online folds to one line; its pills count servers by status and name a lone offline or unreachable one ("web-1 offline"), linking to `?status=` within the site or customer.
- **Acknowledging leaves the fleet.** The Incidents page already acknowledges the incidents checked in its list (ADR-0177). The fleet's bulk bar keeps what acts on servers: silence, maintenance window, offline alerts, agent update and removal.
- **The status strip stays as it is.** It is part of every page, not of the fleet, and keeps counting servers by state (ADR-0130). Its counts still open the fleet filtered with `?state=`, showing those servers by their online status.

## Consequences

- Nothing the Problem column showed is lost. An incident, its value, its duration and its acknowledgement are on the Incidents page, filtered by server, and on the server's page. A silence or maintenance window, with who made it and why, is on the server's page and the Silences page. Why a server is unreachable is on its page and in its parent's incident. A late certificate, which is not an incident, is a badge on the server's page.
- The fleet no longer reads the open incidents: it makes one request, `GET /api/servers`, every 15 seconds instead of two.
- `ping_failing` costs the server listing one lookup per device, on its enabled ping checks and their open incidents; agents skip it.
