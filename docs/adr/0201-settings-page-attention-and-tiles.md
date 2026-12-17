# ADR-0201: The Settings page says first what needs someone, and sums up the server

Date: 2026-12-17
Status: accepted; amends ADR-0133; the sidebar inside a settings page shows only that page since ADR-0203

## Context

ADR-0133 made `/settings/` a list of groups, each row with one status line under its description, a line that needs someone tinted and counted on the Settings item. A Settings page with a problem looked like any other: the reader had to scan eighteen rows to find the tinted one, and nothing said what to do about it. The state of the server itself (which version, the last backup, how long the certificate authority lasts, which AI) was spread over four rows, in sentences that wrapped. Meanwhile, the notices above every page of a global administrator (a newer release, the certificate authority, the license) repeated on Settings what its rows said.

The redesign mockup of the page puts the search beside the title, a banner above everything when something needs someone, four tiles for the server, and the groups on two fixed columns, each row with a short state at its right.

## Decision

**What needs someone comes first.** Each status that is `warn` or `bad` carries what goes wrong, what to do and the words of a button: "Nobody is told about critical incidents. No notification channel. Add an email, Slack, Teams or a webhook. [Add a channel]". The page shows the most pressing one in a banner (critical before warning, then in the order of the page), says how many others need someone, and tints their rows. The count on the Settings item is unchanged. While a search is typed, the banner and the tiles step aside so the results sit under the field.

**Four tiles** for those who see the pages behind them, global administrators: the server's version and whether it is up to date, the last backup, until when the certificate authority is valid, and the AI model. Each leads to its page. They come from the reads the status lines already make: no endpoint is added, as ADR-0133 decided for the lines.

**Two columns in a fixed order.** Left: Fleet (sites, add servers, relays, move from another tool), Alerting (notifications, SNMP lookups and MIBs, integrations), AI & extensions (AI, plugins). Right: Access & security (users and roles, sign-in, API keys, certificate authority), System (general, server update, backups, license), My account (preferences). On a narrow screen the right column follows the left one. The certificate authority moves to Access & security; Preferences, under My account, comes last. The sidebar inside a settings page follows the same order.

**States are a few words at the right** of each row ("2 sites", "1 in use", "Up to date", "OK", "Valid"); the details moved to the tiles and the banner.

**The notices above every page leave the Settings page alone**, as each already left out the page it leads to: the banner and tiles say the same there.

`/` goes to the search from anywhere on the page, outside a field.

## Consequences

- A new status that can be `warn` or `bad` should carry its banner words; without them the banner falls back to the state and the page's name.
- A license whose plan does not include the Enterprise edition, with central servers added, now counts as critical on Settings, as the notice above every page already said.
- The order of `SETTINGS_GROUPS` is the reading order of both columns; a group's `column` places it on a wide screen.
