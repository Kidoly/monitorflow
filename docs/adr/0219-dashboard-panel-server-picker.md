# ADR-0219: Picking a panel's servers: chips, all the results at once, errors by the list

Date: 2026-12-18
Status: accepted; refines the "which servers" step of ADR-0178

## Context

The panel form of ADR-0178 picks a panel's servers in a select (every server, one site, one customer, chosen servers) and, for chosen servers, a search over a list of checkboxes. Using it showed four problems: choosing the twelve web servers takes twelve clicks; the site's name follows every host name even on a fleet with one site; "Choose at least one server" shows at the bottom of the form, far from the list and often out of sight; and with no server chosen the preview loads forever.

## Decision

- **The same four kinds**, the only ones the API knows (`all`, `site`, `customer`, `list`), as a segmented control. A site or a customer is offered only when the dashboard's servers span several of them, as before. No new kind: a choice like "servers in trouble only" would need one in the spec.
- **Chosen servers** are found by part of their host name. A button next to the search, "Choose the N results", adds every match not chosen yet, in the list's order. It stops at the API's limit of 50 servers and says how many results were left out, and which wider choice (a site, a customer) shows more.
- The chosen servers show as **chips**, each with a real button named "Remove web-01". Removing one moves focus to the next chip, or to the search when none is left. Under them, "3 of at most 50".
- The **checkbox list** stays for browsing. At the limit, the boxes not checked are disabled.
- The **site's name** follows a host name only when the servers offered span more than one site.
- **Errors sit by the list**: "Choose at least one server" (after the form is sent) and the limit message are linked to the search and to the list with `aria-describedby`, and a refused send moves focus to the search. Notes and map panels, which show no server list, keep the message at the bottom.
- **The preview** says "Choose at least one server to see the preview" instead of waiting for data it never asks for.

## Consequences

- Choosing a group of servers by name is two actions: type, then choose the results.
- The 50-server limit is met while choosing, not when saving.
- The stored spec and the API do not change; existing panels open as before.

## Alternatives considered

- **Keep the select for the kind.** It hides the choices behind a click; four short options fit a segmented control, as in the editor mockup.
- **Let "Choose the N results" go past 50 and refuse at saving.** The person would then have to find which servers to drop; stopping at the limit and saying so is clearer.
