import type { RegistryType, ServerDetail } from "./api";
import { acceptance, type Acceptance } from "./commandKinds";

/** What the agent does with the Registry tab, as it last reported. */
export const registryAcceptance = (server: Pick<ServerDetail, "command_kinds">): Acceptance =>
  acceptance(server.command_kinds?.remote_registry);

/**
 * Whether the server's page has a Registry tab: Windows servers whose agent accepts it, for people
 * whose role may open terminals, as for Files, Processes and Services.
 */
export const hasRegistryTab = (
  server: Pick<ServerDetail, "kind" | "os_family" | "remote_terminal" | "revoked_at" | "command_kinds">,
): boolean =>
  server.kind !== "device" &&
  server.os_family === "windows" &&
  !server.revoked_at &&
  !!server.remote_terminal?.can_open &&
  registryAcceptance(server) === "accepted";

/** The types the tab writes, in the order of the form's list. */
export const WRITABLE: readonly RegistryType[] = ["REG_SZ", "REG_EXPAND_SZ", "REG_MULTI_SZ", "REG_DWORD", "REG_QWORD", "REG_BINARY"];

/** The parts of a key's path, each with the path that opens it; the roots first, as "". */
export function crumbs(path: string): { label: string; path: string }[] {
  const names = path ? path.split("\\") : [];
  return [{ label: "", path: "" }, ...names.map((label, i) => ({ label, path: names.slice(0, i + 1).join("\\") }))];
}

/** The path of `name` under `path`; a root under the empty path. */
export const childPath = (path: string, name: string): string => (path ? `${path}\\${name}` : name);

/**
 * Why `data` does not fit `type`, or null: the same rules as the server, so a mistake shows before
 * anything is sent. Strings take anything but NUL; a REG_MULTI_SZ has no empty line.
 */
export function dataProblem(type: RegistryType, data: string): "nul" | "emptyLine" | "dword" | "qword" | "binary" | null {
  if (data.includes("\0")) return "nul";
  const number = (max: bigint) => {
    const text = data.trim();
    if (!/^(0[xX][0-9a-fA-F]+|[0-9]+)$/.test(text)) return false;
    return BigInt(text) <= max;
  };
  switch (type) {
    case "REG_MULTI_SZ": {
      const lines = data.replace(/\n$/, "").split("\n");
      return data !== "" && lines.some((l) => l.replace(/\r$/, "") === "") ? "emptyLine" : null;
    }
    case "REG_DWORD":
      return number(0xffff_ffffn) ? null : "dword";
    case "REG_QWORD":
      return number(0xffff_ffff_ffff_ffffn) ? null : "qword";
    case "REG_BINARY": {
      const digits = data.replace(/[\s,]/g, "");
      return digits.length % 2 === 0 && /^[0-9a-fA-F]*$/.test(digits) ? null : "binary";
    }
    default:
      return null;
  }
}

/** Whether `name` has `text` in it, ignoring case; the default value matches its shown name. */
export const matchesName = (name: string, text: string, shown = name): boolean => {
  const wanted = text.trim().toLowerCase();
  return !wanted || name.toLowerCase().includes(wanted) || shown.toLowerCase().includes(wanted);
};
