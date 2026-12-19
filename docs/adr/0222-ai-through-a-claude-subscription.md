# ADR-0222: AI through a Claude subscription

Date: 2026-12-19
Status: accepted

## Context

AI remediation needs a provider (ADR-0096): an Anthropic or OpenAI API key, billed by usage, or a model of your own network. Many people who run MonitorFlow for their own servers, a homelab or a small business, already pay for a Claude plan (Pro, Max) and use Claude Code with it to fix the same alerts by hand. Paying a second time, per token, for the same models kept them from turning AI on.

Anthropic's terms draw the line ([Legal and compliance](https://code.claude.com/docs/en/legal-and-compliance.md), read on 2026-12-19). A product may not offer Claude.ai sign-in, route requests through Free, Pro, Max or Ultra plan credentials on behalf of its users, or collect, store or intermediate Claude.ai credentials or session tokens: sign-in must complete through Anthropic's own flow, and products built on the Agent SDK should use API keys. The same page allows running Claude Code in a product or service when the Claude Code binary is installed and run as Anthropic publishes it, no sign-in method built into it is removed, the product does not pay for, resell or intermediate Claude usage, and each end user signs in with their own credentials, "including where a platform hosts Claude Code". It asks such a product to agree to Anthropic's Commercial Terms, and it says advertised plan limits assume ordinary, individual use.

So a "Sign in with Claude" button in MonitorFlow is out. The administrator signing in to Claude Code on their own server, which MonitorFlow then runs, is in.

## Decision

**A fourth provider, `claude_subscription`.** Each step runs the official Claude Code command line in print mode (`claude -p`) inside the server container, signed in to the administrator's own plan. It needs no key and no address. Its models are the short list of `anthropic` (ADR-0064): Claude Opus 5.5 by default, Sonnet 5.5, Haiku 5.5; which of them a plan includes is Anthropic's choice, and Test says when one is not. The incident history and the audit log name it `claude-subscription/<model>`. `[ai] provider = "claude_subscription"` in `server.toml` works too, with no `api_key_file` and no `base_url`.

**Claude Code only answers.** Each run turns off every built-in tool of Claude Code (`--tools ""`), MCP servers (`--strict-mcp-config` with none given), settings files (`--setting-sources ""`) and slash commands, saves no session, replaces Claude Code's system prompt with the server's prompt and the adapter's rules (`--system-prompt`), and asks for the answer under a JSON schema (`--json-schema`) holding the fields of `propose_command` and `stop`. It cannot run a command, read a file or fetch a page: it gets the same redacted context as every provider, as one JSON value on its standard input, and gives one answer. That answer goes through the strict checks every provider's goes through (ADR-0096), then the rules, forbidden commands, approvals, snapshots and audit chain (architecture §8). Its environment is emptied but for `HOME`, `PATH`, `LANG` and the proxy and certificate variables, so the database password and the server's other variables never reach it. It starts in an empty directory, with a temporary directory of its own in its home, since the container's `/tmp` does not let files run. At most two runs at once, and each run is killed at `request_timeout`.

**One command to install and sign in.** On the server's machine:

```sh
sudo docker exec -it monitorflow-server-1 monitorflow-server claude-login
```

It installs Claude Code when it is missing, with Anthropic's own installer (`https://claude.ai/install.sh`), into the new `claude` volume. Then it runs Claude Code's own sign-in (`claude auth login`), which shows a link to open in a browser and asks for the code Anthropic shows there. When Claude Code is already signed in, it says so, with the plan; the account's email stays out of the terminal, as out of logs, and the AI page shows it. `monitorflow-server claude-logout` signs out, to change accounts. On a new install, when a terminal can answer, `install-server.sh` asks at the end, before the address and the setup link, whether to sign in to a Claude subscription now. No is the default, as most people choose their AI in the web interface; yes runs this command, and a failure only warns, since MonitorFlow already runs. Upgrades, restores and added central servers do not ask. MonitorFlow never sees the sign-in: it asks for no code, password or token, reads none of Claude Code's files, and the web interface has no field for any of them. Claude Code keeps itself up to date, as it does anywhere.

The server image gains `curl`, which the installer needs, and the directory `/var/lib/monitorflow/claude`, owned by the server's user, mode 0700: the home of Claude Code for this provider, set by `MONITORFLOW_AI_CLAUDE_HOME` (`[ai] claude_home`). Unset, Claude Code's home is the server process's own.

Rejected:

- Claude Code in the image: it would weigh on every install that does not use it, pin a release Anthropic replaces every week, and make MonitorFlow ship Anthropic's binary.
- Signing in from the web page: the Claude.ai code would pass through MonitorFlow, which the terms forbid.
- A long-lived token from `claude setup-token`, pasted in the page or in `.env`: MonitorFlow would store it, which the terms forbid too.
- The Agent SDK: Python or TypeScript, around the same command line.

**Not in backups.** The `claude` volume holds Claude Code and its sign-in, apart from `serverdata`, so backups (ADR-0058) carry no Claude.ai credentials. After a restore on another machine, run the command again.

**The page** (Settings › AI, ADR-0096) adds "Claude subscription" to "Which AI". Chosen, it shows no key and no address, but:

1. One sentence: MonitorFlow uses Claude Code, installed on this server and signed in to your Claude plan, and what the AI uses counts against your plan's limits. It is meant for one person's own use, like a homelab; for a team, an Anthropic API key.
2. Whether Claude Code is signed in, read from `GET /api/settings/ai/subscription` every 3 seconds until it is. While it is not, the command, with a copy button. Once it is, "Signed in", with the account and its plan, or a warning when the account is an Anthropic Console one, billed by API usage. Under it, how to change accounts.
3. The model, Test and Enable, as for the others. Enabling tests it first, with a tiny real request through Claude Code. Choosing it forgets a stored key, as choosing any other provider does.

`GET /api/settings/ai/subscription`, for global administrators only, says whether Claude Code is installed and its version, whether it is signed in, with a Claude plan or not, the plan, the account's email, in plain words what went wrong when the status could not be read, and `login_command`, the command above, which the page shows. It reads Claude Code each time and uses none of the plan.

**Plain words on failure.** Test and the incident's history say what to do: Claude Code not installed or not signed in, run the command; the plan's usage limit reached, wait until it resets or use an API key; a model the plan does not include, pick another.

**Several central servers** (ADR-0100) each run their own Claude Code: run the command on each.

## Consequences

- People with a Claude plan turn AI on without a key or a second bill. What AI remediation uses counts against the plan's limits, shared with their own use of Claude: a busy night of incidents leaves less for the day, and a plan at its limit leaves incidents to people until it resets.
- Plan limits assume one person's ordinary use. An instance a whole team relies on should use an API key; Max, Ultra and Team plans include monthly API credits that a key of the linked Console organization draws on. The page says so; nothing enforces it.
- Anthropic changed its rules for plans and other products several times in 2026 and may act without notice. This provider can change or go without touching the others, and an API key stays the way Anthropic supports for products.
- MonitorFlow names Claude Code in plain text only ("uses Claude Code"), never as the name of a feature, and shows no Anthropic logo, as the same page asks.
- Each step starts a Claude Code process: a second or two more than an HTTP request, and the memory of that process while it runs, hence two at once at most.
- The server container reaches `claude.ai` and `downloads.claude.ai` to install and update Claude Code, and Anthropic's API and sign-in addresses while it runs.
- Claude Code updates itself. A release that changes its output can break the adapter until MonitorFlow follows; Test shows it.
