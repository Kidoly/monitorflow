import { render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import type { PackageList, ServerDetail, ThirdPartyList } from "@/lib/api";
import { stubFetch } from "@/test/fetch";

import { PendingUpdates } from "./PendingUpdates";

vi.mock("next/navigation", () => import("@/test/navigation"));

const ID = "0b7c5d6e-1f2a-4b3c-8d4e-5f6a7b8c9d0e";
const OS = `GET /api/servers/${ID}/packages?limit=5000`;
const APPS = `GET /api/servers/${ID}/third-party?limit=5000`;

const linux = { id: ID, hostname: "web-1", os_family: "debian" } as ServerDetail;

const packages: PackageList = {
  reboot_required: false,
  reported_at: "2026-11-16T06:00:00Z",
  packages: [
    { name: "openssl", arch: "amd64", version: "3.0.14-1", upgradable_version: "3.0.15-1", title: null, classification: null, severity: null, size_bytes: null, reboot_required: false, held: false, excluded: false },
    { name: "bash", arch: "amd64", version: "5.2", upgradable_version: null, title: null, classification: null, severity: null, size_bytes: null, reboot_required: false, held: false, excluded: false },
  ],
  next_cursor: null,
};

const apps: ThirdPartyList = {
  reported: true,
  managers: [
    { manager: "flatpak", state: "available", version: "1.14.10", error: null, installed: 2, pending: 1 },
    { manager: "snap", state: "unusable", version: null, error: "snapd is not running", installed: 0, pending: 0 },
  ],
  packages: [
    { manager: "flatpak", id: "app/org.mozilla.firefox/x86_64/stable", name: "Firefox", version: "131.0", available_version: "132.0", scope: "machine", origin: "flathub", excluded: false },
    { manager: "flatpak", id: "app/org.gnome.Calculator/x86_64/stable", name: "Calculator", version: "46", available_version: null, scope: "machine", origin: "flathub", excluded: false },
  ],
  next_cursor: null,
};

describe("PendingUpdates", () => {
  it("groups pending updates by source, the OS first", async () => {
    stubFetch({ [OS]: { status: 200, body: packages }, [APPS]: { status: 200, body: apps } });
    render(<PendingUpdates server={linux} />);

    const os = await screen.findByRole("region", { name: "Operating system" });
    expect(os).toHaveTextContent("1 update");
    expect(within(os).getByRole("table")).toHaveTextContent("3.0.14-1 → 3.0.15-1");
    expect(within(os).queryByText("bash")).toBeNull();

    const flatpak = screen.getByRole("region", { name: "Flatpak" });
    expect(flatpak).toHaveTextContent("1 update");
    expect(within(flatpak).getByRole("table")).toHaveTextContent("Firefox");
    expect(within(flatpak).queryByText("Calculator")).toBeNull();

    const snap = screen.getByRole("region", { name: "Snap" });
    expect(snap).toHaveTextContent("Cannot list its apps snapd is not running");
    expect(screen.queryByRole("region", { name: "winget" })).toBeNull();
    const order = screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent?.split(" ")[0]);
    expect(order).toEqual(["Operating", "Flatpak", "Snap"]);
  });

  it("names an architecture only when it is not the usual one, and leaves out managers the server lacks", async () => {
    const pkg = (name: string, arch: string) => ({ ...packages.packages[0]!, name, arch });
    const mixed = { ...packages, packages: [pkg("openssl", "amd64"), pkg("curl", "amd64"), pkg("libc6", "i386"), pkg("tzdata", "all")] };
    const absent = { ...apps, managers: [{ ...apps.managers[0]!, state: "absent" as const, pending: 0 }, apps.managers[1]!], packages: [] };
    stubFetch({ [OS]: { status: 200, body: mixed }, [APPS]: { status: 200, body: absent } });
    render(<PendingUpdates server={linux} />);

    const rows = within(await screen.findByRole("region", { name: "Operating system" })).getAllByRole("row").slice(1);
    expect(rows.map((r) => within(r).getAllByRole("cell")[0]!.textContent).sort()).toEqual(["curl", "libc6i386", "openssl", "tzdata"]);
    expect(screen.queryByRole("region", { name: "Flatpak" })).toBeNull();
    expect(screen.getByRole("region", { name: "Snap" })).toBeInTheDocument();
  });

  it("says when the agent does not list apps yet", async () => {
    const windows = { ...linux, os_family: "windows" } as ServerDetail;
    stubFetch({
      [OS]: { status: 200, body: { ...packages, packages: [] } },
      [APPS]: { status: 200, body: { reported: false, managers: [], packages: [], next_cursor: null } },
    });
    render(<PendingUpdates server={windows} />);

    expect(await screen.findByRole("region", { name: "Operating system" })).toHaveTextContent("Up to date");
    expect(screen.getByRole("region", { name: "winget" })).toHaveTextContent("Not known yet");
    expect(screen.getByText("Third-party apps show once the agent is updated to list them.")).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Flatpak" })).toBeNull();
  });

  it("marks what exclusions and the host's holds leave alone, and counts only the rest", async () => {
    const pkg = packages.packages[0]!;
    const marked = {
      ...packages,
      packages: [
        pkg,
        { ...pkg, name: "linux-image-amd64", excluded: true },
        // Held by the host: apt offers no upgrade for it, it shows all the same.
        { ...pkg, name: "postgresql-16", version: "16.4-1", upgradable_version: null, held: true },
        { ...pkg, name: "bash", upgradable_version: null },
      ],
    };
    const firefox = { ...apps.packages[0]!, excluded: true };
    stubFetch({
      [OS]: { status: 200, body: marked },
      [APPS]: { status: 200, body: { ...apps, packages: [firefox, apps.packages[1]!] } },
    });
    render(<PendingUpdates server={linux} />);

    const os = await screen.findByRole("region", { name: "Operating system" });
    expect(within(os).getByRole("heading")).toHaveTextContent("1 update");
    const rows = within(os).getAllByRole("row").slice(1).map((r) => r.textContent);
    expect(rows.sort()).toEqual([
      "linux-image-amd64 Excluded3.0.14-1 → 3.0.15-1",
      "openssl3.0.14-1 → 3.0.15-1",
      "postgresql-16 Held on the server16.4-1",
    ]);
    const flatpak = screen.getByRole("region", { name: "Flatpak" });
    expect(within(flatpak).getByRole("heading")).toHaveTextContent("Up to date");
    expect(within(flatpak).getByRole("table")).toHaveTextContent("Firefox Excluded");
  });
});
