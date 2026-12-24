# ADR-0247: Wazuh beside monitoring

Date: 2026-12-24
Status: accepted; uses ADR-0017 (thresholds and incidents), ADR-0125 (sealed secrets), ADR-0164 (the shape of a connection to another product) and ADR-0156 (certificates trusted by fingerprint)

## Context

Many teams that run MonitorFlow also run Wazuh, for security: an agent on each server, a manager with a server API (port 55000), an indexer that holds alerts and vulnerabilities (port 9200), and a dashboard. The two products do not know each other. What someone with both asks without opening a second tool:

1. **Is every server covered?** Wazuh lists the agents it knows. It cannot list the server on which nobody installed one, or whose agent never came back after a reinstall. MonitorFlow knows the fleet, so it is the only one of the two that can answer.
2. **Did an agent stop while its server still runs?** Wazuh sees a silent agent and cannot tell a stopped agent from a stopped server. MonitorFlow can.
3. **Looking at one server, what does security say of it?** How many critical vulnerabilities, which packages, which serious alerts lately, next to its processor, its updates and its incidents.
4. **Must someone get up?** A serious alert should reach the on-call person through the routes already set up here, once, not four hundred times.

Everything else (hunting, rules, triage of thousands of alerts, compliance reports) is what the Wazuh dashboard is for.

Two generations are in use. Wazuh 5.0.0 came out on 15 December 2026, with 4.14 still maintained, and a 4.x deployment is not upgraded in place, so both will live side by side for years. The facts below were read in the documentation and specifications of both, then checked on throwaway deployments of 4.14.12 and 5.0.0 with enrolled agents:

| | 4.x (4.8 or later) | 5.x |
| --- | --- | --- |
| Agents | `GET /agents`, the manager itself being agent `000` | `GET /agents`, no `000` |
| Alerts | `wazuh-alerts-*`, `rule.level` 0 to 15 or more, `agent.id` | Findings: `wazuh-findings-v5-*`, `wazuh.rule.level` from `informational` to `critical`, `wazuh.agent.id` |
| Vulnerabilities | `wazuh-states-vulnerabilities-*`, `agent.id` | `wazuh-states-vulnerabilities`, `wazuh.agent.id` |
| SCA, inventory | Server API routes per agent | Removed from the API, in the indexer |

And, on both:

- The server API gives a token for 15 minutes against a user and a password, allows 300 requests a minute for everyone, and blocks an address after 50 failed sign-ins. Changing a role ends its tokens.
- **An account without the right to read agents gets 200 and an empty list, not a refusal.** Zero agents must therefore never read as "nothing is wrong".
- 4.x ships its server API with a self-signed certificate for `localhost`, and both generations issue the indexer's from a private authority with names of their own.
- A search in indices that do not exist answers an empty result.

## Decision

### What it does

MonitorFlow **reads** Wazuh. It never writes to it, and nothing on Wazuh's side needs to be installed.

- **One connection**, under Settings, Integrations: the server API's address, user and password, and optionally the indexer's. Without the indexer, questions 1 and 2 are answered; with it, 3 and 4 too. A test says, for each of the two, whether it works, the version, how many agents the account sees, and the certificate met.
- **Coverage**, on a page of its own: every server with an agent, with what Wazuh says of it: connected, disconnected, never connected, no agent, to confirm, or not expected. Counts by state filter the list.
- **A Wazuh tab on each server**: the state of its agent, its vulnerabilities by severity with the worst ones, and its serious alerts of the last days.
- **Incidents**, by the existing threshold engine: an agent that stopped on a server that still runs, and serious alerts.
- **Wazuh itself**: a connection that fails, or most agents lost at once, is said once to the channels that hear about everything, and on the pages.

### Series, not a second alerting system

The leader reads Wazuh every two minutes and writes gauges about each matched server, with the server's own `peer` and `site` labels:

| Metric | Instance | Value | Built-in alert |
| --- | --- | --- | --- |
| `monitorflow_wazuh_agent_connected` | None | 1 connected, 0 not | Warning under 1 for 30 minutes |
| `monitorflow_wazuh_alerts` | `high`, `critical` | Serious alerts in the last hour | `high` over 0: warning. `critical` over 0: critical |
| `monitorflow_wazuh_vulnerabilities` | `critical`, `high`, `medium`, `low` | Known vulnerabilities | None |

They go through the same path as a probe's samples, so incidents, silences, maintenance windows, grouping, on-call, HaloPSA tickets, dashboards and the public API work on them with no code of their own, and an administrator changes or turns off each alert per site, tag or server like any other.

**High** is level 12 to 14 on 4.x and `high` on 5.x; **critical** is 15 and above, and `critical`. These are the bands Wazuh's own dashboard uses. Alerts of the vulnerability detector are left out: 4.x raises one of level 13 for each critical CVE, so the first scan of a server would open an incident for what the vulnerability counts already say.

**No storm**, by construction and by rule:

- There is one series per server and severity, so at most one incident per server and severity, whatever the number of alerts. It resolves after an hour without any.
- The agent's series exists only once MonitorFlow has seen that agent connected. Agents already dead when the connection is set up are on the coverage page and open nothing.
- It is written only while MonitorFlow itself hears from the server. A server that is down has its own incident, and gets no second one for its Wazuh agent.
- When at least five agents, and half of those that were connected, are lost within an hour, Wazuh or its network is the likely cause: no agent is written as stopped until half are back, and one notification says so.
- When Wazuh does not answer, no series is written: nothing opens, nothing resolves, and pages say since when the data is old.

Vulnerabilities open nothing by default: they stay for weeks, so an incident would only be noise. The series is there for whoever wants a rule.

An incident of a server whose link ends (the agent is unlinked, the server is marked as not expected, the connection is removed or turned off) is resolved, as nothing would measure it any more.

### Matching an agent to a server

A wrong match shows one customer's weaknesses to another, so doubt is never resolved by guessing.

1. What a person chose always wins: an agent, "no agent", or "not expected here". The choice keeps the agent's ID and its name; when that ID is gone or now names another machine (a reinstalled agent, a rebuilt manager), the agent of the same name takes its place.
2. Otherwise an agent and a server are candidates when their names are the same, without case, in full first, then by the first label (`web-01` and `web-01.example.com`). Both must be the only one of that name.
3. With a single customer, that is enough. With several, the agent's address must also be one the server's inventory reports; a name alone gives a match **to confirm**, of which nothing is shown on the server's page until a global administrator confirms it, one by one or all together.

Two servers with the same name are told apart by address when exactly one fits, else both are left without an agent and said to be so.

### Who sees what

One Wazuh serves every customer, so the connection, the list of Wazuh's agents and the matches belong to global administrators. The coverage page and the server tab follow the roles on servers: a customer's user sees their servers and nothing of the others, not even how many there are. Live reads always filter on the matched agent's ID, chosen by the server and never taken from the request.

### Secrets, certificates and least privilege

Both passwords are sealed (ADR-0125), never returned, never logged, scrubbed from error texts, and kept on a change only while the address stays the same, so a changed address cannot send them elsewhere. Certificates are always checked: by the machine's authorities, or by a SHA-256 fingerprint the administrator confirms after the test showed it, during the handshake, before any password is sent. Only `https` is accepted. Redirects are not followed, a proxy of the environment is not used, answers are read up to a limit and with a deadline.

The guide creates accounts that can do nothing else: on the server API, a role with the one policy `agents_read_agents` (`agent:read`); on the indexer, a role with `read` on the two index patterns used. Neither can change Wazuh.

### What is kept

The list of agents and counts per agent. Vulnerabilities and alerts are read when a page asks for them, fifty at most, and never stored. Of an alert only its time, rule, level, title and MITRE techniques are asked for; the original log line, which can hold a password, is not. Nothing of it goes to the AI.

## What it does not do

- **Change Wazuh**: no agent restarted, upgraded or removed, no active response, no acknowledged alert. Active response would also be a way to act on servers around the approvals of ADR-0041.
- **Install the Wazuh agent.** The software catalogue (ADR-0188) can already do it, with its consents and approvals. A button here would be a second path.
- **SCA scores, file integrity, compliance.** 4.x gives SCA through one API call per agent and 5.x through the indexer, so it needs two readers for a figure that calls for no action today. First on the list for later.
- **Several Wazuh deployments.** One connection, as for the PSA. A provider with one Wazuh per customer is not served yet; it needs a customer on each connection, and agents keyed by connection.
- **Reach Wazuh through a relay.** The central server must reach ports 55000 and 9200.
- **Versions before 4.8**, which had no vulnerability index. They connect, and show agents and alerts.

## Alternatives rejected

- **Sending MonitorFlow's events to Wazuh.** Outgoing webhooks (ADR-0102) and the audit log already leave MonitorFlow, and Wazuh reads JSON files and syslog. It would serve the security team's correlation, not the four questions above, and needs rules and decoders on Wazuh's side, different in 4.x and 5.x. It can come later without changing this.
- **Wazuh pushing its alerts here**, by an `integrator` script. It needs a file on the manager, an open entrance on MonitorFlow, is built around analysisd, which 5.0 removed, and says nothing about servers without an agent.
- **A check of the application kind** (ADR-0183), run by a probe. One check is about one server; this reads one source about all of them.
- **An incident per alert.** On a busy night that is thousands. Wazuh is the place to read them one by one.
- **Storing alerts and vulnerabilities.** Two thousand servers with a thousand vulnerabilities each are two million rows that Wazuh already holds, with a second copy of sensitive data to protect.
- **A link to the Wazuh dashboard only.** Cheap, and it answers none of the questions. The address of the dashboard can be given, and pages then link to it.
- **Accepting any certificate**, as most examples do with `curl -k`: whoever answers in Wazuh's place would receive its password.
- **Matching by address alone.** Private ranges repeat between customers.

## Consequences

- MonitorFlow holds two more read-only passwords, and shows vulnerabilities to every person who can read the server, viewers included, as it already does for pending updates.
- Alerts appear with up to two minutes of delay on top of Wazuh's own.
- The built-in thresholds gain three rules. They judge nothing where the series do not exist.
- Two generations of field names are kept, in one module. When 4.x ends, one side is deleted.
