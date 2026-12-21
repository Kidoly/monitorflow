# ADR-0230: Accepting check recommendations in one call

Date: 2026-12-21
Status: accepted; amends ADR-0134 (check recommendations)

## Context

ADR-0134 has the web interface add a recommendation by posting each proposed check, then its alert, through the routes of checks and alerts: two calls per check, from the browser. A failure halfway leaves the check without its alert, a script through the public API has to repeat what the browser knows (how a check is named, which metric its alert watches), and nothing records that the checks came from a recommendation. The AI's suggestions of checks will need the same step: a person accepts, the server adds the checks and their alerts.

The rule of ADR-0134 stays: what a recommendation proposes comes from the server, from its discovery rules (ADR-0229), and the agent's report is untrusted text. Accepting must not become a way to add any check the request describes.

## Decision

**One route.** `POST /api/servers/{id}/recommendations/accept` takes `{"accept": [{"key", "changes"}]}`: 1 to 64 recommendations named by their key, each once. Operators of the site may call it, and API keys with the `alerts` area, since it adds checks and alerts; reading and dismissing recommendations stay in `servers`.

**Only what the server proposes.** The server computes the recommendations again, as `GET …/recommendations` does, and takes the checks of each key from them. A key it does not recommend now (its checks were added meanwhile, or the agent no longer sees what it was about) is 409: what the person saw is not what the server proposes any more. A dismissed recommendation can still be accepted.

**Changes per check.** A change names one proposed check as listed, its `kind` and `params` compared as JSON whatever their order (a client may send the listed check whole; its other fields are ignored), and may replace its `params`, its `interval_ms` and the levels of some of its proposed alerts, each named by its `metric`. Naming a check by what it is, rather than by its place in the list, means a list that changed between reading and accepting can only make the request fail, never change the wrong check. The kind never changes, and a change cannot add an alert the check does not propose: naming one is 409. New parameters pass the validation of `POST /api/servers/{id}/sensor_configs`, as if typed in Add a check: a change cannot add what a person could not add by hand.

**What is added.** Each check is a row of the server, run by its agent, at the interval its rule proposes (that of the site's built-in checks when it proposes none) unless changed, as Add a check does. Its name follows Add a check (`service_postgresql_16_main`, `port_5432`, the kind itself for other kinds), with the host for a port of another machine (`port_2049_nas_example_com`), so two shares on two file servers do not take the same name. A name the server or its site has already is 409: a server row would otherwise replace the site's check of that name. Its alerts are the ones its rule proposes, as server thresholds on `monitorflow_<name>_<metric>`, with the comparison, levels and duration proposed unless the change gives other levels; both levels `null` leave that alert out. A threshold the server has on that metric for every instance is replaced, as Add a check replaces it.

**All or nothing.** The checks and alerts of every key named are written in one transaction. Any refusal (a check refused by validation, a name taken, a race with another accept) leaves nothing behind.

**Audit.** One `check_recommendation.accept` row per recommendation, on the server, with the key and each check and alert added (the audit summaries of their routes, with their IDs). The rows of checks and thresholds get no `sensor_config.create` or `threshold.create` row of their own: the accept row says what was added and why.

**One function.** `recommendation_accept::add_checks` adds a list of checks with their alerts to a server in the caller's transaction, with the same validation, naming and refusals, and returns what it added for the caller to audit. The AI's suggestions accepted by a person go through it. It takes any kind the check routes take; each alert comes with its metric suffix, comparison, levels and duration, so it needs no table of kinds.

**On screen.** "Add" calls the route with no change. "Edit" opens the fields of Add a check for each proposed check, filled in, and sends what changed to the same route.

## Consequences

- A recommendation is added in one request, from the browser or a script, and its checks never exist without their alerts.
- The audit log tells checks added from a recommendation from checks added by hand.
- Ports of other hosts get names with the host; a share's check added by hand before keeps its name, and covers the recommendation as before (covering is by host and port, not by name).
- A key not recommended any more is refused even when its checks were added by someone else a moment before; the person reads the list again.

## Alternatives considered

- **The request carries the checks to add.** Simpler for clients, but the route would then add any check a request describes, and nothing would tie it to what the agent saw: it would be `POST …/sensor_configs` under another name.
- **Changes by position in the list.** Shorter to write, but a recommendation that lost a check between reading and accepting would apply a change to the next one.
