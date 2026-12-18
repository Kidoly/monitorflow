# Temporary copies of the design foundation

`Card`, `Form`, `ChoiceTiles`, `DropZone` and `Pill` are copies of the components of the
same names in `src/components/ui/`, made before the design foundation merged so
the fleet settings pages (sites, relays, SNMP, notifications, integrations)
could be written against its API. The foundation has merged; these pages still
import the copies. `ui/Form.tsx` has changed since (a field's hint and error
describe its control), and `Form.tsx` here adds `BackButton`, a `BackLink`
for a form opened in place.

To finish: import these names from `@/components/ui/...` in the pages that
use this folder, move `BackButton` to `ui/Form.tsx` or replace it, and delete
this folder.
