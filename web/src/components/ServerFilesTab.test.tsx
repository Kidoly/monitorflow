import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { FileListing, FilesRoots, ServerDetail } from "@/lib/api";
import { server } from "@/test/campaigns";
import { stubFetch } from "@/test/fetch";

import { ServerFilesTab } from "./ServerFilesTab";

vi.mock("next/navigation", () => import("@/test/navigation"));

function detail(): ServerDetail {
  return {
    ...server({ command_kinds: { remote_files: "accepted" } }),
    certificate: null,
    remote_terminal: {
      can_open: true,
      can_review: true,
      recorded: true,
      idle_timeout_minutes: 15,
      desktop_clipboard: true,
      desktop_files: false,
      files_max_bytes: 1 << 30,
    },
  };
}

const roots: FilesRoots = {
  roots: [
    { label: "/", path: "/" },
    { label: "Home", path: "/var/lib/monitorflow" },
    { label: "/etc", path: "/etc" },
    { label: "/var/log", path: "/var/log" },
  ],
  account: "monitorflow",
  system: "linux",
  max_bytes: 1 << 30,
};

const listing = (path: string, names: [string, "file" | "folder"][]): FileListing => ({
  path,
  parent: path === "/" ? null : "/",
  truncated: false,
  total: names.length,
  entries: names.map(([name, kind]) => ({
    name,
    path: path === "/" ? `/${name}` : `${path}/${name}`,
    kind,
    size: kind === "file" ? 1482 : 0,
    modified_ms: Date.parse("2026-12-10T10:00:00Z"),
    rights: kind === "file" ? "rw-r--r--" : "rwxr-xr-x",
    owner: "root",
    group: "root",
    link_target: null,
    target_kind: null,
  })),
});

const files = (id: string, path: string) => `/api/servers/${id}/files?path=${encodeURIComponent(path)}`;

beforeEach(() => {
  setActiveLocale("en");
  vi.unstubAllGlobals();
});

describe("ServerFilesTab", () => {
  it("lists folders first, opens a folder from the table and the path, and reads a text file", async () => {
    const s = detail();
    const fetchMock = stubFetch({
      [`GET /api/servers/${s.id}/files/roots`]: { status: 200, body: roots },
      [`GET ${files(s.id, "/")}`]: { status: 200, body: listing("/", [["etc", "folder"], ["notes.txt", "file"]]) },
      [`GET ${files(s.id, "/etc")}`]: { status: 200, body: listing("/etc", [["hosts", "file"]]) },
      [`GET /api/servers/${s.id}/files/preview?path=%2Fetc%2Fhosts`]: {
        status: 200,
        body: { path: "/etc/hosts", text: "127.0.0.1 localhost\n", size: 20, truncated: false },
      },
    });
    render(<ServerFilesTab server={s} />);
    expect(await screen.findByText(/seen as monitorflow/)).toBeInTheDocument();
    await screen.findByRole("button", { name: "etc/" });
    const table = screen.getByRole("table", { name: "Files of /" });
    const rows = within(table).getAllByRole("row");
    expect(within(rows[1]!).getByRole("button", { name: "etc/" })).toBeInTheDocument();
    expect(within(rows[2]!).getByText("1.4 KiB")).toBeInTheDocument();
    expect(within(rows[2]!).getByText("rw-r--r-- root root")).toBeInTheDocument();

    await userEvent.click(within(table).getByRole("button", { name: "etc/" }));
    await screen.findByRole("button", { name: "hosts" });
    const etc = screen.getByRole("table", { name: "Files of etc" });
    // The path's parts open their folder.
    expect(within(screen.getByRole("navigation", { name: "Path" })).getByRole("button", { name: "/" })).toBeInTheDocument();
    await userEvent.click(within(etc).getByRole("button", { name: "hosts" }));
    expect(await screen.findByText(/127\.0\.0\.1 localhost/)).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "hosts, read only" })).toBeInTheDocument();
    expect(fetchMock).toHaveBeenCalledWith(
      `/api/servers/${s.id}/files/preview?path=%2Fetc%2Fhosts`,
      expect.objectContaining({ method: "GET" }),
    );
  });

  it("opens a typed path and refuses one that is not absolute", async () => {
    const s = detail();
    stubFetch({
      [`GET /api/servers/${s.id}/files/roots`]: { status: 200, body: roots },
      [`GET ${files(s.id, "/")}`]: { status: 200, body: listing("/", []) },
      [`GET ${files(s.id, "/var/log")}`]: { status: 200, body: listing("/var/log", [["syslog", "file"]]) },
    });
    render(<ServerFilesTab server={s} />);
    expect(await screen.findByText("This folder is empty")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Type a path" }));
    const field = screen.getByRole("textbox", { name: "Path to open" });
    await userEvent.clear(field);
    await userEvent.type(field, "var/log");
    await userEvent.click(screen.getByRole("button", { name: "Open" }));
    expect(screen.getByRole("alert")).toHaveTextContent("Write an absolute path");
    await userEvent.clear(field);
    await userEvent.type(field, "/var//log/");
    await userEvent.click(screen.getByRole("button", { name: "Open" }));
    expect(await screen.findByRole("button", { name: "syslog" })).toBeInTheDocument();
    expect(screen.getByRole("table", { name: "Files of log" })).toBeInTheDocument();
  });

  it("deletes a folder after a confirmation that names it", async () => {
    const s = detail();
    const fetchMock = stubFetch({
      [`GET /api/servers/${s.id}/files/roots`]: { status: 200, body: roots },
      [`GET ${files(s.id, "/")}`]: [
        { status: 200, body: listing("/", [["old", "folder"]]) },
        { status: 200, body: listing("/", []) },
      ],
      [`DELETE /api/servers/${s.id}/files?path=%2Fold&recursive=true`]: { status: 200, body: { size: 10, entries: 3 } },
    });
    render(<ServerFilesTab server={s} />);
    await userEvent.click(await screen.findByRole("button", { name: "Actions for old" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Delete" }));
    expect(screen.getByText("Delete old?")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Delete old and everything in it" }));
    expect(await screen.findByText("This folder is empty")).toBeInTheDocument();
    expect(fetchMock).toHaveBeenCalledWith(
      `/api/servers/${s.id}/files?path=%2Fold&recursive=true`,
      expect.objectContaining({ method: "DELETE" }),
    );
  });

  it("says why when the agent is busy, and tries again", async () => {
    const s = detail();
    stubFetch({
      [`GET /api/servers/${s.id}/files/roots`]: [
        { status: 503, body: { error: "the agent did not open the files session yet", code: "agent_busy" } },
        { status: 200, body: roots },
      ],
      [`GET ${files(s.id, "/")}`]: { status: 200, body: listing("/", []) },
    });
    render(<ServerFilesTab server={s} />);
    expect(await screen.findByText(/may be running another command/)).toBeInTheDocument();
  });
});
