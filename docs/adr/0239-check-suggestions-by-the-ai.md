# ADR-0239: Check suggestions by the AI

Date: 2026-12-21
Status: accepted; extends ADR-0039 (AI provider trait) and ADR-0134 (check recommendations)

## Context

Check recommendations (ADR-0134) turn what an agent saw into checks of existing kinds, by rules in server code: PostgreSQL is running, so check its service and its port. They are free, fast and predictable, and they stay the default way to find what a server lacks. They only know the software their rules name, and they never propose an alert other than "down": not a log to watch, a website a server serves, a queue a database fills, or a limit set from what the server's incidents showed.

An AI can read the same report with the server's checks, alerts and recent incidents, and suggest what is missing beyond the rules. It costs money at each request, its answer is untrusted text (architecture §8), and nothing may be monitored without a person (ADR-0134). The provider layer (ADR-0039, ADR-0096, ADR-0222) has one call, the next step of an incident, with two fixed tools.

## Decision

### A second call of the provider contract

`AiProvider::suggest_checks(&SuggestRequest) -> Result<Suggestions, AiError>`, implemented by every provider: Anthropic, OpenAI and OpenAI-compatible servers, a Claude plan through Claude Code, and the test `MockProvider`. A `SuggestRequest` is the server's system prompt, which holds the catalogue of kinds and is the only trusted text, and the context as titled `DataBlock`s, already redacted. The model is the one the AI settings use for incidents; there is no second model to choose.

The answer is one call to a strict tool, `suggest_checks {suggestions: [...]}`, sent the way each adapter sends its tools: a strict tool with `tool_choice: auto` for Anthropic (forced tool choice is refused by current models), a required strict function for OpenAI, a function or one JSON object in the text for other servers, and `--json-schema` for Claude Code. Each suggestion has exactly these fields, all required as strict modes need:

| Field | What |
| --- | --- |
| `kind` | A kind of the catalogue, like `systemd` |
| `params` | Its parameters as `{name, value}` text pairs, at most 32 (a list, as strict modes take no free-form object) |
| `interval_seconds` | 10 to 86400 |
| `metric` | The suffix of a metric the kind produces, which the alert watches, like `active` |
| `comparison` | `>`, `>=`, `<` or `<=` |
| `warning`, `critical` | Numbers or null, at least one a number |
| `duration_minutes` | 0 to 1440 |
| `justification` | One sentence, at most 300 characters, in the language of the AI's diagnoses (ADR-0181) |

Strict modes take no length or number limits, so the descriptions state them and `suggest.rs` checks them, whatever the provider. Each suggestion is checked alone: one with an unknown field, a missing one, a value out of bounds or a control character is left out and counted, with the reason logged and never its text, and the others stand. At most 10 are kept. An answer that is not `{suggestions: [...]}` is malformed, asked again once where the adapter already does so for steps, then an error. An empty list is a valid answer: nothing is missing.

### What the server sends

One request per server, built by the server: its OS and agent, the latest discovery report, its effective checks (kind, name, instance, interval, parameters; secrets are sealed apart and never in them), the thresholds in force, its incidents of the last 30 days (at most 50), the recommendations without AI already made, dismissed or not, so that it proposes only what they miss, and the suggestions people accepted or refused before, so a refused one is not proposed again. Every section is bounded in items and bytes and goes through the remediation redactor (ADR-0040). The catalogue, in the system prompt, is the base kinds a person adds by hand on a server (`port`, `systemd` or `windows_service`, `log`, `eventlog`, `http`; never `script`, which runs what it is given) and the ready-made application checks of `monitorflow_apps::templates::TEMPLATES` an agent runs, each with its parameters and the metrics it produces.

### Checked like a check added by hand

The server keeps a suggestion only if it would be accepted as a check added by hand: a kind of the catalogue for the server's system, parameters that pass the same validation as `POST /api/servers/{id}/sensor_configs`, no secret parameter (a password is typed by the person who accepts it), a metric the kind produces, and warning and critical on the alarm side of each other. A suggestion for a check the server already has (same name and instance) is left out. What is left out is counted, never stored. The justification is stored and shown as untrusted text: plain, on one line, never markup or a link.

### A person decides each one

Nothing is added alone. Each stored suggestion is accepted, changed then accepted, or refused, one by one, by an operator of the server's site, the role that adds checks. Accepting creates the check and its alert in one transaction, through the same function that adds a recommendation in one call, so with the same validation as by hand; a change goes through that validation again. Refusing keeps it, refused, for the next request's context. Asking, accepting and refusing are each recorded in the audit log (`ai_check_suggestion.ask`, `.accept`, `.refuse`), with the provider and model of the request.

A new request replaces the suggestions still waiting for a decision; accepted and refused ones stay. Removing the server removes its suggestions.

### Cost

- **A switch of its own**, `server_settings.ai_check_suggestions`, off by default even when AI is on, set by global administrators. AI remediation does not turn it on, and it does nothing while AI is off.
- **On request only**: one button per server, never on a schedule or when a report arrives. One request for a server at a time on a central server; a second click while it runs answers 409.

### On screen

The recommendations without AI stay first and free. "Ask the AI" is a secondary button next to them, with a line saying that each request is billed by the AI provider or counts against the Claude plan. The suggestions are a list of their own beside the recommendations, each with its check, its alert, its justification marked as written by the AI, and Add, Change and Refuse.

### Public API

Every route is under `/api/v1` and in the OpenAPI document, in the area of checks and alerts for API keys.

## Consequences

- People get checks the rules do not know, with alerts set from the server's own history, at the cost of one AI request each time they ask.
- What the AI writes reaches the configuration only through a person and the checks of a manual add: a prompt injection in a log line can at most make the AI suggest a check, which a person reads and the server validates.
- A provider without strict tools may answer with fewer suggestions than it meant, the rest left out; the count says so.
- Adding a provider means implementing two calls instead of one.
- The suggestions of one server can hold names of its services and paths, as its recommendations do; they are shown only to those who read the server.
