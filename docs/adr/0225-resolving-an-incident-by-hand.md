# ADR-0225: Resolving an incident by hand

Date: 2026-12-20
Status: accepted

## Context

An incident closes when what it measures recovers past its hysteresis (ADR-0017), when its server or relay reports again (ADR-0072), or when its threshold goes. Some stay open after the person in charge has dealt with them: a disk left between its limit and the hysteresis for days, or a threshold edited since the incident opened, which the engine now judges it by while the page still shows the old one. The redesigned incident page says how long the value has been below the resolve threshold and offers to resolve the incident, so the API must do it.

The engine owns `incidents` and `alert_states`, and keeps each series' state in memory on the instance that holds the agent's stream (ADR-0089). A row changed behind its back must not leave a state that writes to a resolved incident, or never opens another while the condition holds.

## Decision

**Route.** `POST /api/incidents/{id}/resolve`, body `{}`, in the public API and its OpenAPI document. The same people as acknowledging (ADR-0082): operator or above on the incident's site, 404 when it is not readable, 403 when it is read-only. It answers 200 with the incident as `GET /api/incidents/{id}` returns it, and 409 with the new code `already_resolved` when it is not open, whoever resolved it. Audited as `incident.resolve`.

**What it writes**, in one transaction: the incident `resolved` now (never before it opened), its last value left as it was; a `resolved` event at that time, without a value, whose `details` are `{"reason": "manual", "by": "<username>"}`; and the deletion of the series' `alert_states` row.

**The engine is not told.** Its state of the series stays in memory until the next sample, whose update of the incident matches no open row. That step is rolled back, the series goes back to OK in memory, and the same sample is judged again from there: pending timers start at it, so a condition that still holds opens a new incident after its duration, with its own opening event. A value that recovered first only clears the state, without a second `resolved` event. After a restart, or on another instance taking the stream, the engine reads neither an open incident nor an alert state: OK as well. The same path now covers an incident resolved by another instance meanwhile, which used to leave the series firing without an incident until the value recovered.

**Offline incidents** can be resolved too. Their task keeps no state: a server or relay still silent opens a new one at its next check, dated from its last message as always. Muting offline alerts remains the way to stop them.

**Notifications** are those of any resolution, since the triggers on `incident_events` fill the outbox and the integration events (ADR-0060, ADR-0102): whoever was told of the incident is told it resolved, its follow-up stops, a PSA ticket closes. The message is the usual "Resolved", and `reason` is `manual` in webhooks and integration events. Holding them back was rejected: people told of the opening would never hear the end, and the ticket would stay open.

**AI remediation.** The loop asks whether its alert's incident is resolved (ADR-0043), so an attempt running or waiting for approval ends as when the sensor recovers: resolved, `sensor_normal`, its pending command cancelled. Nothing changes there.

Rejected:
- Telling the engine from the API through a channel: another instance may hold the stream, and a restart would lose the message.
- Keeping the `alert_states` row: a reload would resume the old timers and reopen the incident at once, ignoring its duration.
- Updating the incident's threshold snapshot when its threshold changes, so the page shows what judges it: the snapshot says why it opened, and that is a change of its own.

## Consequences

- A person can close an incident whose condition still holds. It opens again after its duration and is told again; the timeline of the first one says who closed it.
- The API now writes incidents and alert states, which ADR-0017 left to the engine alone.
- Between the resolution and the series' next sample, the engine's memory still says firing; nothing is written from it.
