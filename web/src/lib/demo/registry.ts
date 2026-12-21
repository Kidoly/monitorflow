// The Registry tab in the demo (ADR-0241): files-01, the Windows server that allows the other tools,
// with a few made-up keys; every change is refused like other writes.

import type { RegistryKey, RegistryValue } from "../api";

type Node = { values?: [name: string, type: string, data: string][]; keys?: Record<string, Node> };

const sz = (data: string) => (data.length + 1) * 2;

const TREE: Record<string, Node> = {
  HKLM: {
    keys: {
      SOFTWARE: {
        keys: {
          Microsoft: {
            keys: {
              "Windows NT": {
                keys: {
                  CurrentVersion: {
                    values: [
                      ["CurrentBuild", "REG_SZ", "20348"],
                      ["CurrentMajorVersionNumber", "REG_DWORD", "10"],
                      ["EditionID", "REG_SZ", "ServerStandard"],
                      ["InstallationType", "REG_SZ", "Server"],
                      ["ProductName", "REG_SZ", "Windows Server 2022 Standard"],
                    ],
                  },
                },
              },
              "Windows Defender": { values: [["DisableAntiSpyware", "REG_DWORD", "0"]] },
            },
          },
          MonitorFlow: {
            values: [
              ["", "REG_SZ", "MonitorFlow agent"],
              ["InstallDir", "REG_EXPAND_SZ", "%ProgramFiles%\\MonitorFlow"],
            ],
          },
          "Example Backup": {
            values: [
              ["Destinations", "REG_MULTI_SZ", "\\\\nas-01\\backup\n\\\\nas-02\\backup"],
              ["RetentionDays", "REG_DWORD", "30"],
              ["LastRun", "REG_QWORD", "133800000000000000"],
              ["Signature", "REG_BINARY", "4d 46 01 00"],
            ],
          },
        },
      },
      SYSTEM: {
        keys: {
          CurrentControlSet: {
            keys: {
              Services: {
                keys: {
                  DFSR: { values: [["Start", "REG_DWORD", "2"]] },
                  MonitorFlowAgent: { values: [["Start", "REG_DWORD", "2"]] },
                  Spooler: { values: [["Start", "REG_DWORD", "2"], ["DisplayName", "REG_SZ", "Print Spooler"]] },
                },
              },
            },
          },
        },
      },
    },
  },
  HKU: { keys: { ".DEFAULT": {}, "S-1-5-18": {} } },
};

/** First-level keys and what holds a protected one, as the server says. */
const PROTECTED = [
  "HKLM\\SOFTWARE\\Microsoft\\Windows Defender",
  "HKLM\\SYSTEM\\CurrentControlSet\\Services\\MonitorFlowAgent",
];
// Windows compares names without case, as the server does.
const isUnder = (path: string, key: string) => {
  const [p, k] = [path.toLowerCase(), key.toLowerCase()];
  return p === k || p.startsWith(`${k}\\`);
};

/** A key of files-01, or null where there is none. */
export function registryKey(key: string): RegistryKey | null {
  const names = key ? key.split("\\") : [];
  let node: Node = { keys: TREE };
  for (const name of names) {
    const next = Object.entries(node.keys ?? {}).find(([k]) => k.toLowerCase() === name.toLowerCase());
    if (!next) return null;
    node = next[1];
  }
  const values: RegistryValue[] = (node.values ?? [])
    .map(([name, type, data]) => ({ name, type, data, size: type === "REG_DWORD" ? 4 : type === "REG_QWORD" ? 8 : sz(data), cut: false }))
    .sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()));
  return {
    path: key,
    parent: names.length === 0 ? null : names.slice(0, -1).join("\\"),
    subkeys: Object.keys(node.keys ?? {})
      .sort((a, b) => a.toLowerCase().localeCompare(b.toLowerCase()))
      .map((name) => {
        const path = key ? `${key}\\${name}` : name;
        const protectedKey = path.split("\\").length <= 2 || PROTECTED.some((p) => isUnder(p, path) || isUnder(path, p));
        return { name, path, protected: protectedKey };
      }),
    values,
    truncated: false,
    account: "NT SERVICE\\MonitorFlowAgent",
    can_change: true,
    protected: names.length === 0 || PROTECTED.some((p) => isUnder(key, p)),
  };
}
