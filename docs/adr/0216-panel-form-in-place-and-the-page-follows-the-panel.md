# ADR-0216: The panel form opens where it was asked for, and the page follows the panel

Date: 2026-12-18
Status: accepted; extends ADR-0095 (dashboards) and ADR-0178 (the panel editor)

## Context

Reproduced in the demo, while editing a dashboard:

- The panel form was drawn above the grid while "Add a panel" sits under it. On a dashboard of a few panels, the form opened about 1,500 px above the viewport and the focus stayed on the page: nothing seemed to happen.
- After "Add panel", the form closed and nothing scrolled. The new panel was at the end of the grid, out of sight, and nothing said it had been added or that the dashboard still had to be saved.
- Each panel's toolbar ended with a red "Remove" that removed the panel at once, and in narrow panels it wrapped alone onto its own line.
- A new panel was always Large, so one added after a Large panel left a hole in the row and started the next.

## Decision

### The form opens where it was asked for

- "Add a panel" (under the panels, or in the empty state) is replaced by the form.
- "Edit" replaces the panel with the form, across a whole row of the grid. The form's preview draws the panel as it is being changed, so the panel is not shown twice.
- On open, the form is scrolled into view, smoothly unless the user prefers reduced motion, and the focus goes to its first control: the first input, select, textarea or button inside it, not a named field, so the form's fields can change without changing this.
- While a form is open, the other panels' toolbars are disabled: the panels stay where the form expects them.
- "Cancel" closes the form and gives the focus back to the button that opened it.

### After the form, the page goes to the panel and says so

- After "Add panel" or "Done", the page scrolls to the top of the panel. A panel is drawn before its data and grows when the data comes: if it grows within 2 s, it is brought into view again, once.
- The panel is outlined with the accent colour, fading out over 2 s. With reduced motion, the outline is static and goes after 2 s.
- A small note, "Added, remember to save" or "Changed, remember to save", sits on the panel's top border until the next change or until the editor closes. Screen readers skip it, as the status below says it in full.
- A polite status (`role="status"`), in the page while editing, says "Panel “CPU usage” added. Remember to save.", or changed, or removed.
- The focus goes to the panel's Edit button, never back to the page.

### Destructive actions sit in a menu, with a confirmation

The toolbar under a panel being edited keeps Edit, Earlier, Later and the width, and ends with a ⋯ menu (`RowMenu`) holding "Remove…". Choosing it opens an in-place confirmation (`InlineConfirm`) under the toolbar, naming the panel and saying it leaves the dashboard when saved. Cancel gives the focus back to the ⋯ button; once removed, the focus goes to the next panel's Edit button, else the previous one's, else "Add a panel".

The rule for the editor: a destructive action is not a red button among the others but an item of a menu, confirmed in place. The width and the menu wrap together, so the toolbar never leaves one control alone on a line.

### A new panel fills the last row

`defaultWidth(panels)` places the panels as the CSS grid does on its three columns (one wider than what is left of a row starts the next row) and gives a new panel the columns left free on the last row: Narrow after a Large panel, Large after a Narrow one, Large when the row is full or the dashboard empty. A new panel is never Full width by default. On a tablet or a phone the grid has fewer columns; the widths keep their meaning there.

## Consequences

- No change to the API or to the stored spec. Existing dashboards draw as before.
- The focus moves, the scrolling, the outline and the status live in `DashboardPanelFlow.tsx`, apart from the panel form, which can change its fields freely.
- A panel being edited is seen only in the form's preview until the form closes.
- Tests drive these steps in `DashboardPanelFlow.test.tsx`; jsdom has no `scrollIntoView` or `ResizeObserver`, so the code checks for them and the tests stub the first.
