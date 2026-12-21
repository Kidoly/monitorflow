import { describe, expect, it } from "vitest";

import { t } from "@/i18n";
import { customerAdmin, me, single, viewer } from "@/test/admin";

import { currentSettingsEntry, filterSettings, insideSettings, visibleSettings } from "./catalogue";

const global = me({ role: "administrator", customer_id: null, site_id: null });
const ids = (groups: ReturnType<typeof visibleSettings>) => groups.flatMap((g) => g.entries.map((e) => e.id));

describe("settings catalogue", () => {
  it("shows global administrators every page, the left column first, their own preferences last", () => {
    const groups = visibleSettings(global);
    expect(groups.map((g) => [t(g.heading), g.column])).toEqual([
      ["Fleet", 1],
      ["Alerting", 1],
      ["AI & extensions", 1],
      ["Access & security", 2],
      ["System", 2],
      ["My account", 2],
    ]);
    expect(ids(groups)).toHaveLength(19);
    expect(ids(groups).slice(0, 5)).toEqual(["sites", "tags", "add-servers", "relays", "import"]);
    expect(ids(groups).at(-1)).toBe("preferences");
  });

  it("keeps global pages from customer administrators, and gives other roles their preferences only", () => {
    const visible = ids(visibleSettings(customerAdmin));
    expect(visible).toEqual([
      "sites",
      "tags",
      "add-servers",
      "relays",
      "import",
      "notifications",
      "snmp",
      "integrations",
      "users",
      "api-keys",
      "preferences",
    ]);
    expect(ids(visibleSettings(viewer))).toEqual(["preferences"]);
  });

  it("filters by name, description and keywords, every word, ignoring case", () => {
    const groups = visibleSettings(global);
    expect(ids(filterSettings(groups, "back", global))).toEqual(["backups"]);
    expect(ids(filterSettings(groups, "mib", global))).toEqual(["snmp"]);
    expect(ids(filterSettings(groups, "policies", global))).toEqual(["tags"]);
    expect(ids(filterSettings(groups, "SLACK", global))).toEqual(["notifications"]);
    expect(ids(filterSettings(groups, "install command", global))).toEqual(["add-servers"]);
    expect(ids(filterSettings(groups, "  ", global))).toHaveLength(19);
    expect(ids(filterSettings(groups, "dark theme", global))).toEqual(["preferences"]);
    expect(filterSettings(groups, "nothing like this", global)).toEqual([]);
  });

  it("keeps a whole group when its heading matches", () => {
    expect(ids(filterSettings(visibleSettings(global), "access", global))).toEqual([
      "users",
      "sign-in",
      "api-keys",
      "certificate-authority",
    ]);
  });

  it("words the sites line for one customer or several", () => {
    const sites = (user: typeof global) => visibleSettings(user)[0]!.entries[0]!.description!(user);
    expect(sites(global)).toMatch(/Customers/);
    expect(sites(single(global))).not.toMatch(/ustomer/);
  });

  it("finds the page a path is on, and tells settings pages from the list", () => {
    expect(currentSettingsEntry("/settings/relays/view/")?.id).toBe("relays");
    expect(currentSettingsEntry("/settings/api-keys/docs/")?.id).toBe("api-keys");
    expect(currentSettingsEntry("/incidents/")).toBeUndefined();
    expect(insideSettings("/settings/backups/")).toBe(true);
    expect(insideSettings("/settings/")).toBe(false);
    expect(insideSettings("/settings")).toBe(false);
    expect(insideSettings("/")).toBe(false);
  });
});
