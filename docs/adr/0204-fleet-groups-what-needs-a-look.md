# ADR-0204: The fleet lists what needs a look first, with quick filters, rather than a tree of sites

Date: 2026-12-17
Status: accepted; amends ADR-0130 (the fleet's tree of customers and sites) and ADR-0197 (sites folding to one line, their pills, the status and OS filters)

## Context

ADR-0130 made the fleet a tree: customers for someone who sees two, then sites, then servers, a site where every server is online folded to one line with pills counting its servers by status. ADR-0197 kept the tree and ordered servers offline first within each site.

The redesign mockup of the fleet drops the tree. It shows one table with two groups, "Needs a look" then "Online", the site as a column, an Agent column that marks an agent a newer release waits for, and round quick filters with their counts above it ("All 16", "Offline 1", "Agent out of date 1", "Linux 15", "Windows 1"), the search at their right.

With the tree, a server that cannot be reached sat inside its site, and a reader with ten sites opened them one by one to see which servers were down. The question the fleet answers since ADR-0197, whether each machine can be reached, reads faster in one list where the unreachable ones come first.

## Decision

- **Two groups, in one table.** "Needs a look" holds every server that is offline, unreachable or waiting for its agent; "Online" the rest. Each group opens with a line in small capitals and its count ("Needs a look · 1"). Within a group, servers are offline first, then by name (ADR-0197); a column sort orders them within each group. Each group shows 50 servers, then "Show 50 more".
- **The site is a column**, sortable, when the user sees several sites; someone who sees several customers reads the customer under the site name. A Site filter, a select, stays beside the quick filters. Customers have no group line any more: the scope selector already narrows the fleet to one customer.
- **Quick filters replace the Status and OS selects.** One filter, `?show=`, takes one value: a presence other than Online (Offline, Unreachable, Waiting for agent, each when present), `behind` (an agent older than the release the central server holds, from `GET /api/agent-releases`), or a system: Linux, Windows, Devices, shown when the fleet has more than one. Each counts what the site, the search and the status strip's `state` leave. `?show=online` still filters the online servers, without a pill of its own: the Online group already shows them.
- **The search matches the name, the system, the site and a device's address**, as its placeholder says ("Name, system, site…").
- **An Agent column** shows the agent's version, with an arrow in the warning tone and "0.15.0 available" for screen readers when a newer release waits; "No agent" for a device.
- **The status is a dot and a word** in the tone of the presence, as in the mockup, rather than a tinted label: fifteen green labels in a column said less than the one red word among them.
- **"+ Add"** is a menu of Add servers and Add a device when the user may do both; one of them stays a button.

## Consequences

- No feature is lost. Folding a site to one line goes: the Online group holds what it hid, and the site column and filter take its place. The pills of a site ("2 offline", "web-1 offline") become the quick filters' counts within the chosen site.
- Links to `?status=` and `?os=` no longer filter; `?show=` does. The status strip's `?state=` links are unchanged.
- The fleet makes a second request when it opens, `GET /api/agent-releases`, readable by every user, once per visit rather than every 15 seconds.
- No API change: every fact on the page comes from `GET /api/servers` and `GET /api/agent-releases`, both in `/api/v1`.
