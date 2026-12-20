# ADR-0224: The status strip opens the incidents for Critical and Warning

Date: 2026-12-20
Status: accepted; amends ADR-0130 and ADR-0197 (where the strip's counts lead)

## Context

The status strip counts the servers of the scope by state at the top of every page (ADR-0130). Each count opened the fleet filtered with `?state=`. Since ADR-0197, the fleet says only whether each server can be reached: incidents, their values and their acknowledgements live on the Incidents page. A click on "2 Critical" therefore listed two servers marked online, without saying what is critical about them. The owner wants that click to open the Incidents page with one more filter.

## Decision

- **Critical and Warning open the open incidents of that severity**: `/incidents/?severity=critical` and `/incidents/?severity=warning`, with the scope's customer and site kept. The Incidents page already has that filter.
- **The other counts keep their page.** Silenced opens the Silences page. Acknowledged, Offline, OK, Waiting for agent and Unreachable open the fleet filtered with `?state=`: they say something about the servers, and the Incidents page has no filter for them.
- **The count of the page shown is marked**, as before: Critical or Warning on the Incidents page filtered to that severity. Clicked again, it opens the page without the filter.

## Consequences

- The strip still counts servers, and the Incidents page lists incidents: "2 Critical" can open three incidents when a server has two. It can also list an incident the strip counts elsewhere: one someone acknowledged (Acknowledged), one of an offline server (Offline) or one under a silence (Silenced), since a server has only its worst state (ADR-0130).
- The fleet still reads `?state=` for every state, so links made before this change keep working.
- No API change: `GET /api/incidents` already filters by `severity`.
