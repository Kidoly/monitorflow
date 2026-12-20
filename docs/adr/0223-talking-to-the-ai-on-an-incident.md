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

The AI's decisions to stop go back to it in the earlier steps, as data like its other answers, so it reads what it replied before. The system prompt tells it that people may write, to answer the newest message in its diagnosis, which people read as its reply, then to propose the next command or stop, and to stop with `escalate` to hand the incident back when nothing is left to run or the answer needs a person, who can write again. A new attempt's summary of the earlier ones includes their messages.

## Consequences

- A person can steer the AI, ask it why, tell it what it cannot see, and resume an escalated incident without a new attempt.
- Each message costs at least one AI request, two when it arrives while the AI is answering.
- The context is not gathered again on reopening: it is the one sent when the incident opened. The AI runs read-only commands to see what changed.
- An incident that only diagnoses (ADR-0175) answers messages too, still without commands.
- Clients show `message` events, and `remediation.message` in the audit log.
