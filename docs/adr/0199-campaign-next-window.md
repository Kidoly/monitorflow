# ADR-0199: When a campaign's next window opens

Date: 2026-12-17
Status: accepted; amends ADR-0033 and ADR-0167

## Context

The campaign redesign shows when a campaign will run: "Next window: Tue 17 Dec, 04:00" on a scheduled campaign's card, on its page, and in the form's summary while the windows are being typed. Nothing says it today. The runner only asks whether a window is open now and when it closes (`campaign_window_end`, ADR-0033), in PostgreSQL; the web interface could not work it out itself without its own copy of the rules, time zones and daylight saving included, and everything it shows must come from the public API.

The form needs it for windows not saved yet, so a field on the campaign is not enough.

## Decision

**Computed by the server, from the rule of maintenance windows.** A recurring campaign window is the rule of a maintenance window (ADR-0151), as ADR-0167 chose: weekly windows are weekly rules on their weekdays, monthly and yearly ones monthly rules on a day of the month or a weekday of a week, in their months. The server turns each window into that `Schedule`, from its local start and its length (an end before the start, or `24:00`, closes the next day), and asks it for its next windows; a one-off window is its range. Windows that overlap or touch are one, as the runner counts their union. It looks four years ahead, so a rule that never comes (the 31st of February) gives none.

**The API.**

- Every campaign (`GET /api/campaigns`, a campaign's detail, every write's answer) gains `next_window`: `{"starts_at", "ends_at"}` of the window open now or the next to open, or `null` when the campaign has no window (it may run at any time) or none comes.
- `POST /api/campaigns/next-window` takes `{"windows": [...]}`, as a campaign's request writes them, and answers `{"next_window": ...}` the same way. It is checked as a campaign's windows are (400 with why), stores nothing, and needs what reading campaigns needs: a role on a customer as a whole, and the key area "updates". It is in `/api/v1` and the OpenAPI document.

**What it is for.** It is shown, not obeyed. The runner keeps deciding in PostgreSQL, with `campaign_window_end`, as ADR-0033 says. Both read local times in the window's time zone from the same time zone database; they can differ only inside the hour clocks change, where ADR-0151 reads a skipped local time with the offset before the change.

Rejected:

- A PostgreSQL function looping over days. It would agree with the runner by construction, but the form's windows are not rows, and the loop would run for every campaign of a list.
- Working it out in the browser. It would be a third copy of the rules, and API clients would not get it.

## Consequences

- A scheduled campaign says when it starts; a recurring one when it runs again; the form says it as windows are typed.
- The answer of every campaign grows by one field; clients that do not know it ignore it.
- A change to the rules of maintenance windows changes campaign windows' next opening too, as ADR-0167 already meant.
