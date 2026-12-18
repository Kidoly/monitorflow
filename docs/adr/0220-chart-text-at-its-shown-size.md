# ADR-0220: Charts drawn at the size they are shown, their text never under 12 px

Date: 2026-12-18
Status: accepted; amends the drawing of charts in ADR-0178 and ADR-0099

## Context

`TimeChart`, the chart over time of the dashboards, server pages, incidents and rule previews, drew its SVG in a box 1000 units wide with 12-unit text, and the browser scaled the whole drawing to the width it got. A panel half a page wide showed its axis labels at about 8 px, the preview of the panel form (about 300 px wide) at about 4 px: unreadable, and smaller still on a phone. The chart of a screen (ADR-0099) was already measured, but its text followed the screen's size down to 11 px on a 720p screen, its last time label was cut at the right edge, and a panel with sixty series drew sixty lines whose legend squeezed the plot to a few pixels.

## Decision

**Laid out at the width it is shown.** `TimeChart` measures the width of its SVG (a ResizeObserver, or the window's resize where there is none) and lays the drawing out in pixels at that width: one unit is one pixel, so its 12 px text is 12 px on screen at every width. The height is about a quarter of the width, from 160 to 300 px. The margins follow the labels: the left one fits the longest value label, the right one half of the last time label.

**Fewer labels rather than smaller ones.** The time axis keeps every one of its seven ticks, every second, every third or only the two ends, whichever is the first whose labels stay apart. Markers' labels go right of their line, else left of it, and on a second row when they would touch another.

**Screens.** The chart of a screen keeps its text as large as the panel's, and never under 12 px. Like the dashboard page, it draws eight series at most and says how many it left out.

## Consequences

- A chart in a narrow place is taller than before, relative to its width, and its text is as large as on a wide page.
- Before it is measured (tests, the first render), the chart is drawn as 1000 px wide and scaled, as before.
- The label widths are estimated from their length, not measured: a label of wide characters can come closer to its neighbour than planned.
