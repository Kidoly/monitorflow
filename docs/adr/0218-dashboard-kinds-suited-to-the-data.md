# ADR-0218: Offer only the ways to draw a panel that suit its data, and say what a switch changed

Date: 2026-12-18
Status: accepted; amends the editor of ADR-0178

## Context

The panel form (ADR-0178) offers every kind for every metric: a pie of CPU usage, columns of temperatures, a gauge of a ping that is up or down. These panels draw, but they mislead: shares of a percentage add up to nothing, and a column per period stacks values that do not add up. The redesign mockup of the editor offers only the kinds that suit a percentage, and says so in the heading of the section.

Choosing another kind also changes other fields without a word. `withKind` gives each kind its defaults: a gauge shows one value, so a chart's "one line per server" becomes "Highest"; a list gets an order; a table drops thresholds, unit, scale and colour; the title follows when it was not typed. From a table, which keeps its metric in its first column, any other kind fell back to CPU usage.

## Decision

**Four classes of values.** The form reads what a panel's values are from its metric (a table's first column), and from the unit chosen under Advanced, which wins over the name:

| Class | Metrics | Kinds offered, in this order |
| --- | --- | --- |
| Yes or no | Names ending in `_up`, `_active`, `_loaded`, `_installed` (the names that are bad when low, ADR-0095); the name wins over a unit | State grid, chart, heatmap, one figure, table |
| Percentage | Unit `ratio` | Chart, areas, heatmap, gauge, one figure, bars, top list, state grid, table |
| Measure that does not add up | Units `celsius`, `seconds` | As a percentage |
| Amount that adds up | Bytes, rates, counts and plain numbers: everything else, as `panelAdditive` decides for stacking | As a percentage, with columns over time and a pie |

Columns and pies are for amounts that add up: columns stack across servers and a pie shows each server's share of the total. A heatmap of a yes or no value shows when each server was down, so it is offered there; a gauge, a top list and bars of a 0 or 1 say less than a state grid. Panels that show no metric (server states, alerts, notes, a map) keep their kinds as before.

**The panel's own kind stays.** When the kind of a panel being edited does not suit its data (made before this change, or its metric changed since), its tile stays, last, chosen, dashed and marked "Not suited". Hiding it would change the panel without the person asking. Once another kind is chosen, the unsuited tile goes.

**The heading says why**: "Draw as: only those suited to a percentage are offered" ("Représentation : seules celles adaptées à un pourcentage sont proposées").

**A note of what a switch changed.** Choosing a tile writes, in a polite live region (`role="status"`) under the tiles, what changed besides the kind: how servers combine ("A gauge shows a single value: servers now combine as Highest"), the order of a list, the display settings the new kind does not use, and "Title updated" when the title follows the choices (a typed title stays and is not mentioned). Going from a list to one line per server is not news and is not noted. The note goes away once the panel changes again.

**A table's metric survives a switch**: drawn another way, a table keeps its first column's metric and instance.

Each radio of the tiles carries its kind as its `value` and is named by its visible words (`aria-labelledby`), the "Not suited" mark being its description.

## Consequences

- Fewer tiles, each a sensible result; the API and the stored spec do not change, and every existing dashboard renders as before.
- A metric of unknown meaning is a plain number, so it is offered as an amount that adds up; a unit chosen under Advanced narrows it.
- A new kind is added to `KINDS_BY_DATA` for the classes it suits, or a metric never offers it.

## Alternatives considered

- **Disable the unsuited tiles instead of hiding them.** Teaches what exists, but doubles the tiles and a disabled control does not say why; the heading does.
- **Switch the kind automatically when the metric changes to one it does not suit.** That is the silent change this decision removes; the mark leaves the choice to the person.
