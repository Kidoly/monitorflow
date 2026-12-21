import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { Me } from "@/lib/api";
import { As, customerAdmin, me, relay, viewer } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { setUrl } from "@/test/navigation";

import { SettingsIndex } from "./SettingsIndex";
import { SettingsStatusProvider } from "./SettingsStatus";

vi.mock("next/navigation", () => import("@/test/navigation"));

const global = me({ role: "administrator", customer_id: null, site_id: null });

function open(user: Me, routes: Parameters<typeof stubFetch>[0] = {}) {
  const fetchMock = stubFetch(routes);
  render(
    <As user={user}>
      <SettingsStatusProvider me={user}>
        <SettingsIndex />
      </SettingsStatusProvider>
    </As>,
  );
  return fetchMock;
}

/** The names of the rows, in the order they read: the left column, then the right one. */
const rowNames = () => screen.queryAllByRole("listitem").map((item) => item.querySelector("a > span > span")?.textContent);
const row = (name: RegExp) => screen.getAllByRole("listitem").find((item) => name.test(item.textContent ?? ""))!;

const upToDate = {
  status: 200,
  body: { running_version: "0.15.0", update: null, requested: false, available: null },
};

describe("SettingsIndex", () => {
  beforeEach(() => setUrl("/settings/"));

  it("lists every page in groups on two columns, as rows linking to them", () => {
    open(global);
    expect(screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent)).toEqual([
      "Fleet",
      "Alerting",
      "AI & extensions",
      "Access & security",
      "System",
      "My account",
    ]);
    const left = screen.getByRole("region", { name: "Fleet" }).parentElement!;
    expect(within(left).getAllByRole("heading", { level: 2 }).map((h) => h.textContent)).toEqual(["Fleet", "Alerting", "AI & extensions"]);
    const access = screen.getByRole("region", { name: "Access & security" });
    expect(within(access).getByRole("link", { name: /Certificate authority/ })).toHaveAttribute(
      "href",
      expect.stringMatching(/^\/settings\/certificate-authority\/?$/),
    );
    const fleet = screen.getByRole("region", { name: "Fleet" });
    expect(within(fleet).getByRole("link", { name: /Add servers/ })).toHaveAttribute("href", expect.stringMatching(/^\/settings\/add-servers\/?$/));
    expect(within(screen.getByRole("region", { name: "System" })).getByRole("link", { name: /General/ })).toHaveAttribute(
      "href",
      expect.stringMatching(/^\/settings\/general\/?$/),
    );
  });

  it("filters as one types, and says when nothing matches", async () => {
    const user = userEvent.setup();
    open(global);
    const search = screen.getByRole("searchbox", { name: "Search settings" });
    expect(search).toHaveAttribute("placeholder", "Search: LDAP, backup, token…");
    await user.type(search, "backup");
    expect(rowNames()).toEqual(["Backups"]);
    await user.clear(search);
    await user.type(search, "ldap");
    expect(rowNames()).toEqual(["Sign-in"]);
    await user.clear(search);
    await user.type(search, "webhooks");
    expect(rowNames()).toEqual(["Notifications"]);
    await user.type(search, " zebra");
    expect(screen.getByText("No settings match “webhooks zebra”.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear search" }));
    expect(rowNames()).toHaveLength(19);
  });

  it("goes to the search with /, and clears it with Escape", async () => {
    const user = userEvent.setup();
    open(global);
    const search = screen.getByRole("searchbox", { name: "Search settings" });
    expect(search).toHaveAttribute("aria-keyshortcuts", "/");
    await user.keyboard("/");
    expect(search).toHaveFocus();
    // Typed in the field, / is a character like any other.
    await user.keyboard("relay/");
    expect(search).toHaveValue("relay/");
    await user.keyboard("{Escape}");
    expect(search).toHaveValue("");
  });

  it("shows where each page stands at the right, in words, what needs someone marked", async () => {
    open(global, {
      "GET /api/relays": { status: 200, body: { relays: [relay(), relay({ status: "offline" })], next_cursor: null } },
      "GET /api/settings/ai": { status: 200, body: { enabled: true, model: "model-x" } },
    });
    await vi.waitFor(() => expect(row(/^Relays/)).toHaveTextContent(/connected/));
    expect(row(/^Relays/)).toHaveTextContent("Warning, 1 of 2 connected");
    expect(row(/^AI/)).toHaveTextContent(/On›$/);
    // Pages whose data could not be read show nothing.
    expect(row(/^Backups/)).toHaveTextContent(/^BackupsSchedule and restore›$/);
  });

  it("says first what needs someone, with what to do and the way there", async () => {
    open(global, {
      "GET /api/notifications/channels": { status: 200, body: { channels: [] } },
      "GET /api/relays": { status: 200, body: { relays: [relay({ status: "offline" })], next_cursor: null } },
    });
    const banner = await screen.findByRole("region", { name: "Nobody is told about critical incidents" });
    expect(banner).toHaveTextContent("No notification channel. Add an email, Slack, Teams or a webhook.");
    expect(banner).toHaveTextContent("1 other setting needs attention, marked below.");
    expect(within(banner).getByRole("link", { name: "Add a channel" })).toHaveAttribute(
      "href",
      expect.stringMatching(/^\/settings\/notifications\/?$/),
    );
    expect(row(/^Notifications/)).toHaveTextContent("Critical, No channel");
  });

  it("sums up the server in four tiles leading to their pages", async () => {
    open(global, {
      "GET /api/server-update": upToDate,
      "GET /api/settings/ai": { status: 200, body: { enabled: true, model: "model-x" } },
    });
    const tiles = screen.getByRole("region", { name: "System status" });
    expect(within(tiles).getAllByRole("link").map((link) => link.getAttribute("href"))).toEqual([
      expect.stringMatching(/^\/settings\/server-update\/?$/),
      expect.stringMatching(/^\/settings\/backups\/?$/),
      expect.stringMatching(/^\/settings\/certificate-authority\/?$/),
      expect.stringMatching(/^\/settings\/ai\/?$/),
    ]);
    const version = within(tiles).getByRole("link", { name: /Server version/ });
    await vi.waitFor(() => expect(version).toHaveTextContent("Server version0.15.0 · up to date"));
    expect(within(tiles).getByRole("link", { name: /^AI/ })).toHaveTextContent("model-x");
    // What could not be read says so.
    expect(within(tiles).getByRole("link", { name: /Backups/ })).toHaveTextContent("Unknown");
  });

  it("leaves the banner and tiles out while searching", async () => {
    const user = userEvent.setup();
    open(global, { "GET /api/notifications/channels": { status: 200, body: { channels: [] } } });
    await screen.findByRole("region", { name: "Nobody is told about critical incidents" });
    await user.type(screen.getByRole("searchbox", { name: "Search settings" }), "token");
    expect(screen.queryByRole("region", { name: "Nobody is told about critical incidents" })).not.toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "System status" })).not.toBeInTheDocument();
    expect(rowNames()).toEqual(["Add servers"]);
  });

  it("shows customer administrators their pages only, without the server's tiles", () => {
    open(customerAdmin);
    expect(rowNames()).toEqual([
      "Sites",
      "Tags",
      "Add servers",
      "Relays",
      "Move from another tool",
      "Notifications",
      "SNMP lookups and MIBs",
      "Integrations",
      "Users and roles",
      "API keys",
      "Preferences",
    ]);
    expect(screen.queryByRole("region", { name: "System status" })).not.toBeInTheDocument();
  });

  it("gives other roles their own preferences only", () => {
    open(viewer);
    expect(rowNames()).toEqual(["Preferences"]);
    expect(screen.getByRole("region", { name: "My account" })).toHaveTextContent("Language, theme, sidebar and password");
    expect(screen.getByRole("link", { name: /Preferences/ })).toHaveAttribute(
      "href",
      expect.stringMatching(/^\/settings\/preferences\/?$/),
    );
  });

  it("speaks French, and searches the French words", async () => {
    setActiveLocale("fr");
    const user = userEvent.setup();
    open(global, { "GET /api/notifications/channels": { status: 200, body: { channels: [] } } });
    expect(screen.getByRole("heading", { level: 1, name: "Paramètres" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Accès et sécurité" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "État du système" })).toHaveTextContent("Version du serveur");
    const banner = await screen.findByRole("region", { name: "Personne n’est prévenu des incidents critiques" });
    expect(within(banner).getByRole("link", { name: "Ajouter un canal" })).toBeInTheDocument();
    const search = screen.getByRole("searchbox", { name: "Rechercher dans les paramètres" });
    expect(search.getAttribute("placeholder")).toMatch(/^Rechercher\s: LDAP, sauvegarde, jeton…$/);
    await user.type(search, "sauvegarde");
    expect(rowNames()).toEqual(["Sauvegardes"]);
  });
});
