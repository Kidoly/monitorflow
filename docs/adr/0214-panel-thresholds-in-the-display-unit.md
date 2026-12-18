# ADR-0214: Panel thresholds typed in the display unit, checked for bounds and order

Date: 2026-12-18
Status: accepted; amends the thresholds of ADR-0178 (panel display options)

## Context

ADR-0178 gave dashboard panels `thresholds` (`warning`, `critical`) and a scale (`min`, `max`), in the metric's unit: 0 to 1 for ratios. The panel form took the raw number, under Advanced, with a note saying "0.8 for 80 %". People typed what they read on the panel: 80 for 80 %. The API checked only that the numbers were finite, so a CPU gauge saved with a warning of 80 and a critical of 0.5 went from 0 to 8 000 %, and its amber stretch, drawn from 80 down to 0.5, went round through the opening of the dial and out of its card. Nothing said that the pair was the wrong way round either: the direction of a threshold comes from the metric (ADR-0178), which the form did not show.

## Decision

**Typed in the display unit, stored in the metric's unit.** The panel form shows and takes thresholds and the scale in the unit the panel draws: percent for ratios, with a "%" inside the field, so 80 means 0.8 and "0,5" means 0.005. Other units are typed as they are stored. The spec does not change: values stay in the metric's unit, and no migration rewrites a dashboard.

**Bounds.** A threshold of a ratio is from 0 to 100 % (0 to 1 stored); any other threshold is a finite number. The scale of a ratio may pass 100 %, as stacked areas do; its end must be above its start.

**Order.** Where high is bad (CPU, disk used), the warning is below the critical value. Where low is bad (available memory, free space, a service up: the rule of ADR-0095 that picks the worst servers), the warning is above it. Equal values are refused. One threshold alone has no order.

**The form says it.** The thresholds leave Advanced for the main column, as a section that names the bad side ("Above is bad", "Below is bad (memory available)"), with labels that follow it ("Warning from", "Critical below"). A field that is not a number, or a percentage out of 0 to 100, has its message under it; a pair in the wrong order names both values with their unit, says which must be higher or lower, and offers to swap them. What was typed stays while it is wrong. Add (or Done) stays disabled until the thresholds and the scale are valid, with the reason next to it.

**Reading what was saved before.** A stored threshold impossible for its unit (a ratio's outside 0 to 1, such as 80) is left out when a panel is drawn: it does not stretch the scale, colour a value or draw a line. Opening such a panel in the form shows it converted (8 000 %) with its message, so the user fixes it. Valid dashboards draw as before.

**Drawing.** A gauge's coloured stretches are clamped to its scale and always drawn upwards; an empty one, as the amber stretch of a pair saved in the wrong order, is left out, matching the colour a value takes. The dial's labels and marks stay inside its box.

The API applies the same bounds and order when a dashboard is written (ADR-0221), so a client of `/api/v1` cannot store what the form refuses.

## Consequences

- People type what they read; the scale of a gauge no longer depends on a slip of the decimal point.
- A dashboard saved with an impossible threshold draws without it until edited, rather than with a scale of thousands of percent.
- The form computes thresholds from what is typed: changing the metric to another unit keeps the numbers shown and stores them in the new unit, as they read.

## Alternatives considered

- **Store percentages for ratios.** Clearer to a person reading the spec, but every stored dashboard, the data requests and the API clients would change meaning; a spec version for a display concern.
- **Rewrite stored thresholds on read (80 to 0.8).** Guesses intent: 80 for a ratio might have meant 80 % or been a slip, and a silent rewrite hides it. Leaving it out and showing it in the form lets the owner decide.
- **Swap an inverted pair silently.** The values might be right and the metric wrong; the form says it and offers the swap instead.
