# ADR-0215: Dashboard editor: one period control, unsaved changes, an address for a new dashboard

Date: 2026-12-18
Status: accepted; amends the time range and editing parts of ADR-0095 and ADR-0178

## Context

Testing the dashboard editor turned up problems at the top of the page:

- Two controls set a period. The range buttons beside the title changed only the address (`?range=`), as ADR-0095 wants while viewing; the "Default range" select of the form changed what Save keeps. Choosing 24 h with the buttons while editing, then saving, brought the dashboard back to 6 h: the buttons had not changed the draft, and creating a dashboard replaced the address, dropping `?range=`.
- Save was greyed out while a panel form was open, without saying why.
- Nothing said a change was not saved yet, nothing confirmed a save, and leaving the page dropped every change without a word.
- A new dashboard lived at `/dashboards/view/?new=1`, the address of an existing one with a flag.

## Decision

**One period control while editing.** Editing shows one group of choices, 1 h to 30 d, labelled "Time range: the one chosen here is saved as the default". Choosing one sets the draft's `spec.range`, and the panels show that range at once; the address's `?range=` is ignored while editing. The separate default select is gone. Save, a creation or an update, clears `?range=`, so the page shows the period just saved. Viewing, the buttons stay what ADR-0095 says, a look at another period kept in the address, and a star marks the dashboard's own.

**A bar for the editor.** Editing replaces the title line with a bar held at the top of the window: back to the list, the name as a large field (its label hidden, an example under it while empty, no placeholder that would look typed), "Unsaved changes", Cancel, Save and a ⋯ menu. Who it is shared with and the period sit under it. The bar's height is given to the page as `--dashboard-bar-h` and as the window's scroll padding, so the panel form's preview and anything scrolled into view stay below it. Viewing, Delete and Make a copy move into the ⋯ menu for those who may change the dashboard; those who cannot keep Make a copy in sight.

**Unsaved changes.** The marker shows while Save would change something: the draft differs from the saved dashboard (keys in any order, the sharing compared without its display name), or, for a new dashboard, once anything is set. While there are some, closing or reloading the tab asks first (`beforeunload`), and the page's own back link and Cancel ask in the bar before dropping them. After a save, a toast says "Dashboard saved" (the new shared `ui/Toast`). A dashboard just created is handed to its page in memory, so it shows at once with the toast instead of loading again.

**Save and an open panel form.** Save stays disabled while a panel form is open, a panel being added or changed, and says why in visible text, with two ways out: submit the open form (as its own button would, so its checks apply), or discard it.

**An address for a new dashboard.** A new dashboard is edited at `/dashboards/new/`, a page of its own in the static export (ADR-0014). The list's "New dashboard" buttons lead there with the scope. `/dashboards/view/?new=1` still works: it replaces itself with `/dashboards/new/`, keeping `?customer=` and `?site=`. The sidebar keeps Dashboards current, as for every page under `/dashboards/`.

## Consequences

- What the editor shows is what Save keeps: there is no hidden second period.
- The App Router cannot hold a navigation inside the app. The sidebar, the status strip and the browser's back button leave the editor without asking; only the page's own back link and Cancel, and closing or reloading the tab, ask. Holding every navigation would mean wrapping Next's router or patching the history API, which a framework update could break silently.
- The toast is a shared component, for the next action whose result is not otherwise in view.
- Two addresses show the editor of a new dashboard for as long as old links last; the old one only redirects.
