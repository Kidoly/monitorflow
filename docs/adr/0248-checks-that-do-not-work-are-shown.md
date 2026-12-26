# ADR-0248: Checks that do not work are shown, with why

Date: 2026-12-26
Status: accepted; amends ADR-0016 (what the acknowledgement lists, and what the server does with it)

## Context

A systemd check failed at every collection on Debian 13. The server's page said "Waiting for first value" for ever, even with nginx stopped: the reason was only in the agent's log. The agent already told the server about specs it refused and sensors a permanent error stopped (ADR-0016, ADR-0024), but the server only logged them. It told nobody about collections that fail and are tried again.

## Decision

**The agent reports failing collections in the acknowledgement it already sends.** `SensorConfigAck.errors` now also lists running sensors whose collections keep failing, with the last error, a timeout or a panic included. No new message: an older server logs them as it did the others. A sensor that worked is listed after 3 failures in a row, one that never worked or runs every 5 minutes or less often at the first. It leaves the list at its first success. A changed error is sent again only every 3 failures, so a message that differs each time does not make traffic.

**The server keeps them on the server's row** (`servers.sensor_problems`), redacted and cut, at most 200. Each acknowledgement replaces them, and the agent sends one at every connection.

**`GET /servers/{id}/sensor-values` says it**, in `/api` and `/api/v1`: `failing` is true and `reason` is the agent's error. The interface shows "Not working" with that reason, on the Sensors tab and on the check's page.

**Agents older than this** report no failing collection. Their check is `failing` when it has no value 3 intervals (at least 5 minutes) after the agent applied the configuration, while the same agent sends the values of other checks. The reason then points to the agent's log. An agent that is offline sends nothing at all, so its checks are not called failing; a check with a series per container or node may have none, so it is not either.

**No incident by default.** Refused checks are common and lasting (a log the agent's user may not read, a script not installed yet): a default alert would open incidents on much of a fleet at the first upgrade, and one bad check set on a site would open one per server. Who needs to be told adds a "When it stops reporting" rule (`nodata`, ADR-0153) on the check: naming its instance, it opens even when no value ever came, once per check, and not while the agent is offline.

## Rejected

- **A new envelope variant** for sensor health: the acknowledgement already carries name, instance and error, is sent again on change and at each connection, and passes through relays of any version.
- **Only the server's guess from missing values**: it cannot say why, and takes minutes.
- **One "checks failing" incident per server**: still one per server for a fault common to a site, on the first day.
