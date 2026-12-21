import { describe, expect, it } from "vitest";

import { registryKey } from "./demo/registry";
import { childPath, crumbs, dataProblem, hasRegistryTab, matchesName } from "./registry";

describe("registry", () => {
  it("shows the tab only on Windows, where the agent accepts it and the role may open terminals", () => {
    const access = { can_open: true, can_review: true, recorded: true, idle_timeout_minutes: 15, desktop_clipboard: true, desktop_files: false };
    const base = {
      kind: "agent" as const,
      os_family: "windows",
      revoked_at: null,
      remote_terminal: access,
      command_kinds: { remote_registry: "accepted" },
    };
    expect(hasRegistryTab(base)).toBe(true);
    expect(hasRegistryTab({ ...base, os_family: "debian" })).toBe(false);
    expect(hasRegistryTab({ ...base, command_kinds: { remote_registry: "off" } })).toBe(false);
    // Another tool's consent is not this one's.
    expect(hasRegistryTab({ ...base, command_kinds: { remote_services: "accepted" } })).toBe(false);
    expect(hasRegistryTab({ ...base, remote_terminal: { ...access, can_open: false } })).toBe(false);
    expect(hasRegistryTab({ ...base, revoked_at: "2026-12-01T00:00:00Z" })).toBe(false);
    expect(hasRegistryTab({ ...base, kind: "device" })).toBe(false);
  });

  it("splits a path into the keys that open it", () => {
    expect(crumbs("")).toEqual([{ label: "", path: "" }]);
    expect(crumbs("HKLM\\SOFTWARE\\Example")).toEqual([
      { label: "", path: "" },
      { label: "HKLM", path: "HKLM" },
      { label: "SOFTWARE", path: "HKLM\\SOFTWARE" },
      { label: "Example", path: "HKLM\\SOFTWARE\\Example" },
    ]);
    expect(childPath("", "HKU")).toBe("HKU");
    expect(childPath("HKLM\\SOFTWARE", "Example")).toBe("HKLM\\SOFTWARE\\Example");
  });

  it("checks data against its type as the server does", () => {
    expect(dataProblem("REG_SZ", "anything at all")).toBeNull();
    expect(dataProblem("REG_SZ", "a\0b")).toBe("nul");
    expect(dataProblem("REG_MULTI_SZ", "one\ntwo\n")).toBeNull();
    expect(dataProblem("REG_MULTI_SZ", "")).toBeNull();
    expect(dataProblem("REG_MULTI_SZ", "one\n\ntwo")).toBe("emptyLine");
    expect(dataProblem("REG_DWORD", "4294967295")).toBeNull();
    expect(dataProblem("REG_DWORD", "0xFFFFFFFF")).toBeNull();
    expect(dataProblem("REG_DWORD", "4294967296")).toBe("dword");
    expect(dataProblem("REG_DWORD", "-1")).toBe("dword");
    expect(dataProblem("REG_QWORD", "18446744073709551615")).toBeNull();
    expect(dataProblem("REG_QWORD", "18446744073709551616")).toBe("qword");
    expect(dataProblem("REG_BINARY", "01 0a, FF")).toBeNull();
    expect(dataProblem("REG_BINARY", "")).toBeNull();
    expect(dataProblem("REG_BINARY", "0a f")).toBe("binary");
    expect(dataProblem("REG_BINARY", "zz")).toBe("binary");
  });

  it("filters on names, the default value by its shown name", () => {
    expect(matchesName("InstallDir", "")).toBe(true);
    expect(matchesName("InstallDir", "dir")).toBe(true);
    expect(matchesName("", "default", "(Default)")).toBe(true);
    expect(matchesName("Level", "dir")).toBe(false);
  });

  it("gives the demo's Windows server keys, the protected ones marked", () => {
    const roots = registryKey("")!;
    expect(roots.subkeys.map((k) => k.name)).toEqual(["HKLM", "HKU"]);
    expect(roots.parent).toBeNull();
    const microsoft = registryKey("hklm\\software\\microsoft")!;
    expect(microsoft.protected).toBe(false);
    expect(microsoft.subkeys.find((k) => k.name === "Windows Defender")?.protected).toBe(true);
    expect(registryKey("HKLM\\SOFTWARE\\Microsoft\\Windows Defender")!.protected).toBe(true);
    const backup = registryKey("HKLM\\SOFTWARE\\Example Backup")!;
    expect(backup.values.map((v) => v.type)).toEqual(["REG_MULTI_SZ", "REG_QWORD", "REG_DWORD", "REG_BINARY"]);
    expect(registryKey("HKLM\\SOFTWARE\\Missing")).toBeNull();
  });
});
