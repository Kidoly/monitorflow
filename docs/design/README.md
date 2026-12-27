# MonitorFlow UI design handoff

Target stack: Next.js static export, React 19, TypeScript, CSS Modules, CSS custom properties on `:root`, no component library, hand-written SVG charts.

## Status: history, and where the current reference is

This folder is the design handoff the web interface was first built from, in October 2026. The December 2026 redesign replaced most of its looks and some of its structure (ADR-0202, ADR-0203, ADR-0204, then ADR-0213 to ADR-0221 for settings rows and dashboards). The redesign mockup itself is not in this repository.

What is current:

- `tokens.css`, kept identical to `web/src/app/tokens.css` (ADR-0202);
- the shared components of `web/src/components/ui/` and their README;
- "The system in one paragraph" and "Shared components" below, updated for the redesign;
- the ADRs above, and the pages themselves: the read-only demo build of [demo.md](../demo.md) shows them without a server.

What is history, kept as it was handed off: `screens/*.html`, "Screen list and routes" and "Interaction notes", and `simplicity-audit.md` with its pictures in `simplicity-audit/`, an audit of October 2026 whose tasks became Phase 8 of the [roadmap](../roadmap.md). Where they differ from the pages, the pages and the ADRs win; the main differences are listed under each section.

## What is in this folder

- `tokens.css`: every colour, size and font as CSS variables, light and dark (`data-theme="dark"` on `<html>`, or `prefers-color-scheme` when unset). Since ADR-0202 the dark set follows the December 2026 redesign mockup and the light set is its counterpart.
- `screens/*.html` (history): one self-contained HTML file per screen (open in a browser), the reference for structure when the pages were first built; colours and sizes now follow `tokens.css` (ADR-0202), and the fleet, the sidebar and Settings changed structure since (ADR-0203, ADR-0204). Files ending in `.dark.html` are the same screen with the dark token set. `00-design-system.html` shows every component in isolation. `09-page-states.html` shows loading, empty, error, stale, not-found, no-permission and the phone layout.
- `simplicity-audit.md` and `simplicity-audit/` (history): the audit of October 2026 behind Phase 8 of the roadmap, with the screenshots it was made from.
- The markup in each screen is the intended DOM: real `<nav>`, `<table>`, `<button>`, `<a>`, `<label>`, `aria-current`, `aria-sort`, `role="tablist"`. Reproduce its structure and class roles in CSS Modules; copy numeric values (sizes, paddings, radii) exactly, do not round them.

## The system in one paragraph

Layered neutral surfaces (ADR-0202): the page (`--bg`, `#0f1012` in dark), cards and tables on `--surface` with a 1 px `--border` and a 14 px radius, a darker `--sunken` for table group rows, segmented controls and choice tiles, `--hl` for a hovered row. In light mode panels carry a very soft `--shadow-panel`; dark mode relies on the step between surfaces. Fields, selects and secondary buttons are 40 px with an 8 px radius and `--border-strong`; the one primary button of a page is the light fill on dark (`--primary`). Inter 14 px / 1.5, the h1 28 px bold; a page takes the whole width of the main column, with 32 x 40 px around it, forms included (ADR-0202 as amended). Status is never a symbol or a colour alone: it is a word inside a tinted label (the tone's background, border and text, contrast >= 4.5:1): Online / Offline / Revoked, OK / Warning / Critical / Unknown, Pending / Approved / Installed / Failed / Rejected, Read-only / Low-impact / High-impact / Forbidden. Tables have 44 px rows under a 40 px head in small capitals, five columns or fewer; secondary facts go in a grey sub-line under the main cell. Each list page is: title line -> counters (stat tiles) -> filter row (round quick-filter pills with counts, selects, the search at the right) -> one table with row actions at the right. Detail pages are: breadcrumb -> title with status label and actions -> a two-column facts box -> tabs or a big chart -> tables. Forms sit in a card as wide as the page under a "← Back" link, their fields up to three a line (`--form-columns`) and anything else a line each, rare settings folded under "Advanced", the buttons at the bottom.

## Shared components

Page code builds on `web/src/components/ui/`; its README lists each component with its props, and each file's doc comment has the details. In short:

| Pattern in the mockup | Component |
|---|---|
| `.card`, a section of a page | `Card` (`look` warn / bad / info / ok / dashed, `flush`, `caps`) |
| `.row`, the rows of a card | `RowList`, `ListRow` (`href` makes it a link with a chevron, `tone` tints it) |
| The `Form*` screens: back link, fields, `.adv`, `.ft` | `BackLink`, `FormCard`, `Field`, `FieldGroup`, `FieldRow`, `Advanced`, `FormActions` |
| `.drop` | `DropZone` |
| `.tool`, `.tile`: tiles to pick a source or a kind | `ChoiceTiles` (radio group), `LinkTiles` (links) |
| `.pill`, `.tag`, `.dot` | `Pill`, `Pills`, `Tag`, `Dot` |
| `.step` | `Checklist` (Approvals), `Steps` (On-call) |
| The "to do" banner at the top of a page | `AttentionBanner`, `AttentionNote` |
| The state tiles of Settings | `SummaryTiles` |
| The search box with its magnifier and `/` | `SearchField` |
| `.chip`: "All 16 · Offline 1" | `FilterBar` with `{ kind: "chips" }` |
| Group rows of a table | `DataTable` `rowGroup` |
| `.sw`, `.seg`, `.cb` | `Switch`, `SegmentedControl`, every checkbox (global style) |
| Counters | `StatTiles` |
| Buttons and fields | `Button`, `ButtonLink`, `fieldClass` |

## Screen list and routes

History: the handoff's screens and the routes it gave them. Since then, sign-in is `/login/`, campaigns are `/campaigns/`, mirrors and agent updates stay under `/admin/`, and the old `/admin/` settings pages lead to their `/settings/` page. The fleet is one table, "Needs a look" first, then "Online", the site a column, with quick filters (ADR-0204), not servers grouped by site. A server's page has more tabs (Logs, Dependencies, Terminal, Files, Desktop, Inventory, and Flows for a device).

| File | Route | Notes |
|---|---|---|
| 01-sign-in | /signin/ | two error states: wrong credentials, server unreachable |
| 02-fleet | / | status strip (every page) instead of counters; servers grouped by site, healthy sites folded to one line (ADR-0130) |
| 03-server-sensors | /servers/view/?id= | facts box, then the sensor list (Sensor, Status, Last value); tabs Sensors / Updates / Commands |
| 03b-sensor | /servers/sensor/?id=&sensor= | counters, big chart with thresholds and Opened marker, configuration facts, incidents of this sensor; with an open incident, or one chosen with `&incident=`, the incident's header, tiles, timeline and chat with the AI on the same page (ADR-0227) |
| 03c-server-updates | /servers/view/?id=&tab=updates | patch workflow: Scan now, counters by status, table with Approve / Reject per row, Apply approved |
| 03d-server-commands | /servers/view/?id=&tab=commands | command history, output expands under the row |
| 04-incidents | /incidents/ | filters in URL, Load more 50 |
| 05-incident | /incidents/view/?id= | an offline server or relay; a sensor's incident is shown on 03b, where this address sends it (ADR-0227) |
| 06-admin-relays | /settings/relays/ and /settings/relays/view/?id= | list, then detail: facts box + "Servers connecting through <relay>" |
| 07-admin-sites | /settings/sites/ | grouped by customer, inline New site form, permanent-name note |
| 08-admin-enrollment-tokens | /settings/add-servers/ | form on top, success panel below (token shown once, Copy, snippet), table with inline revoke |
| 10-mirrors, 10b-mirror-detail | /admin/mirrors/ | counters, table; detail: snapshots table, runs table with expandable log |
| 11-campaigns | /updates/campaigns/ | counters, campaigns table, servers-of-running-campaign table |
| 12-approvals | /remediation/approvals/ | one table for waiting / running / decided; AI reasoning expands under the row, marked untrusted; tier comes from rules |
| 13-audit-log | /remediation/audit/ | append-only, no edit or delete controls in the DOM |
| 14-users-roles | /settings/users/ | counters, users table with Grants / Disable |

## Interaction notes

History: the handoff's notes. Since then, table rows are 44 px under a 40 px head (ADR-0202), quick filters with counts are round pills (ADR-0202), the fleet groups its rows into "Needs a look" and "Online" (ADR-0204), and inside a settings page the sidebar is "← Settings" and the list of settings pages (ADR-0203).

Interaction notes: navigation and shell

• Sidebar is a <nav aria-label="Main"> of <a> links; the active link carries aria-current="page" and is drawn as a raised surface on the sidebar tone. Open incident count is a <span> inside the Incidents link with aria-label="3 open incidents".
• Scope switcher is a <button aria-haspopup="listbox"> that opens a two-level list (customer → sites). It shows only the customer name; the site filter lives in the filter bar. Choice is stored in the URL (?customer=acme) so every page keeps it and links are shareable.
• Skip link is the first focusable element; it targets <main id="main">.
• Theme: a data-theme attribute on <html> ("light" | "dark" | absent = follow prefers-color-scheme), stored in localStorage. All colours are CSS variables, so components never branch on theme.
• Status is never a symbol: every status, severity and state is a word inside a tinted label (light background, dark text of the same hue, ≥ 4.5:1). The word is the accessible name.
• At < 1100 px the sidebar collapses to icons with tooltips; at < 800 px it becomes a top bar with a menu button and the content stacks.

Interaction notes: tables and charts

Tables
• 52 px rows, 14 px text, five columns or fewer; secondary facts (OS, agent version, relay) are a 12 px grey sub-line under the hostname.
• Sortable headers are <th aria-sort> wrapping a <button>; click toggles asc/desc and the header shows "↑" or "↓" as text. Sort and filters live in the URL query.
• Default order of the fleet is offline first, then hostname (ADR-0197, which replaced "Problems first": open critical, open warning, offline, certificate warning). Online rows follow; at 1,000+ rows the list is virtualised (react-window or a simple windowed slice) under a sticky <thead>.
• Keyboard: Tab moves between links and buttons in reading order; Enter on a hostname opens the server page.
• Relative times: <time datetime="…" title="2026-10-22 14:31:53">12 s ago</time>; the exact time is also in the accessible name.
• Polling: a single useInterval(15 000) per page; on failure the state keeps the last payload and sets stale=true, which shows the banner and leaves the table untouched.

Charts
• Pure SVG in a <figure> with <figcaption> listing series and thresholds.
• Hover readout: onPointerMove over a transparent <rect> covering the plot area; nearest sample by x, a vertical guide line and a readout box with time + one row per series. Keyboard: the plot <rect> is focusable (tabindex=0), ← → move the cursor one sample; the readout text is in an aria-live="polite" region.
• Threshold lines: <line stroke-dasharray="4 3"> plus a <text> label right-aligned above the line ("Warning 80 %").
• Markers (Opened, Resolved): vertical lines with a label at the top; the open window is a translucent band.
• Ticks: 5 y ticks from a nice-number scale; x ticks every 1/6 of the range, HH:MM for ≤ 24 h, DD MMM for 7 d.
• Max 8 series; legend items are <button aria-pressed> that toggle a series (dimmed, not removed).

Interaction notes: forms, confirmations, secrets

• Inline confirmation replaces the trigger button in place (no modal): a bordered box with the consequence sentence, the reason <select>, Cancel and the danger button whose label names the target ("Revoke web-01"). The danger button is disabled until a reason is chosen. Focus moves to the select on open and back to the trigger on cancel.
• Secrets shown once: the token field is a read-only <input> with a Copy button (navigator.clipboard, then the button reads "Copied" for 2 s and announces it through aria-live). The warning banner precedes the field in DOM order.
• Filter bar: round 36 px pills (quick filters with counts, one chosen; toggles; native <select>-backed menus), and a search <input type="search"> at the right; every change updates the URL with history.replaceState and refetches. "Clear" resets to the scope only.
• Load more: a <button> appends 50 rows and keeps focus on the first new row's first link.
• Responsive: at ≤ 1280 px the facts list goes to a single column and the chart grid to 2 columns; on a tablet charts are 1 column; on a phone only the Incidents list and page are expected to be used, read-only.

Interaction notes: coming next

• Approvals: the AI text block is visually marked "AI-generated, untrusted" and is never rendered as HTML (plain text, pre-wrap). The risk tier label comes from the rule engine response, with the matched rule shown in monospace; the AI never sets it.
• Edit then approve: the command becomes an editable <textarea>; approving re-evaluates the tier server-side and shows the new tier before the final confirm.
• Campaign waves: each wave is a <details> block; progress bars are <progress> elements with a text percentage beside them.
• Mirrors: run logs are a <pre> with max-height and a "Wrap lines" toggle; "Sync now" is disabled while a run is in state running.
• Audit log: no edit or delete controls exist in the DOM at all; filters are the same filter bar component.

## Rules that are easy to get wrong

- `.btn-k` (black button) is also used on `<a>`: declare it with higher specificity than the global `a` colour rule, or scope link colour with `a:not(.btn)`.
- Topology diagrams, side-by-side boxes of different heights and open confirmation dialogs were removed on purpose; do not add them back. Group rows came back with the redesign, as `DataTable` `rowGroup`: the fleet's "Needs a look" and "Online" (ADR-0204) and the table group rows of the system paragraph above.
- No icons for status. Pills in a filter row are for quick filters with a count (ADR-0202); other filters stay selects. Panels carry `--shadow-panel` and nothing heavier; menus carry `--shadow-menu`.
- No hex colour in page CSS: use a token, or add one to both `tokens.css` files.
