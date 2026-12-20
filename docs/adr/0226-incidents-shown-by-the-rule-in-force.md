# ADR-0226: An open incident is shown and explained by the rule in force

Date: 2026-12-20
Status: accepted; amends ADR-0017 (threshold engine and incidents)

## Context

An incident keeps `threshold`, a copy of its rule taken when it opened (ADR-0017), so a later edit does not rewrite why it opened. The engine, though, judges an open incident with the rule in force now: it reloads a server's thresholds when their revision moves, and for each series takes the rule of the exact instance over the one for every instance, from the server's rows, its site's and the built-in defaults. When someone changes a threshold after an incident opened, the two disagree.

The incident page and the AI read the copy only. In one case the copy said warning 85%, critical 95%, hysteresis 2%, and the thresholds had since been lowered to about 80% and 90%. At 82% the page said the value was below the resolve threshold, and the AI concluded the problem was resolved, while the engine still judged it a warning and kept the incident open.

## Decision

An open incident is shown and explained by the rule in force; `threshold` stays the copy taken when it opened, for history.

- **The rule in force.** `GET /api/incidents/{id}`, and the same route under `/api/v1`, returns `threshold_now`: the rule the engine judges the incident's series with now, in the shape of `threshold` (`Rule::snapshot`). It is `null` when no rule judges the series any more (its row removed or muted, the server removed) and for an offline incident (ADR-0072), which no threshold judges. It is filled for a resolved incident too, so a reader can see whether the rule changed since; what a resolved incident did is told by `threshold` and its events.
- **One resolution.** `AlertStore::rule_in_force` reads the server's threshold rows with the statement the engine loads them with, resolves them with `rules::resolve`, and picks the series' rule with `Rules::lookup_kind`, the call the engine makes for each sample. There is no second copy of the precedence. The engine applies a change at its next revision poll, 10 seconds at most; the route reads the database, so for those seconds it may show the rule the engine is about to apply.
- **The sentence.** In the detail, an open incident's `reason` names the limits of `threshold_now` when there is one, so "82% used is above the warning limit of 80%" agrees with what the engine does. Elsewhere `reason` still comes from the copy.
- **The AI.** The context of a remediation (ADR-0040) gives the rule in force as the incident's `threshold`, and when the copy differs, one more line, `threshold_changed`, says that the thresholds changed since the incident opened and gives the values at opening, so the history it reads makes sense. The worst value of each step of the series' history is taken on the side of the rule in force. Without a rule in force (removed or muted, about to be resolved by the engine) the context gives the copy. The context is read once, when the remediation starts, and kept in its audit trail: a rule changed later reaches the AI with the next attempt. The loop's own check that the sensor is back to normal already read the engine's incident state, judged by the rule in force.
- **The list.** `GET /api/incidents` stays as it was: resolving the rules of every listed server costs a read per server, and the list only shows a summary. The detail is where an incident is read and explained.

## Consequences

- The web interface and API clients compare `threshold_now` with `threshold` to say that the rule changed since the incident opened, and judge "still breaching" or "back to normal" with `threshold_now`.
- The list's `reason` and the detail's `reason` may differ for an open incident whose rule changed: the list keeps the copy.
- Incidents opened before this change need nothing: the rule in force is read when asked, nothing is stored.

## Alternatives considered

- **Rewrite `threshold` when the rule changes.** It would lose why the incident opened, which ADR-0017 keeps on purpose, and the engine would have to write every open incident at each reload.
- **Ask the engine for the rules it holds.** The engine runs on the instance holding the agent's stream (ADR-0089) and holds a server's rules only while it does; the database is what every instance reads, and what the engine itself loads.
- **Return the rule for the list too.** One more read per listed server for a summary nobody acts on.
