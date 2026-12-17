# Temporary copies of the design foundation

`Card`, `Form`, `ChoiceTiles`, `DropZone` and `Pill` are copies of the components of the
same names on the `web/design-foundation` branch (`src/components/ui/`), with
the same names and props, so the fleet settings pages (sites, relays, SNMP,
notifications, integrations) are written against that API before it merges.
Tokens the foundation adds have a fallback to today's tokens here.

When the foundation merges: import these names from `@/components/ui/...`,
delete this folder, and move `BackButton` (a `BackLink` for a form opened in
place) to `ui/Form.tsx` or replace it.
