import { describe, expect, it } from "vitest";

import type { FileEntry } from "./api";
import { cleanPath, crumbs, foldersFirst, hasFilesTab, isFile, isFolder, joinPath, parentOf, validName } from "./files";

const entry = (name: string, kind: FileEntry["kind"], target_kind: FileEntry["target_kind"] = null): FileEntry => ({
  name,
  path: `/x/${name}`,
  kind,
  size: 0,
  modified_ms: null,
  rights: "rw-r--r--",
  owner: null,
  group: null,
  link_target: null,
  target_kind,
});

describe("files paths", () => {
  it("cuts a path into clickable folders", () => {
    expect(crumbs("/", "linux")).toEqual([{ label: "/", path: "/" }]);
    expect(crumbs("/etc/nginx", "linux")).toEqual([
      { label: "/", path: "/" },
      { label: "etc", path: "/etc" },
      { label: "nginx", path: "/etc/nginx" },
    ]);
    expect(crumbs("C:\\Windows\\System32", "windows")).toEqual([
      { label: "C:", path: "C:\\" },
      { label: "Windows", path: "C:\\Windows" },
      { label: "System32", path: "C:\\Windows\\System32" },
    ]);
  });

  it("joins and goes up as the server writes paths", () => {
    expect(joinPath("/", "etc", "linux")).toBe("/etc");
    expect(joinPath("/etc", "hosts", "linux")).toBe("/etc/hosts");
    expect(joinPath("C:\\", "Windows", "windows")).toBe("C:\\Windows");
    expect(parentOf("/etc/hosts", "linux")).toBe("/etc");
    expect(parentOf("/etc", "linux")).toBe("/");
    expect(parentOf("/", "linux")).toBeNull();
    expect(parentOf("C:\\Windows", "windows")).toBe("C:\\");
    expect(parentOf("C:\\", "windows")).toBeNull();
  });

  it("cleans a typed path or refuses it", () => {
    expect(cleanPath(" /var//log/ ", "linux")).toBe("/var/log");
    expect(cleanPath("/", "linux")).toBe("/");
    expect(cleanPath("var/log", "linux")).toBeNull();
    expect(cleanPath("/etc/../root", "linux")).toBeNull();
    expect(cleanPath("c:/Users/Public", "windows")).toBe("c:\\Users\\Public");
    expect(cleanPath("D:", "windows")).toBe("D:\\");
    expect(cleanPath("\\\\server\\share", "windows")).toBeNull();
    expect(cleanPath("C:\\file.txt:stream", "windows")).toBeNull();
  });

  it("takes one part as a name", () => {
    expect(validName("nginx.conf", "linux")).toBe(true);
    expect(validName("a/b", "linux")).toBe(false);
    expect(validName("..", "linux")).toBe(false);
    expect(validName("", "linux")).toBe(false);
    expect(validName("a\\b", "windows")).toBe(false);
    expect(validName("a:b", "windows")).toBe(false);
  });

  it("lists folders and links to folders first", () => {
    const rows = [entry("b.txt", "file"), entry("zeta", "folder"), entry("A.txt", "file"), entry("logs", "link", "folder")];
    expect(rows.sort(foldersFirst).map((e) => e.name)).toEqual(["logs", "zeta", "A.txt", "b.txt"]);
    expect(isFolder(entry("l", "link", "folder"))).toBe(true);
    expect(isFile(entry("l", "link", "file"))).toBe(true);
    expect(isFile(entry("d", "other"))).toBe(false);
  });

  it("shows the tab only where the agent accepts files and the role may", () => {
    const access = { can_open: true, can_review: true, recorded: true, idle_timeout_minutes: 15, desktop_clipboard: true, desktop_files: false };
    const base = { kind: "agent" as const, revoked_at: null, remote_terminal: access, command_kinds: { remote_files: "accepted" } };
    expect(hasFilesTab(base)).toBe(true);
    expect(hasFilesTab({ ...base, command_kinds: { remote_files: "off" } })).toBe(false);
    expect(hasFilesTab({ ...base, command_kinds: { remote_session: "accepted" } })).toBe(false);
    expect(hasFilesTab({ ...base, remote_terminal: { ...access, can_open: false } })).toBe(false);
    expect(hasFilesTab({ ...base, revoked_at: "2026-12-01T00:00:00Z" })).toBe(false);
  });
});
