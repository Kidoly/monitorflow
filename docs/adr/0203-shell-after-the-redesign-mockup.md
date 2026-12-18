# ADR-0203: The page chrome after the redesign mockup

Date: 2026-12-17
Status: accepted; amends ADR-0133 (the sidebar inside a settings page), ADR-0137 (the sidebar's items) and ADR-0201 (the settings sidebar's order)

## Context

The redesign mockup draws every signed-in page with the same chrome: a 240 px sidebar with the product's name in 16 px bold, small muted section headings (Monitoring, Updates, Remediation), items of 10 by 8 px with an 8 px radius, the current one on a raised tone in 500, and a hairline on its right. Above the page, the status strip is a row of small tinted panes with a 7 px radius.

Two more things change with it. The sidebar has Inventory and Reports in Monitoring: both are pages people open now and then, a search over the fleet and a monthly report, not daily work, and they make the section the longest of the three. The owner chose to take them out. And inside a settings page the sidebar lists every settings page again with its own search (ADR-0133), which repeats the Settings page and pushes the page one is on into a long list; the mockup shows "← Settings" and the page one is on, nothing else.

Another change replaces the colour tokens with the mockup's palette at the same time. This one changes structure, sizes and spacing only, and draws every colour from a token.

## Decision

**The sidebar's items.** Monitoring keeps Fleet, Dashboards, Network maps, Incidents and On call. Inventory (`/inventory/`) and Reports (`/reports/`) lose their items and keep their pages and addresses: bookmarks, guides and links people share still open them, and nothing else links to them. A preference stored while they had items (`inventory` or `reports` in `hidden` or `order`) is ignored like any identifier the sidebar does not know (ADR-0137): it does nothing, and the editor keeps it stored as it is.

**Inside a settings page** the sidebar is "← Settings", which opens the Settings page in the current scope, then every settings page the person may open, in the groups and order of ADR-0201 under the app sidebar's small headings, the page one is on marked current, each with "Critical" or "Warning" when it needs someone. The search stays on the Settings page. The way back to where one was in the app goes: the Settings page has the full sidebar.

*Amended for 0.16.1:* the first version showed only "← Settings" and the page one was on, as the mockup does. With one item the sidebar was empty and moving between settings pages took a detour through the Settings page each time, so the list came back, without its search.

**Sizes and spacing** follow the mockup: the sidebar's padding is 24 by 16 px, the main column's 32 by 40 px (28 px under 1100 px, 16 px on a phone). Every colour is a token; the one shade the tokens lack, the text of an item that is not current, is a mix of `--text` and `--muted` kept in the shell's stylesheet. The rail of icons (ADR-0137), the count of open incidents, the scope switcher, the phone menu and the keyboard behaviour do not change.

**The status strip** draws each count as a pane with a 7 px radius: a zero count on the surface with its word muted, a count above zero tinted in its state's colour with a hairline of the same hue (ADR-0174). The line wraps on a wide screen and still slides sideways on a phone (ADR-0174).

**The phone pages and the pages before signing in** take the same shapes: the name in 16 px bold, cards with a 14 px radius, 40 px fields and buttons with an 8 px radius, the current phone tab on the raised tone of the current sidebar item.

## Consequences

- Inventory and Reports need their address to be opened from the interface. The guide on the inventory says so.
- A person who customised the sidebar loses nothing: their other choices still apply.
- A settings page no longer leads straight to another settings page; it takes a step through the Settings page.
- When the tokens change, these pages take the new colours without a change here.
