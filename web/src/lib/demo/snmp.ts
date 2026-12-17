import type { SnmpLookup, SnmpLookupEntry, SnmpState } from "../api";

/** A built-in lookup as the server lists it (crates/snmp/src/library.rs). */
function builtin(id: string, name: string, values: [number, string, SnmpState][]): SnmpLookup {
  const entries: SnmpLookupEntry[] = values.map(([value, entry, state]) => ({ value, name: entry, state }));
  return {
    id: `builtin:${id}`,
    builtin: true,
    customer_id: null,
    name,
    entries,
    otherwise: "warning",
    used_by: 0,
    updated_at: null,
    can_change: false,
  };
}

/** The server's built-in lookups; the demo has no lookup or MIB of its own. */
export const SNMP_LOOKUPS: SnmpLookup[] = [
  builtin("ok_warning_failed", "OK, warning, failed", [
    [1, "OK", "ok"],
    [2, "Warning", "warning"],
    [3, "Failed", "critical"],
  ]),
  builtin("truth_value", "True or false (TruthValue)", [
    [1, "True", "ok"],
    [2, "False", "critical"],
  ]),
  builtin("if_status", "Interface status (IF-MIB)", [
    [1, "Up", "ok"],
    [2, "Down", "critical"],
    [3, "Testing", "warning"],
    [4, "Unknown", "warning"],
    [5, "Dormant", "ok"],
    [6, "Not present", "critical"],
    [7, "Lower layer down", "critical"],
  ]),
  builtin("device_status", "Device status (HOST-RESOURCES-MIB)", [
    [1, "Unknown", "warning"],
    [2, "Running", "ok"],
    [3, "Warning", "warning"],
    [4, "Testing", "warning"],
    [5, "Down", "critical"],
  ]),
  builtin("battery_status", "Battery status (UPS-MIB)", [
    [1, "Unknown", "warning"],
    [2, "Normal", "ok"],
    [3, "Low", "critical"],
    [4, "Depleted", "critical"],
  ]),
  builtin("enabled", "Enabled or disabled", [
    [1, "Enabled", "ok"],
    [2, "Disabled", "warning"],
  ]),
];
