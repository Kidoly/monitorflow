# ADR-0217: Grouping, naming and searching metrics in the panel form

Date: 2026-12-18
Status: accepted; extends ADR-0178 (the panel form) and ADR-0095 (dashboards)

## Context

The first choice of the panel form (ADR-0178), Show, was a native `<select>` with three groups: health sources, six common metrics, and every other metric. A real fleet reports about 45 metrics. Only built-in metrics had a title (`server.metric.*`), so a check's metrics showed their raw names (`authentik_response_seconds`), titles that carry their unit were listed next to their twin ("Mémoire disponible" and "Mémoire disponible (octets)"), and a long list could not be searched. The Watches field listed raw instances ("Tout", "0", "total") for every metric, even one without any.

## Decision

**A searchable field.** Show is a combobox (`ui/Combobox`, ARIA 1.2 with a listbox popup): typing narrows a grouped list, the focus stays in the field, the arrows, Home and End move, Enter chooses, Escape and Tab put the chosen label back. Typing alone changes nothing in the panel. The component is built here, not taken from a library, like the rest of `ui/`.

**Groups.** In this order:

1. Santé (Health): server states, alerts, notes and a network map, the sources that are not metrics.
2. Fréquentes (Frequent): the common metrics of `COMMON_METRICS`, in that order. They also stay in their own group, so this group hides while searching and no metric shows twice.
3. The built-in families, from the sensor name a metric starts with (ADR-0015): Système (`systemd`, `windows_service`, `services`, `log`, `eventlog`, `script`, `scheduler`, `hyperv`, `virt`, `uptime`), Processeur (`cpu`), Mémoire (`memory`), Disque (`disk`, `diskio`), Réseau (`net`, `ping`, `port`, `flow`).
4. One group per check, from the start of its metric names up to the first underscore: `monitorflow_authentik_*` is "Authentik (contrôles)", `snmp_*` is "SNMP (contrôles)". A check that writes a single metric does not get a group.
5. Autres (Other): those single metrics and names without an underscore.

The glossary says "check" ("contrôle") for what writes these metrics, and avoids "probe", so the check groups say "(contrôles)", not "(sondes)".

**Names.** Each option is a label with its unit at the right: "en %", "en octets", "octets/s", "bits/s", "par seconde", "secondes", "°C", "nombre", read from the end of the metric's name like every other unit (`unitOf`). A built-in metric's label is its title with a bracketed ending removed, so "Mémoire disponible (octets)" becomes "Mémoire disponible" next to the same label in %, told apart by the unit; two metrics with the same label are listed together, the percentage first. Any other metric is named from its name: no `monitorflow_` prefix, no unit ending, no check name when its group says it, underscores as spaces, the first letter and known acronyms (CPU, HTTP, SNMP...) in capitals. Once chosen, a check's metric names its check too ("Authentik : Response"), since the field shows no group. The technical name is a detail: on the active option and as a tooltip, never in the list itself.

**Search.** Every word typed must be found in the option's label, unit, group or technical name, without case or accents: "memoire" finds "Mémoire disponible", "authentik" a whole check, `diskio_queue` one metric.

**Watches.** The field is named by what a metric's instances are: "Cœur CPU" ("Tous les cœurs", "Total", "Cœur 0"...) for `cpu_*`, "Point de montage" for `disk_*`, "Disque" for `diskio_*` (whose instances are devices, not mount points), "Interface" for `net_*` and `snmp_if_*`, and the glossary's "Surveille" for the rest rather than "instance", which the glossary keeps off screen. It shows only when the metric has more than one instance on the dashboard's servers, or when the panel already watches one. What is stored does not change: no instance means all of them, `total` is the total.

## Consequences

- No change to the API or to the stored spec; every dashboard renders as before.
- A check whose name holds an underscore (`my_app`) is grouped under its first word ("My"); the full name still finds it.
- New built-in sensor kinds join a family by adding their name to `SENSOR_FAMILY` in `lib/metricCatalog.ts`; until then they get a group of their own like any check.
- The table's column choices still use a `<select>`; they can move to the combobox later.
