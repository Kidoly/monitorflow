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
