# ADR-0227: One page per sensor, its incidents included

Date: 2026-12-20
Status: accepted; amends ADR-0020 (incident pages)

## Context

A sensor had two pages. The sensor's page (`/servers/sensor/?id=&sensor=&instance=`) showed its current value, its history with the thresholds, its configuration and the list of its incidents. An incident's page (`/incidents/view/?id=`) showed the same series around the incident, the incident's header and actions (Acknowledge, Logs, Resolve, Run AI), its timeline and the chat with the AI (ADR-0223), with a "View sensor" button to the first page, which had an "Open incident" button back.

For the person on call they are one thing: a sensor in trouble. They saw the same chart twice, moved between two addresses for one problem, and had to remember which page had the configuration and which had the AI.

## Decision

A sensor has one page, and its incidents are on it.

- **The open incident.** When the sensor has an open incident, its page shows it: the incident's title with the severity, the grey line of who acknowledged it and who is told next, the actions (Acknowledge, Logs, and ⋯ with Resolve and Run AI), the line saying it is still past the threshold, the incident's tiles, the history chart with the rule in force (ADR-0226), when it opened and the band since, the timeline, and the chat with the AI beside them. The sensor's configuration and the list of its incidents follow, the whole width.
- **A past incident.** `&incident=<id>` shows that incident instead: the list of the sensor's incidents links each one there. A resolved incident's chart is the series around it, with the margins the incident page had (± 3 h by default, through `window`), and a "Current state" button goes back to what the sensor does now.
- **It stays on screen.** An incident on screen stays there when it resolves, by hand or by the engine, until the person leaves it, so the confirmation and the chat do not disappear under them.
- **Old links.** `/incidents/view/?id=` stays the address in notifications, follow-up messages, PSA tickets and outgoing events (ADR-0060, ADR-0082, ADR-0102, ADR-0164): for a sensor's incident it sends the browser to the sensor's page with the incident chosen. An incident of another sensor named in `&incident=` sends the browser to that sensor's page.
- **Offline incidents** have no sensor and keep their own page at `/incidents/view/?id=`: a server or a relay that stopped answering, its rule, its timeline and its chat.
- **The API** does not change: the page reads the routes the two pages read.

## Consequences

- The incidents list, the dashboards' alert panels and the sensor's list link a sensor's incident straight to the sensor's page (`incidentPageHref`); links that only have an incident's ID go through `/incidents/view/`, one redirect.
- The sensor's page reads the incident's detail and the AI's attempts when it shows one, and refreshes every 3 seconds while the AI has a message to answer, as the incident page did.
- A resolved incident's page no longer stops refreshing: the sensor's page keeps reading the sensor.

## Alternatives considered

- **The incident's page takes the sensor's configuration and history.** The sensor would still have a page of its own when nothing is wrong, so there would still be two.
- **Keep both and link them better.** That is what the two buttons did; the problem was having two pages, not finding the other one.
