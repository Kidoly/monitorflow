---
title: "How to see which checks a server is missing"
description: "Let the MonitorFlow agent find the software each server runs, see the checks it needs on the server's page, and choose how often agents look."
slug: recommended-checks
lang: en
translation: controles-recommandes
---

# How to see which checks a server is missing

Servers change: someone installs Redis, mounts a backup share, starts nginx on a new port. Nobody adds the checks, and the first alert is the one from the users. The MonitorFlow agent looks at what runs on its server, and the server's page proposes the checks that would watch it. Nothing is added until someone clicks.

## What the agent looks at

On Linux, the agent lists the running systemd services, the TCP ports that listen, and the mounted file systems that hold data, network shares included. It sends what it saw to the central server at its first look, a few seconds after it starts, then whenever it changes, and again every hour even when nothing changed (at each look when the site's interval is longer). A look runs one `systemctl`, reads three files of `/proc` and checks whether a few sockets the discovery rules name exist, like Docker's, so it costs nothing you would notice.

On Windows, the agent lists the running Windows services, the TCP ports that listen, and the fixed and network drives it can see, and sends them at the same times. A look runs one read-only PowerShell script built into the agent, which costs a little more than a look on Linux. The recommendations cover IIS, SQL Server, Hyper-V, Active Directory and DNS. An agent that is not up to date reports nothing on Windows until it is updated.

The central server turns what it saw into recommendations: "PostgreSQL is running" proposes a check of its service and of port 5432, a share mounted from `nas.example.com` proposes a check that the file server answers. Software that already has its checks is left out.

## See the recommendations

1. Open **Fleet** and click the server.
2. On its **Sensors** tab, **"Recommended checks"** lists each recommendation with what the agent saw and the checks it adds.
3. **"Add 2 checks"** (or **"Add check"**) adds those checks, with their alerts, like adding them by hand. **"Edit…"** shows them first in the fields of **"Add a check"**, to change a service, an address, how often or an alert. **"Dismiss"** hides a recommendation for this server for good; **"Show dismissed"** lists it again with **"Bring back"**.

A check that needs something only you have, like a database password or a Proxmox VE token, is not added in one click: its button reads **"Add check…"** and opens those fields, and nothing is added until they are filled in. A recommendation may also say what to do by hand, like making that token or letting the agent use Docker's socket.

The checks of one piece of software often fail together: when nginx stops, so do its port and its site. When what the agent sees leaves no doubt, MonitorFlow links them, so one incident opens for one cause and names the others. This also applies to checks you already had, within the hour. The links are on the server's **"Depends on"** tab, where you can remove them; one you removed does not come back.

Viewers see the recommendations; operators and administrators of the site add and dismiss them.

Just installed something? **"Scan now"**, at the top of the box, asks the agent to look at once instead of waiting for the site's interval. The button reads **"Scanning…"** until the agent answers, usually within seconds, and the box then shows what it found. The request is written to the audit log as `discovery.scan`. An agent that is not up to date shows **"Update the agent to use Scan now."** instead, and a server whose agent is not connected says so.

## Choose how often agents look

Agents look every 5 minutes unless their site says otherwise.

1. Open **Settings › Sites** and click **"Alerts and checks"** for the site.
2. Under **"Recommended checks"**, choose how often: from every 1 minute to every 24 hours.

Connected agents follow the new interval within seconds, counted from their last look. Look more often on a site where software comes and goes, less often on a thousand quiet servers. Agents that are not up to date keep looking every 5 minutes: update them to follow the site's interval.

Operators and administrators of the site change it; the change is written to the audit log as `site.discovery_interval`.

## Ask the AI for more

The recommendations come from rules that know common software. When AI is set up, people can also ask it, server by server, for the checks those rules miss. It is optional, off by default even with AI on, and costs nothing until someone asks.

1. A global administrator opens **Settings › AI** and turns on **"Check suggestions"**.
2. On a server's **Sensors** tab, under the recommended checks, **"Checks suggested by the AI"** has an **"Ask the AI"** button. Each press is one paid request to your AI provider, made then and never on a schedule.
3. The AI reads what the agent found, the server's checks and alerts, its incidents of the last 30 days and its recommendations, with passwords and tokens removed. It suggests up to 10 checks that none of these cover. Each one is checked like a check added by hand, and the others are left out.
4. Each suggestion shows the check, how often it runs, its alert, and **"The AI says:"** followed by its reason, shown as plain text. **"Add"** adds it with its alert. **"Change…"** first lets you change its parameters, how often it runs or its levels. **"Refuse"** sets it aside: at the next ask, the AI sees what was refused and does not suggest it again.

Nothing is added until someone clicks. Operators and administrators of the site ask, add and refuse; viewers see the suggestions. Each ask, addition and refusal is written to the audit log as `ai_check_suggestion.ask`, `ai_check_suggestion.accept` or `ai_check_suggestion.refuse`.

## Through the API

The public API does the same with an API key whose areas include `servers`:

- `GET /api/v1/servers/{id}/recommendations` lists a server's recommendations.
- `GET /api/v1/sites/{id}/discovery-interval` reads the site's interval, `PUT` with `{"interval_s": 3600}` sets it (60 to 86400 seconds).
- `GET /api/v1/servers/{id}/discovery` says whether the server's agent follows it, and how the last Scan now went.
- `POST /api/v1/servers/{id}/discovery/scan` is Scan now. It answers 202, or 409 when the agent is too old or not connected.

Checks suggested by the AI need an API key whose areas include `alerts`:

- `GET /api/v1/servers/{id}/ai-suggestions` lists the suggestions waiting, and `POST` on the same path asks the AI. It answers 409 while AI or check suggestions are off, or while another ask for the server runs.
- `POST /api/v1/servers/{id}/ai-suggestions/{suggestion}/accept` adds one, with `{}` or with changed `params`, `interval_ms` or `levels`; `POST /api/v1/servers/{id}/ai-suggestions/{suggestion}/refuse` refuses it.

## Troubleshooting

**"The agent has not reported what runs on this server yet."** The agent sends its first report a few seconds after it connects. If the message stays, check that the server is connected on its page, and on the server that the agent's service runs: `monitorflow-agent` on Linux, `MonitorFlowAgent` on Windows. A Windows agent that is not up to date reports nothing: update it.

**A service you just installed is not listed.** The agent sees it at its next look: within the site's interval. Until then, add the check by hand from **"Add a check"**.

**Software is running but not recommended.** MonitorFlow recommends checks for the software it knows by its service names and usual ports. A program on an unusual port only is not recommended: add a port check for it by hand.

**"Ask the AI" is not there.** AI is not set up, or a global administrator has not turned on **"Check suggestions"** under **Settings › AI**. Viewers see the suggestions without the button.
