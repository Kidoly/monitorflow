---
title: "How to monitor switches, printers, UPSs and other network devices"
description: "Watch what cannot run the agent: ping, TCP and UDP ports, and SNMP v1, v2c or v3 for interfaces, traffic, UPS battery, temperatures and printer supplies, checked from a relay of the site or the central server."
slug: monitor-network-devices
lang: en
translation: surveiller-equipements-reseau
---

# How to monitor switches, printers, UPSs and other network devices

Not everything can run the MonitorFlow agent. A switch, a router, a printer, a UPS or a NAS is still worth watching, and so is an address seen from somewhere else: a branch office that loses its link looks fine from inside and dead from the central server. MonitorFlow checks these over the network, from the **relay of their site** or from the **central server**, and alerts as it does for any server.

## Why it matters

A switch port that goes down takes the servers behind it offline; a UPS that runs on battery gives you minutes, not hours; a printer out of toner stops an office. None of them sends an email on its own.

## What MonitorFlow checks

| Check | What it measures | Alert by default |
| --- | --- | --- |
| **Ping** | Whether the address answers, the round trip and the packet loss over a few pings | Critical after 2 minutes without an answer, a warning above 20% loss for 5 minutes |
| **TCP port** | Whether a port accepts connections | Critical when it closes |
| **UDP port** | A DNS or NTP server answering; for other ports, that the device does not refuse the packet | Critical when it stops answering |
| **SNMP** | Uptime, interfaces up or down, traffic in and out, errors and discards; processor, memory and storage; UPS battery, runtime and whether it is on battery; temperatures; printer supplies | Depends on the kind of device, below |

A UDP port that is not DNS or NTP has no answer to expect: MonitorFlow says it is up as long as the device does not refuse it. A port that stays silent and one blocked by a firewall look the same.

**Who checks, and what to open:** every check of a device runs from where its **"Checked from"** says: the relay of its site, or the central server. That machine sends the pings, opens the TCP connections and sends the UDP and SNMP requests (SNMP on UDP port 161 of the device, unless you change **"Port"**). Allow them from that machine's address on any firewall in between, and in the device's own SNMP access list. The device never connects to MonitorFlow for these checks.

## Add a device

1. On **Fleet**, click **"Add"**, then **"Add a device"**.
2. Give it a **"Name"**, its **"Address"** (an IP address or a DNS name) and, when you have several, its **"Site"**.
3. **"Checked from"**: the relay of its site is chosen when there is one, marked "(recommended)". Choose **"The central server"** to see the device from outside.
4. Keep **"Ping it every minute and raise a critical alert when it stops answering"** on for a ping with its alerts.
5. For SNMP, turn on **"Watch it over SNMP: traffic, state and what its kind of device reports"** and choose the **"Version"**:
   - **"SNMP v2c"**, the default, or **"SNMP v1 (old devices)"**: enter the **"Community"**.
   - **"SNMP v3"**: enter the **"User"**, its **"Authentication"** (SHA-1, SHA-256, SHA-384, SHA-512 or MD5) and **"Privacy"** (AES-128, AES-256 or AES-256 (Cisco)), and their passwords, 8 characters at least.

   Then click **"Detect"**: MonitorFlow asks the device what it answers and picks its **"Kind of device"**.
6. Click **"Add the device"**.

The device gets its own page, with its checks, their values and their alerts, and it can be silenced or put on a dashboard like a server. It is never shown as offline or waiting for an agent: its checks say what is wrong.

## What each kind of device gets

Every kind raises a critical alert when the device stops answering SNMP for 2 minutes. Then:

| Kind | Checks | Alerts |
| --- | --- | --- |
| Switch | SNMP, interfaces, temperatures | A link above 90% in or out for 10 minutes; more than one input error a second for 10 minutes; above 70 °C, critical above 80 °C, for 5 minutes |
| Router | SNMP, interfaces, processor, memory and storage, temperatures | The switch's, and the processor above 90% for 10 minutes |
| Firewall | SNMP, interfaces, processor, memory and storage, temperatures | The router's, and memory above 95% for 10 minutes |
| NAS | SNMP, interfaces, processor, memory and storage, temperatures | The processor above 90% and memory above 95%, for 10 minutes; storage above 85%, critical above 95%, for 5 minutes; the switch's temperatures |
| UPS | SNMP, UPS battery | Critical on battery and when the battery is low; under 20 minutes of runtime, critical under 10 |
| Printer | SNMP, printer supplies | A supply under 10%, critical under 2% |
| Generic | SNMP, interfaces | A link above 90% in or out for 10 minutes |

An interface that is down raises nothing by default, since a switch's unused ports are down. To be told when one port goes down, add an alert on that interface from the device's page.

To add a check later, open the device's **"Sensors"** tab and choose **"Add a check"**: **"It answers ping"**, **"A TCP port answers"**, **"A UDP port answers"**, or an application such as a database, Redis or a Kubernetes cluster, each with **"Checked from"**.

## Custom SNMP checks

Anything else the device answers over SNMP, like a firewall's sessions or a RAID state, is read by a custom check. On the device's **"Sensors"** tab, under **"Custom SNMP checks"**, choose **"Add a custom check"**: up to 10 channels per check, each an OID with its name, unit and limits, or a table read one row per entry. **"Test"** reads the device before you save. Names for vendors' objects and values (lookups, and MIB files you upload) are under **Settings › SNMP lookups and MIBs**.

## Change the credentials

On the device's page, open **"Details"**: the **SNMP** line says the version, the user and the port, never a password. **"Change…"** replaces them; a password or community left empty keeps the stored one. A device added without SNMP has **"Set up SNMP…"** there instead.

## When the alert fires

- **No SNMP answer**: check the community or the v3 passwords, and that the device allows SNMP from the relay or the central server.
- **Ping fails from the relay but not from the central server** (or the other way): the problem is on the network between them, not on the device.
- **On battery**: the UPS lost mains power. Its runtime left says how long you have.

## Your own servers' traffic

Servers with the agent measure the traffic, errors and drops of their own network interfaces too, with nothing to add: their **Sensors** tab has a row per interface.
