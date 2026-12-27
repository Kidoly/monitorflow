# ADR-0202: The redesign's palette, sizes and shared components

Date: 2026-12-17
Status: accepted

## Context

The web interface was built from the design handoff in `docs/design/`: a light-first palette, 36 px controls, 52 px table rows, 6 and 10 px radii, and no pills in filter rows. The redesign mockup of December 2026 (47 screens, all dark) changes most of these values and repeats patterns that the pages drew each in their own CSS: cards, the form layout with its advanced fold, a drop zone, tiles to pick a source, small tags, setup steps, a banner of what needs someone, and round quick filters with counts. Ten page threads restyle the screens in parallel; without a shared base each would copy the mockup's values and patterns its own way.

## Decision

**Tokens.** `tokens.css` (the same file in `docs/design/` and `web/src/app/`, kept identical) takes the mockup's values for the dark set: page `#0f1012`, surfaces `#17181b` and `#131416`, hover `#1a1b1f`, borders `#26282d`, `#222428` and `#33363c`, text `#e7e7ea` down to `#6b6e75`, the accent `#5b8def`, and four tones each with text, background, border and a solid colour. The light set is its counterpart: the same tokens and sizes, light colours. The theme stays a choice (System, Light, Dark); the dark set is what the mockup shows. Token names are kept so every page follows without a change; new ones are added (`--sunken`, `--field`, `--text-2`, `--text-3`, `--faint`, `--placeholder`, `--border-soft`, `--*-border`, `--*-solid`, `--accent`, `--selected-*`, `--primary`, `--chip-h`, `--form-max`).

**Sizes.** Controls and buttons are 40 px, so a field and its button line up; filter pills 36 px; table rows 44 px under a 40 px head. Radii are 7 px for labels, 8 px for controls, 10 and 12 px for small boxes and tiles, 14 px for cards, 999 px for pills. Inter 14 px; the h1 is 28 px bold. A page's content takes the whole width of `<main>`; only form screens keep a readable width (`--form-max`, or 760 px with their back link). *Amended for 0.16.1:* the first version capped pages at 1120 px, centred, as the mockup does, and some at 760 to 960 px, which left half of a wide screen empty. *Amended after 0.19.0:* forms no longer stop at 560 px either, for the same reason. A form's card takes the whole page and `--form-columns`, which replaces `--form-max`, puts its fields up to three a line, then two, then one on a phone. A group of choices, a fold, a note or the buttons take a line each, so a field alone stays a third of the page wide and none is stretched across it.

**Shared components.** The patterns found on several screens become components of `components/ui/`, documented in its README: `Card`, `RowList` and `ListRow`; `FormCard`, `Field`, `FieldGroup`, `FieldRow`, `Advanced`, `FormActions` and `BackLink`; `DropZone`; `ChoiceTiles` and `LinkTiles`; `Pill`, `Tag` and `Dot`; `Checklist` and `Steps`; `AttentionBanner`; `SummaryTiles`; `SearchField`. `FilterBar` gains `chips`, the round quick filters with counts, one chosen; `DataTable` gains group rows. The banner and tiles that the Settings page drew itself (ADR-0201) are now `AttentionBanner` and `SummaryTiles`.

The primary button is the light fill on dark (`--primary`), dark on light. Status stays a word in a tinted label; a dot only ever sits before words that say the state.

## Consequences

- Pages use tokens and these components, not hex colours or copies of the mockup's classes; a missing colour is a new token in both files.
- The rule "no pills for filters" of the handoff is lifted for quick filters with counts; other filters stay selects.
- The handoff's screens in `docs/design/screens/` keep their structure but no longer their colours or sizes; the mockup is the reference for looks.
