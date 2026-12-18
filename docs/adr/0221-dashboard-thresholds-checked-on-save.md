# ADR-0221: Dashboard thresholds are checked when a dashboard is saved

Date: 2026-12-18
Status: accepted; amends ADR-0178 (display options of a dashboard panel)

## Context

A panel's `thresholds` (`warning`, `critical`) are stored in the metric's unit, a ratio from 0 to 1 for `_ratio` metrics (ADR-0178). The API checked only that they were finite numbers. The panel form sent what was typed, so "80" on a CPU panel was stored as 80, that is 8 000 %, and a warning above the critical value was kept as well. Such panels never turn amber, or turn red before amber; a gauge took the largest threshold as its high end and drew its bands backwards. Clients of the public API could store the same values.

## Decision

When a dashboard is created or replaced (`POST /api/dashboards`, `PUT /api/dashboards/{id}`, and the same routes under `/api/v1`), each panel's thresholds are checked:

- **Bounds.** When the panel's values are a ratio, each threshold is from 0 to 1. Its values are a ratio when its `unit` is `ratio`, or when it has no `unit` and the metric's name ends in `_ratio`: the rule the web interface uses to write values. A figure or gauge that counts servers (`combine` `count`) shows a count, so it has no bounds.
- **Order.** With both set, `warning` is below `critical` when high values are bad, and above it when low values are bad. Equal values are refused. Low is bad when the metric's name without `monitorflow_` contains `available` or `free`, or ends in `_up`, `_active`, `_loaded` or `_installed`: the rule that already picks the worst servers (ADR-0095).

A refused save answers 400 with a sentence naming the panel, like the other panel errors.

The check runs on save only. Reading a dashboard (`GET`, display links of ADR-0099) and the data request (`/api/dashboard-data`) do not run it: dashboards saved before this change read and draw as they did, and the web interface ignores thresholds it cannot draw.

## Consequences

- A dashboard that holds an impossible threshold still opens, but saving it again is refused until the panel is fixed in the editor. Copying it is refused too, since a copy is a new dashboard saved with the same spec.
- API clients that wrote thresholds in percent for ratio metrics now get a 400 and must divide by 100.
- No spec version and no migration: stored dashboards are not rewritten (ADR-0095, ADR-0178).

## Alternatives considered

- **Check in `Spec::parse`**, which also runs when a dashboard is read. Dashboards saved before would fail to open with a server error.
- **Rewrite stored thresholds** (divide by 100, swap the pair). Guessing what someone meant from a number is unreliable, and ADR-0095 keeps stored specs as they were written.
