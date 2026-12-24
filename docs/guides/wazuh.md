---
title: "How to see your Wazuh agents, vulnerabilities and alerts in MonitorFlow"
description: "Connect Wazuh with a read-only account: find the servers without a Wazuh agent, get alerted when an agent stops or a serious security alert arrives, and read each server's vulnerabilities next to its monitoring."
slug: wazuh
lang: en
translation: wazuh
---

# How to see your Wazuh agents, vulnerabilities and alerts in MonitorFlow

Wazuh lists the agents it knows. It cannot list the server where nobody installed one. MonitorFlow knows every server, so once connected it says which ones Wazuh does not protect, and shows on each server's page what Wazuh sees there. It only reads: nothing is installed or changed in Wazuh (ADR-0247).

## What you get

- **The Wazuh page**, in the sidebar: every server and the state of its Wazuh agent. "Disconnected", "Without an agent" and "To confirm" come first.
- **A Wazuh tab** on each server: its agent, its serious alerts of the last 7 days and its vulnerabilities, the worst first. Fifty of each at most; the rest is in Wazuh.
- **Three alerts**, on from the start, which you change or turn off per site or server like any other:

| Alert | Severity | When |
| --- | --- | --- |
| Wazuh agent | Warning | Disconnected for 30 minutes while MonitorFlow still hears from the server |
| High Wazuh alerts | Warning | At least one in the last hour: level 12 to 14 in Wazuh 4, `high` in Wazuh 5 |
| Critical Wazuh alerts | Critical | At least one in the last hour: level 15 or more in Wazuh 4, `critical` in Wazuh 5 |

A thousand alerts on a server open one incident per severity, not a thousand. It resolves after an hour without any. Vulnerabilities open none, as they stay for weeks: add a threshold on `monitorflow_wazuh_vulnerabilities` if you want one.

When most agents are lost at once, the cause is Wazuh or its network: one notification says so, and servers do not alert one by one. The same goes when Wazuh has not answered for 15 minutes.

## Before you start

- Wazuh 4.8 or later, 5 included.
- The central server must reach the Wazuh server on port 55000 and the Wazuh indexer on port 9200, over TCP. The indexer is optional: without it you get the state of the agents, not the vulnerabilities and alerts.
- You are a global administrator in MonitorFlow.

## 1. Create a read-only account in Wazuh

There are two, as the Wazuh server and its indexer each keep their own users. Choose a password of 12 characters or more with upper and lower case letters, a digit and a symbol.

**On the Wazuh server**, with `jq` installed. The first command asks for the password of an administrator of the server API, `wazuh` here:

```sh
API=https://localhost:55000
TOKEN=$(curl -k -u wazuh -X POST "$API/security/user/authenticate?raw=true")
wz() { curl -sk -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' -X "$1" "$API$2" ${3:+-d "$3"}; }

wz POST /security/users '{"username": "monitorflow", "password": "a-long-Passw0rd"}'
wz POST /security/roles '{"name": "monitorflow"}'
USER_ID=$(wz GET '/security/users?limit=1000' | jq '.data.affected_items[] | select(.username == "monitorflow").id')
ROLE_ID=$(wz GET '/security/roles?limit=1000' | jq '.data.affected_items[] | select(.name == "monitorflow").id')
POLICY_ID=$(wz GET '/security/policies?limit=1000' | jq '.data.affected_items[] | select(.name == "agents_read_agents").id')
wz POST "/security/roles/$ROLE_ID/policies?policy_ids=$POLICY_ID"
wz POST "/security/users/$USER_ID/roles?role_ids=$ROLE_ID"
```

`agents_read_agents` is a policy Wazuh comes with. It lets the account read the list of agents and nothing else.

**On the Wazuh indexer**, with the password of its `admin` user:

```sh
INDEXER=https://localhost:9200
curl -k -u admin -H 'Content-Type: application/json' -X PUT "$INDEXER/_plugins/_security/api/roles/monitorflow" -d '{
  "index_permissions": [{
    "index_patterns": ["wazuh-alerts-*", "wazuh-findings-v5-*", "wazuh-states-vulnerabilities*"],
    "allowed_actions": ["read"]
  }]
}'
curl -k -u admin -H 'Content-Type: application/json' -X PUT "$INDEXER/_plugins/_security/api/internalusers/monitorflow" -d '{
  "password": "a-long-Passw0rd",
  "opendistro_security_roles": ["monitorflow"]
}'
```

The three index names are those of Wazuh 4 and 5; the ones you do not have do no harm. If you later apply Wazuh's own security files again with `securityadmin.sh`, run these two commands again after it, as it replaces them.

## 2. Note the certificates

Wazuh makes its own certificates at install, which the central server does not know. Print their fingerprints on the Wazuh server, to compare them in the next step. If the indexer is on another machine, run it there for port 9200:

```sh
for port in 55000 9200; do
  openssl s_client -connect localhost:$port </dev/null 2>/dev/null | openssl x509 -noout -subject -fingerprint -sha256
done
```

## 3. Connect

1. Open **Settings › Integrations › Wazuh**.
2. Enter the address, the user and the password of the server API, then those of the indexer. To leave the indexer out, turn off **Also read vulnerabilities and alerts**.
3. Press **Test and save**. When a certificate is not known, its fingerprint is shown: compare it with the one you printed, then press **Trust this certificate**. No password is sent before that.
4. Once both answer, the connection is saved. Press **See the servers**.

Under **Advanced**, the address of the Wazuh dashboard adds an **Open Wazuh** button to the pages.

## 4. Check the matches

An agent is matched to the server of the same name, with or without its domain. If you manage several customers, its address must also be one of the server's, because two customers can both have a `web-01`: otherwise it is **To confirm** and nothing of it shows until you do. From the **⋯** menu of a server you can confirm, choose another agent, or say that no agent is expected there.

## When it does not work

| What you see | What to do |
| --- | --- |
| No answer | Check the address and the port from the central server: `curl -k https://wazuh.example.com:55000` must answer something, even an error |
| The certificate is not trusted, after it worked | It was renewed. Compare the new fingerprint as in step 2, then trust it |
| It refused the user or the password | The two accounts are separate: check which one failed. After 50 refusals Wazuh blocks the address for 5 minutes |
| The account sees no agent | The role lacks the policy, or is not given to the user: run the last two commands of the first block again |
| The account may not read this | The indexer role lacks the index names above |
| Vulnerabilities say "Unknown" | Wazuh lists none on any server. Check that `<vulnerability-detection>` is on in Wazuh, and wait for its first scan |
| A server says "No agent" but has one | The names differ: choose its agent from the **⋯** menu |

## With the public API

Everything here is under `/api/v1/wazuh` and `/api/v1/servers/{id}/wazuh`, tag `wazuh` in the API documentation. For example, the servers without an agent:

```sh
curl -s -H "Authorization: Bearer $MF_API_KEY" https://monitorflow.example.com/api/v1/wazuh/servers \
  | jq -r '.servers[] | select(.state == "missing") | .hostname'
```
