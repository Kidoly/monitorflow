import { describe, expect, it } from "vitest";

import type { Server, ServerTag } from "@/lib/api";

import { addMatches, matchServers, serverChoices, serversMessage, serversProblem, tagsOf } from "./servers";

function server(id: string, hostname: string, siteId: string, customerId = "c1"): Server {
  return { id, hostname, site_id: siteId, site_name: siteId, customer_id: customerId, customer_name: customerId } as Server;
}

describe("panel servers", () => {
  it("needs one to 50 chosen servers, and nothing for the other kinds", () => {
    expect(serversProblem({ kind: "all" })).toBeNull();
    expect(serversProblem({ kind: "site", id: "x" })).toBeNull();
    expect(serversProblem({ kind: "list", ids: [] })).toBe("none");
    expect(serversProblem({ kind: "list", ids: ["a"] })).toBeNull();
    expect(serversProblem({ kind: "list", ids: Array.from({ length: 51 }, (_, i) => `s${i}`) })).toBe("tooMany");
  });

  it("adds the matches not chosen yet, in order, up to the limit", () => {
    const matches = [server("a", "web-01", "p"), server("b", "web-02", "p"), server("c", "web-03", "p")];
    expect(addMatches(["b"], matches)).toEqual({ ids: ["b", "a", "c"], leftOut: 0 });
    expect(addMatches(["x"], matches, 3)).toEqual({ ids: ["x", "a", "b"], leftOut: 1 });
    expect(addMatches(["x", "y", "z"], matches, 3)).toEqual({ ids: ["x", "y", "z"], leftOut: 3 });
  });

  it("finds servers by part of their name, ignoring case", () => {
    const fleet = [server("a", "WEB-01", "p"), server("b", "db-01", "p")];
    expect(matchServers(fleet, " web ").map((s) => s.id)).toEqual(["a"]);
    expect(matchServers(fleet, "")).toHaveLength(2);
  });

  it("offers a site or a customer only when there are several, and words the limit after them", () => {
    const one = [server("a", "web-01", "p")];
    const sites = [server("a", "web-01", "p"), server("b", "web-02", "l")];
    const customers = [server("a", "web-01", "p", "c1"), server("b", "web-02", "l", "c2")];
    expect(serverChoices(one, { kind: "all" }, true)).toEqual(["all", "list"]);
    expect(serverChoices(sites, { kind: "all" }, false)).toEqual(["all", "site", "list"]);
    expect(serverChoices(sites, { kind: "site", id: "p" }, false)).toEqual(["all", "list"]);
    expect(serverChoices(customers, { kind: "all" }, true)).toEqual(["all", "site", "customer", "list"]);
    expect(serverChoices(customers, { kind: "all" }, false)).toEqual(["all", "site", "list"]);

    expect(serversMessage("none", ["all", "list"])).toBe("Choose at least one server.");
    expect(serversMessage("tooMany", ["all", "list"])).toBe("Choose at most 50 servers.");
    expect(serversMessage("tooMany", ["all", "site", "list"])).toBe("Choose at most 50 servers, or a site.");
    expect(serversMessage("tooMany", ["all", "site", "customer", "list"])).toBe("Choose at most 50 servers, or a site or customer.");
  });

  it("offers a tag when its servers carry some, each tag once and by name", () => {
    const tag = (id: string, name: string): ServerTag => ({ id, name, color: "blue", by_hand: true, by_rule: false });
    const fleet = [
      { ...server("a", "web-01", "p"), tags: [tag("g2", "web"), tag("g1", "production")] },
      { ...server("b", "db-01", "p"), tags: [tag("g1", "production")] },
      server("c", "mail-01", "p"),
    ];
    expect(tagsOf(fleet).map((g) => g.name)).toEqual(["production", "web"]);
    expect(serverChoices(fleet, { kind: "all" }, false)).toEqual(["all", "tag", "list"]);
    expect(serverChoices([server("c", "mail-01", "p")], { kind: "all" }, false)).toEqual(["all", "list"]);
  });
});
