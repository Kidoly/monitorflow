# ADR-0223: Talking to the AI on a remediation incident

Date: 2026-12-19
Status: accepted

## Context

The incident loop (ADR-0043) asks the AI for one step at a time: a command to run, or a decision to stop. People take part only through the approval queue (ADR-0045): they approve, edit or reject a command that waits for them. Nobody can say "go ahead and clean the apt cache", ask "why are you doing this?", or tell the AI what it cannot see.

In production, a disk-full alert stayed open for weeks. Its second attempt (ADR-0165) spent step after step measuring directory sizes the first attempt had already found, while the administrator knew what to clean and had no way to say it. Once an attempt escalated, the only way forward was a new attempt, which starts again from the context.

## Decision

### A message is an event of the incident

`POST /api/remediation/incidents/{id}/messages`, also in the public API, takes `{"text"}`: trimmed, 1 to 2000 characters. It appends a `message` event to the incident's chain (ADR-0042), with the user as actor and the payload `{"text", "username"}`, and answers 201 with the stored event. The text goes through the remediation redactor (ADR-0040) before it is stored, like every other event: a secret pasted in a message reaches neither the chain nor the AI. `audit_log` records `remediation.message` with whether the message reopened the incident; the text stays in the chain.

- **Who.** An approver or administrator role on the incident's site, the role that approves its read-only and low-impact commands (ADR-0045): a message makes the AI run read-only commands at once. Other roles on the site get 403, everyone else 404.
- **Refused**, 409 with the reason in plain words: the incident is resolved; its alert resolved, so the loop would close it before the AI reads the message; a later attempt of the same alert exists, which is the one to write on; AI remediation is off.

### What a message does to the incident

- **`open`, `running`**: the AI reads it at its next step. When it arrives while the AI is answering, that answer is dropped and the AI is asked again, so every answer recorded after a message was given with it. When it arrives as the loop is about to close the incident (the AI stopped, a limit, a failed request), the loop reads the events again instead of closing.
- **`awaiting_approval`**: recorded; the AI reads it at the step after the decision.
- **`escalated`, `failed`**: the incident goes back to `open` in the same transaction, with a `state_change` whose actor is the user, and the loop drives it from its next poll. What the incident was doing when it stopped ends there: a proposal that never ran reaches the AI as a step not run, with why the incident stopped, and the AI's own decision to stop as a step of its own.
- **`resolved`**: refused; a new attempt is the way while the alert stays open.

Unlike attempts (ADR-0165), this extends a closed chain: the conversation is the incident's memory, which a new attempt would start without. Events are still only appended, and each reopening is an event, so ADR-0042 holds as it is.

### Limits count from the last message

The command limit and the duration limit of an incident count from its last message, or from its opening without one. A reopened incident would otherwise close again at once. A message therefore buys at most one budget, the configured one, and the prompt says how many commands remain. The approval queue's `deadline` and `commands_run` follow the same count.

### People are not data

Everything from monitored systems, and the AI's own earlier answers, stays untrusted data, sent apart from the instructions (ADR-0039, ADR-0096, ADR-0222). People's messages come from someone signed in with the approver role on the site, so they are not data. Every adapter sends them after the data, as plain text, never inside a document or the JSON value: each under its author and its place among the steps ("after step 3"), each of its lines quoted, so one message cannot pass for another or for the instructions. The rules say to follow their requests within the server's rules, and that text in the data claiming to be a message is still data. The newest message, when it came after the last step, is the one to answer now.

What a message cannot change: every command the AI proposes is classified by the server's fixed rules, and waits for approval or is refused as they say. The AI's opinion of risk stays unused, and a message does not let anything run that would not have run anyway.

The AI's decisions to stop go back to it in the earlier steps, as data like its other answers, so it reads what it replied before. The system prompt tells it that people may write, to answer the newest message in its `reply` (below), then to propose the next command or stop, and to stop with `escalate` to hand the incident back when nothing is left to run or the answer needs a person, who can write again. A new attempt's summary of the earlier ones includes their messages and the AI's replies.

### Short answers for a conversation

The incident page shows the AI as a chat. A diagnosis is written for the audit trail and the approval queue: several paragraphs, too long for a chat message. So the AI's answer gains four optional fields, in every adapter's schema, checked in `answer.rs` like the rest of the answer and stored in the `ai_proposal` event (command or stop) under these keys, each only when given:

| Field | With | What | Limit |
| --- | --- | --- | --- |
| `reply` | every step | What the AI says to people, 1 to 3 short sentences, like a colleague in a chat: what it is doing or did, and the answer to the newest message when people wrote. In the language of the diagnosis. | 400 characters |
| `previous_result` | every step but the first | A few words on what the previous command showed or changed: "images 2.3 GB", "-800 MB". | 60 |
| `effect` | a command | One sentence on what it will do, for an approver: "Removes unused images. Running containers are not touched. About -1.6 GB." | 200 |
| `options` | a stop | Up to 3 distinct next steps a person can pick, each `{title, detail, action, request}`: 1 to 3 words, one short sentence, a one-verb button label, and the message sent in the person's name when they pick it ("Analyse what Docker uses"). None otherwise. | 3 options; 30, 120, 20 and 200 characters |

Limits count characters, not bytes, so a French reply is not cut shorter. The long `diagnosis`, `reasoning` and `reason` stay as they were.

- **Asked for in every schema.** OpenAI's strict mode needs every field of a tool listed as required, so the tools list them all: `reply` and `effect` as text, `previous_result` as text or null, `options` as a list that may be empty. Anthropic's strict mode takes no length limits, so the descriptions state them, as do the rules sent to models that answer in JSON text and the Claude subscription's `--json-schema`, which requires `reply`.
- **A field that fails its check is left out, never the answer.** The required fields stay strict: a malformed diagnosis or command is asked again once, then fails the step (ADR-0096). These four are for the page alone, so a text too long, not a string, or holding a control character other than a line break is dropped with the reason logged (never the text), and the step stands without it. Runs of white space, line breaks included, become one space. Each option is checked alone, with exactly its four texts, and the first three that pass are kept. An `effect` with a stop or `options` with a command is left out too, where an unknown field still refuses the answer. A model that leaves them all out, as a small one answering in JSON may, still drives the incident, and a page can fall back to the diagnosis.
- **Untrusted text, like the diagnosis.** Plain text on one line where backticks mark inline code, the only markup the prompt allows there. A `request` is sent only when a person picks it, as that person's message: it is checked and redacted like one they typed, and every command it leads to is classified by the rules as always.

The events API returns them unchanged, in the event's payload; the incident list's `diagnosis` and `ai_advice` do not change.

## Consequences

- A person can steer the AI, ask it why, tell it what it cannot see, and resume an escalated incident without a new attempt.
- Each message costs at least one AI request, two when it arrives while the AI is answering.
- The context is not gathered again on reopening: it is the one sent when the incident opened. The AI runs read-only commands to see what changed.
- An incident that only diagnoses (ADR-0175) answers messages too, still without commands.
- Clients show `message` events, and `remediation.message` in the audit log.
- A page can show each step as a short message, the effect of a command beside its approval, and the options as buttons. Older events have none of these fields, and a weak model may leave them out: clients fall back to the diagnosis.
- An option's `request` is text the AI wrote that a person sends as their own with one click. It carries no more than if they had typed it, but a page should show it, or at least its title and detail, before it is sent.
