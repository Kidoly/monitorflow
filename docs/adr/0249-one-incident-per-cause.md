# ADR-0249: One incident per cause: links between the checks of a server

Date: 2026-12-26
Status: accepted; adds to ADR-0152 a kind of dependency that MonitorFlow sets itself

## Context

Discovery (ADR-0134, ADR-0229) proposes several checks for one piece of software. For nginx: the systemd service, port 80 and the website, all on the server itself. When nginx stops, all three fail within two minutes and each opens its own incident: three messages and three lines for one cause. The same goes for a database (service, port, database check).

ADR-0152 has what is needed to say "this is behind that": the parent's incident speaks, the child opens nothing, what fails a moment before its parent is hidden before it is told, and what still fails two minutes after the parent is back is told then. It already accepts one check behind another of the same server. But nobody sets it by hand for three checks added in one click.

Two risks are specific to adding it without being asked. The link may be wrong: MonitorFlow knows which services run and which ports listen, never which service listens on which port (reading that needs root). And nobody has looked at it, so nobody expects it to hide anything.

## Decision

**A link is a dependency of ADR-0152 with a reason.** It is a row of `dependencies` between two checks of one server, with `reason`, `NULL` for one set by a person or an import, whose rules do not change:

- `same_service`: a port check, or a site or application check, behind the check of the service that listens on its port;
- `same_address`: a site or application check behind the port check of the same port of the server itself.

A site is linked to its port when that port is checked, and the port to the service: a chain, so whichever fails nearest to the cause speaks.

**When a link is set.** When recommendations are accepted, and after each discovery report (when what runs changed, and every hour at least), MonitorFlow looks at the checks the server's agent runs, whether they came from discovery or were added by hand, before or after this change. It needs no guess for `same_address`: both checks connect to the same port of 127.0.0.1. For `same_service`, all of these must hold in the latest report:

- the port listens and is reached on 127.0.0.1;
- the unit is running, and a discovery rule says this software listens on this port;
- no other running service could be the one that listens: none whose rule names the port, and no known proxy (HAProxy, Varnish, Traefik, PgBouncer and the like) in front of it.

Anything else is uncertain, and the incidents stay separate. A check of another machine, of a host name or of a public address is never linked, as it also depends on DNS, a network or another machine. A check with an automation rule (ADR-0189) of its own is not linked: held, it would open no incident and the rule would not run.

**When a link is removed.** When one of its checks is gone, turned off or now watches something else, and when a report contradicts it: the port still listens and the service is not running, or another service could listen on it now. A stopped service with a closed port contradicts nothing. A link set again starts anew.

**A person can see it and undo it.** Links are listed with the server's other dependencies, "by MonitorFlow", in the interface and the API (`reason`). Removing one is remembered in `dependency_refusals`: it is never set again unless a person adds that dependency, which is then an ordinary one. The same rights apply as for any dependency: viewers of the site read it, operators change it. As both ends are one server, a link never crosses a site or a customer. Setting and removing a link are audited, with the actor `system`.

**A link hides less than a dependency a person set.** The engine and the dispatcher treat its parent more strictly:

- *Only "stopped" counts.* The parent is down with a critical incident that says the service is not active or the port does not answer. Too many restarts or a slow answer explain no other failure, and hide nothing.
- *What worked without its parent speaks for itself.* A check seen fine after its parent's incident opened does not need that parent. When it fails later, it opens its own incident, whatever the link says. This catches a wrong link the first time it matters.
- *Doubt is short.* A parent about to be down (its condition has not lasted its duration) holds its children 6 minutes at most.
- *A silenced parent does not speak.* When a silence of chosen checks already covered the parent before it failed, nobody is told of it, so its children are judged as if the link did not exist. A silence set after the incident opened, by someone who was told, changes nothing. A silence of the whole server or site covers the children too, as before.
- *The parent names what fails with it.* Its incident page and message list the linked checks that fail now, not all that could: "Critical: Service nginx is inactive on web-1 (paris); Port 80 and Website shop.example.com fail with it". Webhooks get their technical names in `incident.also_failing`, and the titles the message uses in `incident.also_failing_titles`. `incident.behind` still counts only what is behind a dependency a person set or an automatic one.

**Order of arrival.** The port may be seen closed before the service is seen stopped. It opens nothing while the service's condition is running its minute, or it opens and the dispatcher, which waits at least 10 seconds, holds it until the service has decided. If the service turns out fine, the port is told. If the port was told before anything was known of the service, it keeps its incident, and it resolves on its own. A child that recovers first is not told. A child that still fails 2 minutes after its parent recovered opens its own incident, or its hidden one is told, with the reason `still_failing`.

**Reminders, escalation and on-call** (ADR-0081, ADR-0082) follow incidents, so one incident means one chain of reminders and one person called.

**Reports.** Availability (ADR-0155) counts a check as down while its parent is, for the time after the link was set, so adding a link changes no past report. The server's own numbers do not change: it is down while any of its checks is. What changes is the list of outages: one, of the service, where there were three.

## Limits

- Which service listens is inferred, not proven. A container that publishes port 80 while nginx listens elsewhere looks like nginx. If both fail within the same minute, the container's failure is only named in nginx's message until nginx is back for 2 minutes. If they fail apart, both are told.
- The first message can come up to about a minute later than the port's alone would, as it waits for the service to be judged. With a service check that runs much less often than the port's, both are told, as before.
- A check moved behind the wrong service counts as down in reports during that service's outage, until the next report of the agent removes the link.
- Links are for checks an agent runs on its own machine. A website checked from outside keeps its own incident: it is the view of the visitors, and it fails for many other reasons.

## Rejected

- **Grouping incidents by time.** Two failures in the same minute are not one cause. Messages are already grouped that way (ADR-0080), without a claim about the cause.
- **A second mechanism, a group of incidents with its own lifecycle.** Reminders, escalation, acknowledgement, silences, reports and integrations all follow incidents. Dependencies already work with each of them.
- **Opening the children's incidents, always hidden.** The lists, counts and API would show three incidents for one cause.
- **Only suggesting the link.** The three alerts would remain for everyone who does not see the suggestion. As a link holds back only what its parent explains and can be undone, setting it is the better default.
- **Computing links without storing them.** Nobody could see since when one applies or undo it, and reports would change after the fact.
- **Asking the agent which process holds the port.** It needs root, and the agent runs as its own unprivileged user. Not worth it for a doubt that the rules above already cover.
