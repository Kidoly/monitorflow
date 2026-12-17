import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { PublicAddress, RetentionSettings, ServerSettings } from "@/lib/api";
import { As, customerAdmin, me } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { setUrl } from "@/test/navigation";

import { sentBody } from "./sentBodies";
import { SettingsPage, retentionDays } from "./SettingsPage";

vi.mock("next/navigation", () => import("@/test/navigation"));

const globalAdmin = me({ role: "administrator", customer_id: null, site_id: null });

function retention(overrides: Partial<RetentionSettings> = {}): RetentionSettings {
  return {
    metrics: { value: "90d", locked: false },
    logs: { value: "30d", locked: false },
    default_metrics: "90d",
    default_logs: "30d",
    max_days: 3650,
    updater_alive: true,
    applying: false,
    error: null,
    ...overrides,
  };
}

function settings(overrides: Partial<ServerSettings> = {}): ServerSettings {
  return {
    session_lifetime: { value: 43200, default: 43200, locked: false },
    session_idle_timeout: { value: 1800, default: 1800, locked: false },
    mirror_public_url: { value: "http://mf.example:7480", default: "http://mf.example:7480", locked: false },
    retention: retention(),
    ...overrides,
  };
}

const address: PublicAddress = {
  address: "mf.example",
  default: "mf.example",
  names: ["mf.example", "monitor.example.com"],
  certified: true,
  upstream_url: "https://mf.example:7443",
  enroll_url: "https://mf.example:7445",
};

const remote = {
  min_role: "administrator",
  record: true,
  idle_timeout_minutes: 15,
  retention_days: 90,
  desktop_clipboard: true,
  desktop_files: false,
};

function stub(view: ServerSettings, more: Parameters<typeof stubFetch>[0] = {}) {
  return stubFetch({
    "GET /api/settings/server": { status: 200, body: view },
    "GET /api/settings/public-address": { status: 200, body: address },
    "GET /api/settings/remote-access": { status: 200, body: remote },
    ...more,
  });
}

function open() {
  return render(
    <As user={globalAdmin}>
      <SettingsPage />
    </As>,
  );
}

async function type(field: HTMLElement, text: string) {
  await userEvent.clear(field);
  await userEvent.type(field, text);
}

describe("SettingsPage", () => {
  beforeEach(() => setUrl("/settings/general/"));
  afterEach(() => vi.unstubAllGlobals());

  it("is for global administrators", () => {
    render(
      <As user={customerAdmin}>
        <SettingsPage />
      </As>,
    );
    expect(screen.getByText("Settings need a global administrator")).toBeInTheDocument();
  });

  it("shows each setting on its row, and no save bar until something changes", async () => {
    stub(settings());
    open();
    expect(await screen.findByRole("spinbutton", { name: "Sign out after hours" })).toHaveValue(12);
    expect(screen.getByText("However active. Default 12 hours.")).toBeInTheDocument();
    expect(screen.getByRole("spinbutton", { name: "Sign out when idle for minutes" })).toHaveValue(30);
    expect(screen.getByRole("spinbutton", { name: "Metrics days" })).toHaveValue(90);
    expect(screen.getByRole("combobox", { name: "Server address" })).toHaveValue("mf.example");
    expect(screen.getByRole("heading", { name: "General" })).toBeInTheDocument();
    expect(screen.getByText("Applies without restarting the server.")).toBeInTheDocument();
    const packages = screen.getByRole("textbox", { name: "Package address" });
    expect(packages).toHaveValue("");
    expect(packages).toHaveAttribute("placeholder", "http://mf.example:7480");
    const headings = screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent);
    expect(headings).toEqual(["Addresses", "Sessions", "Data retention", "Remote terminals and desktops"]);
    expect(screen.queryByRole("button", { name: "Save" })).not.toBeInTheDocument();
  });

  it("speaks French", async () => {
    setActiveLocale("fr");
    stub(settings());
    open();
    expect(await screen.findByRole("spinbutton", { name: "Déconnecter après heures" })).toHaveValue(12);
    expect(screen.getByText("Même en activité. Par défaut 12 heures.")).toBeInTheDocument();
    expect(screen.getAllByText("Par défaut 90 jours.")).toHaveLength(1);
    expect(screen.getByRole("heading", { name: "Général" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Conservation des données" })).toBeInTheDocument();
    await type(screen.getByRole("spinbutton", { name: "Journaux jours" }), "45");
    expect(screen.getByText("1 changement non enregistré")).toBeInTheDocument();
  });

  it("saves sessions in seconds with one bar, keeping the package address", async () => {
    const fetchMock = stub(settings(), { "PUT /api/settings/server": { status: 200, body: settings() } });
    open();
    await type(await screen.findByRole("spinbutton", { name: "Sign out after hours" }), "8");
    await type(screen.getByRole("spinbutton", { name: "Sign out when idle for minutes" }), "20");
    expect(screen.getByText("2 unsaved changes")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Saved.")).toBeInTheDocument();
    expect(sentBody(fetchMock, "PUT /api/settings/server")).toEqual({
      session_lifetime: 28800,
      session_idle_timeout: 1200,
      mirror_public_url: "http://mf.example:7480",
    });
  });

  it("puts every change back on Cancel", async () => {
    stub(settings());
    open();
    const hours = await screen.findByRole("spinbutton", { name: "Sign out after hours" });
    await type(hours, "8");
    await userEvent.click(screen.getByRole("switch", { name: "Copy files" }));
    expect(screen.getByText("2 unsaved changes")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(hours).toHaveValue(12);
    expect(screen.getByRole("switch", { name: "Copy files" })).toHaveAttribute("aria-checked", "false");
    expect(screen.queryByText(/unsaved/)).not.toBeInTheDocument();
  });

  it("shows a locked value and why, and sends none for it", async () => {
    const view = settings({
      session_lifetime: { value: 3600, default: 43200, locked: true },
      mirror_public_url: { value: "http://config.example", default: null, locked: true },
    });
    const fetchMock = stub(view, { "PUT /api/settings/server": { status: 200, body: view } });
    open();
    const idle = await screen.findByRole("spinbutton", { name: "Sign out when idle for minutes" });
    expect(screen.getByText("SESSION_LIFETIME")).toBeInTheDocument();
    expect(screen.getByText("MIRROR_PUBLIC_URL")).toBeInTheDocument();
    expect(screen.getByText("1 hour")).toBeInTheDocument();
    expect(screen.queryByRole("spinbutton", { name: "Sign out after hours" })).not.toBeInTheDocument();
    await type(idle, "20");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await screen.findByText("Saved.");
    expect(sentBody(fetchMock, "PUT /api/settings/server")).toEqual({
      session_lifetime: null,
      session_idle_timeout: 1200,
      mirror_public_url: null,
    });
  });

  it("refuses a package address that cannot work, and sends none for an empty one", async () => {
    const fetchMock = stub(settings(), { "PUT /api/settings/server": { status: 200, body: settings() } });
    open();
    const url = await screen.findByRole("textbox", { name: "Package address" });
    await userEvent.type(url, "ftp://x");
    expect(screen.getByText("Type an http or https address.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
    await type(url, " ");
    expect(screen.getByRole("button", { name: "Save" })).toBeEnabled();
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await screen.findByText("Saved.");
    expect(sentBody(fetchMock, "PUT /api/settings/server")).toMatchObject({ mirror_public_url: null });
  });

  it("asks before retention gets shorter, and only sends what changed", async () => {
    const fetchMock = stub(settings(), {
      "PUT /api/settings/retention": { status: 202, body: settings() },
    });
    open();
    await type(await screen.findByRole("spinbutton", { name: "Metrics days" }), "60");
    await userEvent.click(screen.getByRole("button", { name: "Save…" }));
    expect(screen.getByText("Delete older data?")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Save and delete older data" }));
    await waitFor(() =>
      expect(sentBody(fetchMock, "PUT /api/settings/retention")).toEqual({ metrics_days: 60, logs_days: null }),
    );
  });

  it("saves a longer retention at once", async () => {
    const fetchMock = stub(settings(), {
      "PUT /api/settings/retention": { status: 202, body: settings() },
    });
    open();
    await type(await screen.findByRole("spinbutton", { name: "Logs days" }), "45");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(sentBody(fetchMock, "PUT /api/settings/retention")).toEqual({ metrics_days: null, logs_days: 45 }),
    );
  });

  it("says what keeps retention from changing", async () => {
    stub(
      settings({
        retention: retention({
          logs: { value: "1y", locked: true },
          updater_alive: false,
          error: "the stores did not start",
        }),
      }),
    );
    open();
    expect(await screen.findByText(/The updater is not running/)).toBeInTheDocument();
    expect(screen.getByText(/the stores did not start/)).toBeInTheDocument();
    expect(screen.getByText("LOGS_RETENTION")).toBeInTheDocument();
    expect(screen.getByText("1y")).toBeInTheDocument();
    const metrics = screen.getByRole("spinbutton", { name: "Metrics days" });
    expect(metrics).toBeEnabled();
    await type(metrics, "120");
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
  });

  it("shows a change being applied, and servers without an updater", async () => {
    stub(settings({ retention: retention({ applying: true }) }));
    const { unmount } = open();
    expect(await screen.findByText(/stores restart for a few seconds/)).toBeInTheDocument();
    expect(screen.getByRole("spinbutton", { name: "Metrics days" })).toBeDisabled();
    unmount();
    stub(settings({ retention: null }));
    open();
    expect(await screen.findByText(/no updater to apply it/)).toBeInTheDocument();
  });

  it("changes the address agents reach, to a name or one typed", async () => {
    const moved = { ...address, address: "monitor.example.com" };
    const fetchMock = stub(settings(), {
      "GET /api/settings/public-address": [
        { status: 200, body: address },
        { status: 200, body: moved },
      ],
      "PUT /api/settings/public-address": { status: 200, body: moved },
    });
    open();
    const select = await screen.findByRole("combobox", { name: "Server address" });
    expect(within(select).getByRole("option", { name: "mf.example (default)" })).toBeInTheDocument();
    await userEvent.selectOptions(select, "other");
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
    await userEvent.type(screen.getByRole("textbox", { name: "Other address" }), "192.0.2.10");
    await userEvent.selectOptions(select, "monitor.example.com");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await screen.findByText("Saved.");
    expect(sentBody(fetchMock, "PUT /api/settings/public-address")).toEqual({ address: "monitor.example.com" });
    expect(select).toHaveValue("monitor.example.com");
  });

  it("warns when the certificate does not name the address", async () => {
    stubFetch({
      "GET /api/settings/server": { status: 200, body: settings() },
      "GET /api/settings/public-address": { status: 200, body: { ...address, address: "192.0.2.10", certified: false } },
      "GET /api/settings/remote-access": { status: 200, body: remote },
    });
    open();
    expect(await screen.findByText("Agents will refuse to connect to 192.0.2.10:")).toBeInTheDocument();
  });

  it("says why a save failed, in the bar", async () => {
    stub(settings(), { "PUT /api/settings/server": { status: 500, body: { error: "disk full" } } });
    open();
    await type(await screen.findByRole("spinbutton", { name: "Sign out after hours" }), "8");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(/Could not save the sessions and the package address/);
    expect(screen.getByText("1 unsaved change")).toBeInTheDocument();
  });

  it("switches the clipboard and files of remote desktops", async () => {
    const fetchMock = stub(settings(), {
      "PUT /api/settings/remote-access": { status: 200, body: remote },
    });
    open();
    const section = await screen.findByRole("region", { name: "Remote terminals and desktops" });
    const clipboard = await within(section).findByRole("switch", { name: "Share the clipboard" });
    expect(clipboard).toHaveAttribute("aria-checked", "true");
    await userEvent.click(clipboard);
    await userEvent.click(within(section).getByRole("switch", { name: "Copy files" }));
    // The Files tab's largest transfer (ADR-0198), in MiB on screen: 1 GiB when the server sends none.
    const largest = within(section).getByRole("spinbutton", { name: "Largest file MiB" });
    expect(largest).toHaveValue(1024);
    await type(largest, "0");
    expect(within(section).getByRole("alert")).toHaveTextContent("The largest file transfer goes from 1 to 16384 MiB.");
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
    await type(largest, "512");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Saved.")).toBeInTheDocument();
    expect(sentBody(fetchMock, "PUT /api/settings/remote-access")).toEqual({
      ...remote,
      desktop_clipboard: false,
      desktop_files: true,
      files_max_bytes: 512 * 1024 * 1024,
    });
  });
});

describe("retentionDays", () => {
  it("reads days only", () => {
    expect(retentionDays("90d")).toBe(90);
    expect(retentionDays("1y")).toBeNull();
  });
});
