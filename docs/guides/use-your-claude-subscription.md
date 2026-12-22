---
title: "How to use your Claude subscription for MonitorFlow's AI"
description: "Let the AI diagnose your alerts and propose fixes with the Claude plan you already pay for (Pro, Max): one command on the central server, no API key, the same approvals as any AI."
slug: use-your-claude-subscription
lang: en
translation: utiliser-votre-abonnement-claude
---

# How to use your Claude subscription for MonitorFlow's AI

MonitorFlow's AI diagnoses each new alert and proposes fixes, and rules decide which wait for your approval. It needs an AI to ask. If you already pay for a Claude plan, like Pro or Max, MonitorFlow can use it instead of an API key: it runs Claude Code on the central server, signed in to your own account. What the AI uses counts against your plan's limits, with no second bill.

## What you get

- **No API key and no extra bill.** The AI's requests go through your Claude plan.
- **The same safety as with any AI.** Claude Code runs with all its own tools turned off: it cannot run a command, read a file or open a web page. It only answers, and MonitorFlow checks what it proposes with the same rules, approvals and audit log as for any other AI.
- **One command to set it up**, and the rest in the web interface.
- **Your sign-in stays yours.** You sign in on Anthropic's own page, in Claude Code. MonitorFlow never sees your password, code or token, and keeps them out of its backups.

## Before you start

- A central server installed with the installer, so it runs in Docker, and updated to release 0.16.3 or later.
- A Claude plan that includes Claude Code, like Pro or Max.
- Access to a terminal on the central server's machine, as root or as a member of its `docker` group, for one command.
- The central server reaches `claude.ai`, `downloads.claude.ai` and `api.anthropic.com` over HTTPS (port 443).
- A browser on any device, to sign in to Claude.

**Who it is for.** Claude's plan limits assume one person's ordinary use. This suits your own servers: a homelab, or a small business where you are the one who gets the alerts. When a team relies on MonitorFlow, choose **Anthropic** with an API key instead. Max, Ultra and Team plans include monthly API credits that a key of the linked Console organization draws on.

## Set it up

**Installing MonitorFlow now?** At the end, the installer asks "Sign in to a Claude subscription now?". Answer `y` and follow its lines: they are steps 2 and 3 below. Then do steps 1, 4, 5 and 6 in the web interface.

1. In MonitorFlow, open **Settings › AI** and choose **Claude subscription** under **Which AI**.
2. On the central server's machine, run the command the page shows:

   ```sh
   sudo docker exec -it monitorflow-server-1 monitorflow-server claude-login
   ```

   It installs Claude Code if it is not there yet, with Anthropic's own installer, then starts Claude Code's sign-in.
3. Open the link it shows in a browser, sign in to your Claude account and allow access. Copy the code Anthropic shows and paste it into the terminal.
4. Back on the page, which updates by itself within seconds: it says **Signed in**, with your account and plan.
5. Pick a model. Claude Opus 5.5 gives the best diagnoses; Sonnet 5.5 and Haiku 5.5 use less of your plan.
6. Press **Test**, then **Enable AI**.

From then on, every new alert gets a diagnosis, and you can write to the AI from the incident page. On servers that accept AI commands, the AI also proposes commands, classified and approved exactly as those of any other AI.

## What it uses of your plan

Each step of an incident is one request to Claude: a diagnosis, the next command and what came of the last one, or an answer to your message. These requests count against your plan's usage limits, the same limits as your own use of Claude. When the plan reaches its limit, the AI waits until it resets: meanwhile the incident goes to a person, and **Test** says the limit is reached. To use less, pick Sonnet 5.5 or Haiku 5.5.

Checks suggested by the AI cost nothing until someone asks. A global administrator turns **Check suggestions** on in the AI page, under the language of diagnoses, off by default; from then on, each press of **Ask the AI** on a server's **Sensors** tab is one request, made only then and never on a schedule. The checks the AI suggests wait for a person, who adds, changes or refuses each one.

## Change account or sign out

```sh
sudo docker exec -it monitorflow-server-1 monitorflow-server claude-logout
```

Then run `claude-login` again to sign in with another account. To stop using your plan, choose another AI under **Settings › AI** or turn AI off, then sign out.

## When it does not work

- **Test says Claude Code is not installed, or not signed in**: run the command of step 2 again.
- **The installation fails**: the central server must reach `claude.ai` and `downloads.claude.ai` over HTTPS. Open them in the firewall, then run the command again.
- **The usage limit is reached**: wait until your plan's limit resets, pick a smaller model, or choose **Anthropic** with an API key.
- **The model is not in your plan**: pick another model.
- **The page warns about an Anthropic Console account**: you signed in with a Console account, so what the AI uses is billed by the API, not taken from your plan. Sign out, then run `claude-login` again and sign in with your Claude account.
- **After restoring a backup on another machine**: backups do not hold your Claude sign-in. Run the command of step 2 again.
- **Several central servers** (Enterprise edition): each runs its own Claude Code. Run the command on each machine.

## For administrators

- Claude Code lives in the `claude` Docker volume, mounted at `/var/lib/monitorflow/claude` in the server container, and keeps itself up to date. The volume is not in backups.
- Each run starts Claude Code with no tools, no MCP servers, no settings files, an emptied environment and an empty working directory. At most two run at once, and each stops at the AI's time limit (`request_timeout`, 300 seconds by default).
- The incident history and the audit log name the AI `claude-subscription/<model>`.
- In `server.toml`, `[ai] provider = "claude_subscription"` sets the same without the web interface, and `claude_home` says where Claude Code lives.
- This follows Anthropic's rules for Claude Code in other products: you sign in yourself, through Anthropic's own flow, to Claude Code as Anthropic publishes it. The design is in [ADR-0222](../adr/0222-ai-through-a-claude-subscription.md).
