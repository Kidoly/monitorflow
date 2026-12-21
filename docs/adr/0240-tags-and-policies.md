# ADR-0240: Tags on servers and devices, with policies and targets

Date: 2026-12-21
Status: accepted; adds a layer to ADR-0016, ADR-0017 and ADR-0057, and a target to ADR-0033, ADR-0078, ADR-0079, ADR-0095, ADR-0155, ADR-0188 and ADR-0189

## Context

The fleet is grouped by customers and sites only (ADR-0026). People also think in groups that cross sites: the database servers, the web servers, production, Windows Server 2022, a customer's critical machines. Today a check or a threshold for "every PostgreSQL server" is added server by server or site by site, a script run or a campaign picks servers one by one, and a silence or a notification channel covers a site but not "the database servers".

The tools people come from have such groups: Zabbix host groups and templates, PRTG tags, Prometheus labels, the policies of remote management tools. The roadmap asks for tags on servers and devices, put by hand or by rules that also apply to machines that arrive later; checks and thresholds attached to a tag, as a layer between the site and the server; tags as targets wherever servers are chosen; and the importer turning the other tools' groups into tags. A tag must give no right on a machine and never replace the consent each server gives at install (ADR-0188, ADR-0189).

## Decision

### A tag

A tag has a **name** (1 to 64 characters, no control characters), a **colour** among eight (`gray`, `blue`, `teal`, `green`, `yellow`, `orange`, `red`, `purple`), which the web interface draws with tokens of both themes, a **description** of up to 500 characters and a **priority** from 0 to 100, 50 by default, used only when two tags disagree (below).

A tag **belongs to a customer, or is global** (`customer_id` null). Names are unique without case among global tags and within a customer, and a customer's tag cannot take the name of a global one, nor the reverse: one name means one tag on a server's page.

| | Global tag | Tag of a customer |
| --- | --- | --- |
| Seen by | everyone | anyone who reads a site of that customer |
| Managed by (name, colour, priority, rules, checks and thresholds, removal) | global administrators | administrators of that customer as a whole, and global ones |
| Put on | servers and devices of every customer | that customer's servers and devices only |

A user of one customer never sees another customer's tags, by list, on a server or in a target. The database refuses a customer's tag on another customer's server (trigger), as dependencies do (ADR-0152). A tag's rules are shown only to those who manage it, since a global tag's rule may name a site of any customer.

### Putting tags on servers

**By hand.** Operators and above of a server's site put on it any tag they see that may go there (global, or of the server's customer), and take them off. `PUT /api/servers/{id}/tags` replaces the tags put by hand; audited as `server.tags`.

**By rules.** A tag has up to 20 rules. A rule sets one or more conditions and matches a server when all of them hold; the tag is on every server that one of its rules matches:

| Condition | Holds when |
| --- | --- |
| `system` | the server runs `linux` (any Linux family), `debian`, `rhel` or `windows`, or is a `device` |
| `version` | the system and version the agent reports match a pattern, like `Ubuntu 24.04*` or `*Server 2022*` |
| `site_id` | the server is in that site |
| `hostname` | its name matches a pattern, like `web-*` |
| `software` | a Linux package, a third-party app or a Windows program of its inventory matches a pattern (ADR-0187) |
| `service` | a service of its inventory, or a running service discovery saw (ADR-0134, ADR-0231), by name or a Windows service's display name, matches a pattern |

Patterns take `*` and `?`, match the whole value and ignore case. A customer's tag looks only at its customer's servers. A tag a rule puts cannot be taken off by hand: the rule says it, so the rule is what changes. A server lists each of its tags with how it came: by hand, by a rule, or both.

**When rules run.** When a tag's rules change, its servers are worked out again in the same transaction, and the answer counts them. A task on the leading central server then looks every minute at the servers that arrived, whose name, system or version changed, or whose packages, inventory or discovery changed since its last pass, and every hour at the whole fleet. When an agent was last seen is no such sign: it moves every minute for every connected agent. So a machine that arrives carries its tags, and the policies they bring, about a minute after its first report. `POST /api/tags/preview` says which servers a set of rules would match, without saving anything.

### A tag gives no rights

Putting a tag on a server needs the right to change that server. Everything that acts on a tag's servers acts only on those the person or the key may act on, through the same checks as naming each server, and every action that changes a server still needs that server's own consent at install. **A tag narrows, it never widens**: everything that targets a tag keeps its place (everything, a customer or a site), and the tag picks the servers of that place that carry it. A global tag in a customer's campaign is that customer's servers with the tag, never another customer's.

### Policies: a tag's checks and thresholds

`sensor_configs` and `thresholds` rows may belong to a tag (`tag_id`), beside a site and a server. The layers of ADR-0016 and ADR-0017 become:

**built-in, then the site, then the server's tags, then the server.**

A tag's row replaces the site's for the same check or threshold, and the server's own row still wins over every tag. A disabled row of a tag turns off what it replaces, as at the other layers.

**Two tags that set the same value.** The tag with the higher priority wins; at equal priority, the first in alphabetical order. The settings say it in one sentence: "When two tags of a server set the same check or alert, the one with the higher priority wins; at the same priority, the first in alphabetical order." The "Alerts and checks" panel (ADR-0057) names where each value comes from, "Tag databases", and the tags it won over, "also set by tag linux".

A tag's checks are run by agents: a probe's checks belong to one device (ADR-0148), so a tag's checks do not reach devices, as a site's do not. Its thresholds apply to devices too.

A tag put on or taken off a server, and a change of a tag's rows, bump the revisions of the servers concerned (ADR-0016, ADR-0017): their agents get the new configuration and the engine reloads within 10 seconds. Removing a tag removes its rows.

Those who manage a tag manage its rows, through `GET, POST /api/tags/{id}/sensor_configs` and `GET, POST /api/tags/{id}/thresholds`, then the existing `PUT, DELETE /api/sensor_configs/{id}` and `/api/thresholds/{id}`, audited as rows of sites and servers are.

### Tags as targets

Wherever servers are chosen, a tag can be chosen too, within the place of what is being made. Some targets are **frozen when saved**: what was reviewed, approved or planned in batches must not change under the person who decided it. The others **follow the tags**: they watch the fleet as it changes.

| Where | What a tag does | Resolved |
| --- | --- | --- |
| Script runs (ADR-0189) | the run's servers: those of the customer with the tag | **frozen** when the run is made, like a site, before it waits for approval |
| Campaigns: updates, software, agents, major upgrades (ADR-0033, ADR-0188) | targets beside servers and a site | **frozen** into batches when saved; editing it, running it again and a recurring run plan again from the tag, as from its site |
| Automation rules (ADR-0189) | a rule of a place takes only events of servers with the tag | **follows**, at each event |
| Silences (ADR-0079) | a silence of a tag within a customer, or within everything | **follows**, judged at each event |
| Notification channels (ADR-0078) | a channel of a place hears only of servers with the tag | **follows**, at each event |
| Reports and their schedules (ADR-0155) | servers and checks of the tag only | **follows**: today's tags, as reports use today's dependencies |
| Dashboard panels (ADR-0095) | the servers of a panel | **follows**, at each view |

Maintenance windows, on-call schedules, follow-ups, business services and network scans keep their own targets; a tag can be added to them later the same way.

**Removing a tag** is refused while something that follows it, or will plan from it, names it: an automation rule, a channel, a report schedule, a silence not ended, a campaign; the answer names them. A dashboard panel naming a removed tag shows no server and says so. Script runs and campaign runs already made keep their servers.

### The fleet and the server's page

`GET /api/servers` rows and a server's detail gain `tags`, the tags the user sees, by name, each with its colour and how it came (`by_hand`, `by_rule`). `?tag_id=` narrows the list and the summary.

The fleet's quick filters (ADR-0204) gain the tags its servers carry, after the systems, each with its count, the most used first; `?tag=` in the address. Past six tags, the others are in a Tag list beside the Site filter. The search also matches tag names. A server's page shows its tags under its name, in their colours, with "Edit tags…" for those who may. Settings › Tags lists the tags with their colour, servers and priority, and a tag's page has its rules, its servers and its checks and alerts, in the panel of a site.

### Moving from another tool

The importer (ADR-0146) makes tags of the import's customer, put by hand on the imported hosts:

- Zabbix: each host group of a host, and each template linked to it, named after the group or the template. The template's items stay checks of each host, as before.
- PRTG: the tags of a device, its own and those it inherits from its groups.
- Prometheus: each label of a target but `instance` and those starting with `__`, as `name:value`, like `env:prod`.

A tag that exists already, the customer's or a global one of that name, is used rather than made again. Making one needs the right to manage the customer's tags, as the tags page does: for anyone else, a tag the customer does not have is listed as not movable, and placing existing tags needs only the right to change the servers, as on a server's page. Tags are items of the preview, exact, needed by nothing: a server left out is left out of the tag only. A name the tags refuse, longer than 64 characters, cannot be moved. Undo takes off the placements the run added, keeping a tag a rule also puts, and removes a tag the run made unless something uses it by then: a server, a rule, a check or threshold, or a follower.

### Public API

Every route is in `/api/v1` and its OpenAPI document. Tags themselves are in the area `servers` of API keys, their checks and thresholds in `alerts`.

| Method | Path | Who |
| --- | --- | --- |
| GET | `/api/tags` | any role; global tags and those of the customers of readable sites |
| POST | `/api/tags` | global administrators for a global tag, administrators of the customer for its own |
| GET, PUT, DELETE | `/api/tags/{id}` | read; manage |
| POST | `/api/tags/preview` | an administrator of a customer or everything |
| PUT | `/api/servers/{id}/tags` | modify the server's site |
| GET, POST | `/api/tags/{id}/sensor_configs`, `/api/tags/{id}/thresholds` | read; manage |

## Consequences

- A check, a threshold, a script run, a campaign, a silence, a channel, a report or a panel can say "the database servers" once, and a new database server is covered about a minute after it arrives.
- The server's page and the panel always say which tag a value comes from, and which tags lost to it, so a priority is never a guess.
- Tags reach nothing a person did not already reach, and they never stand in for a server's consent: a campaign naming a tag still skips the servers that refuse software, and a script run the servers that refuse scripts.
- Matching software and services reads the package tables, which is slow across thousands of servers; it runs for a tag when its rules change, for the servers that changed every minute, and for the whole fleet once an hour, never when a page is read.
- A tag cannot be removed while a rule, a channel, a schedule, a silence or a campaign follows it; people end or edit those first.

## Alternatives considered

- **The strictest value wins between two tags.** Clear for one threshold, but a check has an interval, a target and parameters, and "strictest" means nothing for most of them; two rules for two kinds of rows would be harder to read on screen than one priority.
- **One policy per server**, as some management tools do. Simple, but a database server in production would need a third policy made of the other two, and the whole point of tags is to combine.
- **Tags that hold rights**, so a tag would grant an operator its servers. Rights stay with customers and sites (ADR-0026); a tag that widened them would make every rule a security decision.
- **Rules evaluated when read**, in every query that lists servers. Always fresh, but the software and service conditions read the largest tables of the database, and the fleet, the threshold engine and the configuration of agents read tags all the time.
