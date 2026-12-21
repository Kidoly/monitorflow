import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { RegistryKey, ServerDetail } from "@/lib/api";
import { server } from "@/test/campaigns";
import { stubFetch } from "@/test/fetch";

import { ServerRegistryTab } from "./ServerRegistryTab";

vi.mock("next/navigation", () => import("@/test/navigation"));

function detail(): ServerDetail {
  return {
    ...server({ os_family: "windows", command_kinds: { remote_registry: "accepted" } }),
    certificate: null,
    remote_terminal: {
      can_open: true,
      can_review: true,
      recorded: true,
      idle_timeout_minutes: 15,
      desktop_clipboard: true,
      desktop_files: false,
    },
  };
}

const ROOTS: RegistryKey = {
  path: "",
  parent: null,
  subkeys: [
    { name: "HKLM", path: "HKLM", protected: true },
    { name: "HKU", path: "HKU", protected: true },
  ],
  values: [],
  truncated: false,
  account: "NT SERVICE\\MonitorFlowAgent",
  can_change: true,
  protected: true,
};

const example = (extra: Partial<RegistryKey> = {}): RegistryKey => ({
  path: "HKLM\\SOFTWARE\\Example",
  parent: "HKLM\\SOFTWARE",
  subkeys: [{ name: "Settings", path: "HKLM\\SOFTWARE\\Example\\Settings", protected: false }],
  values: [
    { name: "", type: "REG_SZ", data: "Example", size: 16, cut: false },
    { name: "Level", type: "REG_DWORD", data: "3", size: 4, cut: false },
    { name: "Blob", type: "REG_BINARY", data: "01 0a", size: 100_000, cut: true },
  ],
  truncated: false,
  account: "NT SERVICE\\MonitorFlowAgent",
  can_change: true,
  protected: false,
  ...extra,
});

const url = (s: ServerDetail, key: string) => `GET /api/servers/${s.id}/registry?key=${encodeURIComponent(key)}`;

beforeEach(() => {
  setActiveLocale("en");
  vi.unstubAllGlobals();
});

describe("ServerRegistryTab", () => {
  it("opens the roots, then a key typed, with its keys and values", async () => {
    const s = detail();
    stubFetch({
      [url(s, "")]: { status: 200, body: ROOTS },
      [url(s, "HKLM\\SOFTWARE\\Example")]: { status: 200, body: example() },
    });
    render(<ServerRegistryTab server={s} />);
    expect(await screen.findByText(/seen as NT SERVICE\\MonitorFlowAgent/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "HKLM" })).toBeInTheDocument();
    // Nothing to change at the roots.
    expect(screen.queryByRole("button", { name: "New value…" })).not.toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "Type a path" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Key path" }), "HKLM\\SOFTWARE\\Example{Enter}");
    const values = await screen.findByRole("table", { name: "Values of HKLM\\SOFTWARE\\Example" });
    expect(within(values).getByText("(Default)")).toBeInTheDocument();
    expect(within(values).getByText("REG_DWORD")).toBeInTheDocument();
    expect(within(values).getByText(/Only the start of its 100,000 bytes/)).toBeInTheDocument();
    const keys = screen.getByRole("table", { name: "Keys of HKLM\\SOFTWARE\\Example" });
    expect(within(keys).getByRole("button", { name: "Settings" })).toBeInTheDocument();
    // The path's parts open their key.
    expect(screen.getByRole("navigation", { name: "Key" })).toHaveTextContent("Registry›HKLM\\SOFTWARE\\Example");
  });

  it("goes up to the parent key, and back to the roots from the path", async () => {
    const s = detail();
    stubFetch({
      [url(s, "")]: { status: 200, body: ROOTS },
      [url(s, "HKLM\\SOFTWARE\\Example")]: { status: 200, body: example() },
      [url(s, "HKLM\\SOFTWARE")]: { status: 200, body: example({ path: "HKLM\\SOFTWARE", parent: "HKLM", subkeys: [], values: [] }) },
    });
    render(<ServerRegistryTab server={s} />);
    await userEvent.click(await screen.findByRole("button", { name: "Type a path" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Key path" }), "HKLM\\SOFTWARE\\Example{Enter}");
    await screen.findByRole("table", { name: "Values of HKLM\\SOFTWARE\\Example" });
    await userEvent.click(screen.getByRole("button", { name: "Up" }));
    expect(await screen.findByText("This key holds no key and no value")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Registry" }));
    expect(await screen.findByRole("table", { name: "Keys of Registry" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Up" })).toBeDisabled();
  });

  it("sets a value through its form, checked before it is sent", async () => {
    const s = detail();
    const fetchMock = stubFetch({
      [url(s, "")]: { status: 200, body: ROOTS },
      [url(s, "HKLM\\SOFTWARE\\Example")]: { status: 200, body: example() },
      [`PUT /api/servers/${s.id}/registry/values`]: {
        status: 200,
        body: { message: "Set Level in HKLM\\SOFTWARE\\Example", before: { type: "REG_DWORD", data: "3" }, after: { type: "REG_DWORD", data: "4" }, deleted: 0 },
      },
    });
    render(<ServerRegistryTab server={s} />);
    await userEvent.click(await screen.findByRole("button", { name: "Type a path" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Key path" }), "HKLM\\SOFTWARE\\Example{Enter}");
    await userEvent.click(await screen.findByRole("button", { name: "Actions for the value Level" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Change…" }));
    const data = screen.getByRole("textbox", { name: "Data" });
    await userEvent.clear(data);
    await userEvent.type(data, "lots");
    expect(screen.getByText(/Type a number from 0 to 4294967295/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
    await userEvent.clear(data);
    await userEvent.type(data, "4");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Set Level in HKLM\\SOFTWARE\\Example")).toBeInTheDocument();
    const put = fetchMock.mock.calls.find(([, init]) => init?.method === "PUT")!;
    expect(JSON.parse(String(put[1]!.body))).toEqual({ key: "HKLM\\SOFTWARE\\Example", name: "Level", type: "REG_DWORD", data: "4" });
  });

  it("deletes a key with everything in it after naming it", async () => {
    const s = detail();
    const fetchMock = stubFetch({
      [url(s, "")]: { status: 200, body: ROOTS },
      [url(s, "HKLM\\SOFTWARE\\Example")]: { status: 200, body: example() },
      [`DELETE /api/servers/${s.id}/registry/keys?key=${encodeURIComponent("HKLM\\SOFTWARE\\Example\\Settings")}&recursive=true`]: {
        status: 200,
        body: { message: "Deleted HKLM\\SOFTWARE\\Example\\Settings", before: null, after: null, deleted: 0 },
      },
    });
    render(<ServerRegistryTab server={s} />);
    await userEvent.click(await screen.findByRole("button", { name: "Type a path" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Key path" }), "HKLM\\SOFTWARE\\Example{Enter}");
    await userEvent.click(await screen.findByRole("button", { name: "Actions for the key Settings" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Delete key…" }));
    expect(screen.getByText("Delete Settings and everything in it?")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Delete Settings and everything in it" }));
    expect(await screen.findByText("Deleted HKLM\\SOFTWARE\\Example\\Settings")).toBeInTheDocument();
    expect(fetchMock.mock.calls.some(([u, init]) => init?.method === "DELETE" && String(u).includes("recursive=true"))).toBe(true);
  });

  it("offers no change in a protected key, nor where the server does not allow it", async () => {
    const s = detail();
    stubFetch({
      [url(s, "")]: { status: 200, body: { ...ROOTS, can_change: false } },
      [url(s, "HKLM\\SOFTWARE\\Example")]: { status: 200, body: example({ protected: true }) },
    });
    render(<ServerRegistryTab server={s} />);
    expect(await screen.findByText(/remote-access registry change/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Type a path" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Key path" }), "HKLM\\SOFTWARE\\Example{Enter}");
    expect(await screen.findByText(/it is never changed from here/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "New value…" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Actions for the value Level" })).not.toBeInTheDocument();
  });

  it("says why a key cannot be read", async () => {
    const s = detail();
    stubFetch({
      [url(s, "")]: { status: 200, body: ROOTS },
      [url(s, "HKLM\\SAM")]: {
        status: 409,
        body: { error: "HKLM\\SAM holds the machine's password hashes and secrets: the Registry tab never reads it", code: "protected" },
      },
    });
    render(<ServerRegistryTab server={s} />);
    await userEvent.click(await screen.findByRole("button", { name: "Type a path" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Key path" }), "HKLM\\SAM{Enter}");
    expect(await screen.findByText(/the Registry tab never reads it/)).toBeInTheDocument();
  });
});
