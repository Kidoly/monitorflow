# UI components

The shared pieces of the design (`docs/design/`, ADR-0202). Each file has a doc comment with the details; tokens come from `src/app/tokens.css`. Page code uses these components and tokens, never a hex colour: a colour that is missing is a new token in both `tokens.css` files.

## Tokens to know

- Surfaces, back to front: `--bg` (page, and inputs through `--field`), `--sunken` (table group rows, segmented controls, choice tiles, steps), `--surface` (cards, tables, tiles), `--hl` (hovered row), `--nav-active`.
- Text: `--text`, `--text-2` (labels, values at the right of a row), `--text-3`, `--muted` (grey lines), `--faint` (chevrons, counts), `--placeholder`.
- Borders: `--border` (cards, tables), `--border-soft` (rules between rows), `--border-strong` (controls, secondary buttons).
- Tones `ok`, `warn`, `bad`, `info`, `neutral`: `--ok` text, `--ok-bg`, `--ok-border`, and `--ok-solid` for dots, bars and filled buttons (`--on-warn-solid`, `--on-bad-solid` for text on them).
- `--accent` (checked boxes, focus, the chosen tile), `--selected-bg` / `--selected-text` (a chosen row or pill), `--primary` / `--on-primary` (the primary button).
- Sizes: `--control-h` 40 px (fields and buttons, so they line up), `--control-h-small` 34 px, `--chip-h` 36 px (filter pills), `--row-h` 44 px; radii `--radius-label` 7, `--radius-control` 8, `--radius-box` 10, `--radius-tile` 12, `--radius-panel` 14, `--radius-pill` 999; `--form-columns` the columns of a form: three at most, one on a phone (forms take the whole width, like pages).

## Components

| Component | Use |
|---|---|
| `Page` | The column of a page's blocks inside `<main>`: 20 px apart, across the whole width. |
| `PageHeader`, `RefreshLine` | Title line: the 28 px h1, status, actions; `RefreshLine` shows nothing while fresh and a muted "Updated 3 min ago" once a refresh fails. `detail` for detail pages (breadcrumb above, tint by status). |
| `Button`, `ButtonLink`, `buttonClass`, `fieldClass` | 40 px. `variant` `default` (secondary: transparent, strong border) / `k` (the one primary of a page: light fill in dark, dark fill in light) / `ghost` / `danger`; `size` `small` (34 px) / `large`. `fieldClass` gives an input, select or textarea the 40 px field look. |
| `SearchField` | `<SearchField label placeholder width shortcut ref value onChange />`: the input with its magnifier in a 40 px box; `shortcut="/"` shows the key (the page listens for it). Full width on a phone. |
| `FilterBar` | The filter row of a list, written to the URL. `filters`: `{ kind: "chips", name, label, all: { label, count }, options: [{ value, label, count, tone }] }` for the round "All 16 · Offline 1" pills (one chosen, filled like the primary); `{ kind: "toggle", name, label, value? }` pills; selects (`kind` omitted) drawn as pills. `search: { name, label, placeholder, width }` sits at the right with `trailing`. |
| `Pill`, `Pills` | `<Pill pressed count onClick>`: a 36 px round choice outside a filter bar (a scope, a channel to add); `pressed` tints it with the accent. `Pills label` wraps a row of them. |
| `Tag`, `Dot` | `<Tag tone>`: a small round word next to a name ("with approval", "you"). `<Dot tone />`: the 8 px dot before a value whose words say the state. A status is a `StatusLabel`, not a tag. |
| `StatusLabel`, `Label` | Status as a tinted word with a border, 7 px radius. `<StatusLabel kind="server" value="online" />`; free words with `<Label tone="warn">`. |
| `Card` | `<Card title meta actions description look flush level caps>`: a section of a page (surface, 14 px radius, 22 x 24 px inside, 16 px gaps). `look` `warn` / `bad` / `info` / `ok` tints it, `dashed` is the quiet box; `flush` drops the padding for a `RowList` or a bare `DataTable`; `caps` writes the title in small grey capitals (a group of rows). |
| `RowList`, `ListRow` | Rows in a `flush` card: `<ListRow title description status actions href tone lead />`. With `href` the row is a link with a chevron; `tone` `warn` / `bad` tints the row that needs someone. |
| `AttentionBanner`, `AttentionNote` | The "to do" banner at the top of a page: `<AttentionBanner tone="warn" title action={{ href, label }}>` with `AttentionNote` lines; `bad` when critical; `actions` for buttons instead of a link. One per page. |
| `SummaryTiles` | `<SummaryTiles label tiles={[{ key, label, value, tone, href }]} loading />`: small tiles of where things stand (a grey label, a dot, a few words), two by two on a phone. |
| `StatTiles` | Counters under a list's title that filter it; `compact` for detail pages, `dense` for the 84 px ones. |
| `FormCard`, `Field`, `FieldGroup`, `FieldRow`, `Advanced`, `FormActions`, `BackLink`, `FormCell` | The `Form*` screens: `BackLink` above, then `<FormCard title description onSubmit>` holding `Field label hint error optional` (a label above its 40 px control), `FieldGroup` for a radio group or `SegmentedControl`, `FieldRow columns` for fields side by side, `<Advanced summary note>` (the dashed "▸ Advanced · optional" fold), and `FormActions` (primary first, then Cancel as `ghost`). The card takes the whole page: up to three `Field`s a line, anything else a line of its own unless in a `FormCell`. |
| `DropZone` | `<DropZone title hint label accept multiple onFiles compact />`: the dashed box to drop files on, also a click to choose them. |
| `ChoiceTiles`, `LinkTiles` | Big tiles to pick a source or a kind: `<ChoiceTiles label options={[{ value, label, note, disabled }]} value onChange columns />` is a radio group; `LinkTiles items={[{ href, label, note }]}` the same as links. Two to five short words in a form stay a `SegmentedControl`. |
| `Checklist`, `Steps` | `<Checklist items={[{ key, state, label, action }]} />`: what must be true, one line each with a round ✓ or !. `<Steps label steps={[{ key, state, title, description, tag, action }]} />`: numbered setup tiles. `state` is `done` / `partial` / `todo`. |
| `DataTable`, `PrimaryCell`, `useUrlSort`, `problemsFirst` | List tables: 40 px head in small capitals, 44 px rows, sortable `<th aria-sort>`, sub-lines, row actions, expanded rows, Load more 50, skeleton rows; `rowGroup={(row) => "Needs a look · 1"}` opens each run of rows with a group line; `bare` inside a `TableBox` or a `flush` `Card`. |
| `TableBox` | A titled card around a `bare` `DataTable`: `title`, `meta` (a grey count), `actions` at the right. |
| `BulkBar` | The bar of a selection in a list. |
| `RowMenu` | The `⋯` button of a table row and its menu, driven by the keyboard too; `label` names the row ("Actions for Disk used /var"); `trigger` makes it a small labelled button ("Silence ▾"). |
| `Reason` | Why something is not OK, in the server's sentence; `short` keeps one line in a table cell, the whole sentence in the tooltip. |
| `Missing`, `missingText` | The word for a missing value: "None", "Not set", "Never", "Unknown", "Not yet", "No data". |
| `Hint`, `InfoTip`, `Tooltip` | `<Hint tone label>`: a short badge for a state that is not the default ("Rollback limited ⓘ"), explained in a tooltip on hover or focus; `InfoTip` the ⓘ that explains a section's normal state; `Tooltip` any short text with a longer one. Text only, never an action. |
| `FactsBox` | The two-column facts list of detail pages. |
| `Breadcrumb`, `Tabs`, `TabPanel` | Detail page navigation; tabs are words with a 2 px underline on the chosen one. |
| `Switch` | Every yes/no setting: `<Switch checked onChange label note />`. Real checkboxes (styled globally, 18 px, the accent when checked) stay for picking items in a list. |
| `Combobox` | `<Combobox id labelledBy groups={[{ key, label, options: [{ value, label, detail, hint, keywords, chosenLabel }], shortcuts }]} value onChange placeholder note />`: a field that opens a grouped list and narrows it as one types (label, detail, group and `keywords`, accents ignored), for a choice among dozens; a few choices stay a `<select>`. `detail` sits at the right (a unit), `hint` shows on the active option only (a technical name); `shortcuts` groups repeat options found elsewhere and hide while searching. ARIA 1.2 combobox: the focus stays in the field, arrows, Home, End, Enter, Escape. |
| `SegmentedControl` | One choice among two to five short options (theme, source, scope), on a sunken track, the chosen one filled. |
| `InlineConfirm` | In-place confirmation with a reason and a danger button naming the target. |
| `Toast` | `<Toast message onClose />`: a short confirmation at the bottom right of the window ("Dashboard saved") in a `role="status"` region, with a × to close; it goes after 4 s, not while hovered or focused, and appears without sliding when reduced motion is asked. `message` null shows nothing. |
| `SecretField` | A secret shown once, with Copy. |
| `RelativeTime` | `<time>` reading "12 s ago", exact time in the title. `time.ts` also has `formatDuration` ("2 h 52 min") and `formatDay` ("10:12 today"). |
| `Banner`, `LoadingBlock`, `EmptyState`, `ErrorState`, `StaleBanner`, `NotFound`, `NoPermission` | Page states. `Banner tone` has the tone's background and border. Every empty state names its next action as a button; `NoMatches` in `FilterBar.tsx` is the one for filtered lists. |
| `TimeChart` | SVG line chart with thresholds, markers, band, keyboard cursor and legend toggles. |
| `Sparkline` | A small line of recent values in a table cell, without axes; the status stays in words next to it. |
| `ChartMarks`, `shapeSeries` | The lines, areas or columns of a dashboard chart in an SVG, after `shapeSeries` gathers and stacks the series. |
| `Gauge`, `BarList`, `Donut`, `Heatmap`, `StateGrid`, `Timeline` | Dashboard panels: a dial with threshold bands, horizontal bars, a ring of shares, a row of cells per series over time, a square per server, alert stretches per server. Drawn so a 2019 TV shows them too (ADR-0099). |
| `Markdown` | The small Markdown of text panels and, with `variant="ai"`, of the AI's diagnosis; built from React elements, never from HTML. |
| `Logo` | The MonitorFlow logo, decorative: the name always sits next to it. |

Polling: `usePolledData` in `src/lib/usePolledData.ts` (15 s, keeps the last payload, `stale` on failure). URL state: `src/lib/urlState.ts`; scope (`?customer=`): `src/lib/scope.ts`. Tests mock `next/navigation` with `src/test/navigation.ts`.
