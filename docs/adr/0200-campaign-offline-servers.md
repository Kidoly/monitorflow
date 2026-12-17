# ADR-0200: Servers offline for a campaign's window are set aside, not failed

Date: 2026-12-17
Status: accepted; amends ADR-0033

## Context

ADR-0033 counts a command that expires as a failure: "an agent offline for a whole window fails its wave, which an administrator sets the threshold for". With the default threshold, the first failure, one server switched off for the night stops the whole campaign, and the servers of the next batches wait for someone. In use, the owner's monthly campaign ended with fourteen servers updated and two that never got the command, both offline, and nothing installed on them; the campaign said it had failed. An offline server is not a broken update: nothing happened on it, and the next window would do.

The redesign of the campaign form offers "Do not count offline servers as failures: they are set aside and taken up at the next window". What "taken up at the next window" means for a campaign that does not run again by itself had to be decided.

## Decision

**A campaign option, off by default.** `retry_offline` (in the request, and in every campaign the API answers) sets aside the servers its commands never reached. It is off by default so existing campaigns and API clients behave as before; the web interface ticks it for new campaigns. It can change at any time, even during a run, as the threshold and running again at each window can (ADR-0173, ADR-0188). A major upgrade refuses it: it moves one server at a time through its checks and snapshots (ADR-0182), and is not one to resume unattended.

**Never reached.** A server is set aside when every command the campaign queued for it in this run (its update, or the steps before it: package sources to pin, a local snapshot) expired before its agent took it, and none was delivered. A command that reached the agent and failed, a server revoked or refused, and a server whose sources are being put back are failures as before.

**Set aside, then tried at the following windows.** The runner, at each step of a campaign with the option:

1. sets aside each server never reached: it no longer counts against its batch's failure threshold, its batch goes on without it, and its commands are cleared so it gets new ones;
2. queues them again as soon as a window is open, in whichever batch they were (a command shorter than its window is tried again in the same window);
3. takes a server back as an ordinary target once one of its commands reaches it: its result counts as any other;
4. gives it up once a window after the one it was set aside in did not reach it either. Without windows, a campaign may run at any time, so one more try is the one more window.

The run ends once every other server has finished and the set-aside servers were reached or given up. A server given up stays "expired": it is in `failed` and `expired` of the run's counts, so "Run again on the failed servers" (ADR-0173) and the list's "to look at" (the redesign) take it, but it never fails the campaign. A recurring campaign runs again as usual (ADR-0188).

**Storage.** `campaigns.retry_offline`, and on each target `aside_window` (the end of the window it was first found offline in, `infinity` without windows) and `aside_state` (`waiting` or `given_up`), kept with past runs too (migration `20270110090000_campaign_offline_servers`).

**API.** A server set aside and not yet reached has the status `set_aside`; `progress.set_aside` counts them (they are also in `pending` or `in_progress`). The rest of the shape is unchanged.

Rejected:

- Retrying until the server comes back, however long. A server retired without being removed would keep a campaign running for ever.
- Waiting for set-aside servers before the next batch. One server off for the night would hold every later batch, which is what the option is meant to avoid.
- Leaving them for the next run only. A campaign that does not run again by itself would never take them up without someone pressing "Run again", while the owner asked for the next window.

## Consequences

- A campaign is no longer failed by servers that were simply off; it says which ones did not get the update, and still runs them again on request.
- A run may last one window longer than its batches while it waits for set-aside servers.
- Set-aside servers are updated after later batches: the pilot-then-rest order does not hold for them. An administrator who needs the order keeps the option off.
