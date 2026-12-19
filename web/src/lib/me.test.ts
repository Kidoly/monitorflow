import { describe, expect, it } from "vitest";

import type { Me, RoleGrant } from "./api";
import { administersCustomer, approvesSite, isAdministrator, modifiesSite, multiSite, readsCustomers } from "./me";

const me = (...roles: RoleGrant[]): Me => ({ id: "u1", username: "alice", roles });

describe("multiSite", () => {
  it("names sites only to someone who sees several, and when the server does not say", () => {
    expect(multiSite({ ...me(), multi_site: false })).toBe(false);
    expect(multiSite({ ...me(), multi_site: true })).toBe(true);
    expect(multiSite(me())).toBe(true);
    expect(multiSite(null)).toBe(true);
  });
});

describe("administration rights", () => {
  it("shows the section for any administrator grant", () => {
    expect(isAdministrator(null)).toBe(false);
    expect(isAdministrator(me({ role: "operator", site_id: null }))).toBe(false);
    expect(isAdministrator(me({ role: "administrator", site_id: "s1" }))).toBe(true);
  });

  it("needs a global or customer grant to administer a customer", () => {
    const site = me({ role: "administrator", customer_id: null, site_id: "s1" });
    expect(administersCustomer(site, "c1")).toBe(false);
    expect(administersCustomer(site)).toBe(false);
    const customer = me({ role: "administrator", customer_id: "c1", site_id: null });
    expect(administersCustomer(customer, "c1")).toBe(true);
    expect(administersCustomer(customer, "c2")).toBe(false);
    expect(administersCustomer(customer)).toBe(true);
    const global = me({ role: "administrator", customer_id: null, site_id: null });
    expect(administersCustomer(global, "c2")).toBe(true);
    expect(administersCustomer(me({ role: "operator", site_id: null }), "c1")).toBe(false);
  });

  it("needs a customer-wide role to read campaigns", () => {
    expect(readsCustomers(null)).toBe(false);
    expect(readsCustomers(me({ role: "administrator", site_id: "s1" }))).toBe(false);
    expect(readsCustomers(me({ role: "viewer", customer_id: "c1", site_id: null }))).toBe(true);
  });

  it("needs an operator role or above covering the site to change its settings", () => {
    expect(modifiesSite(null, "c1", "s1")).toBe(false);
    expect(modifiesSite(me({ role: "viewer", site_id: null }), "c1", "s1")).toBe(false);
    expect(modifiesSite(me({ role: "operator", site_id: null }), "c1", "s1")).toBe(true);
    expect(modifiesSite(me({ role: "operator", customer_id: "c1", site_id: null }), "c1", "s1")).toBe(true);
    expect(modifiesSite(me({ role: "approver", customer_id: "c2", site_id: null }), "c1", "s1")).toBe(false);
    expect(modifiesSite(me({ role: "administrator", site_id: "s1" }), "c1", "s1")).toBe(true);
    expect(modifiesSite(me({ role: "operator", site_id: "s2" }), "c1", "s1")).toBe(false);
  });

  it("needs an approver role or above covering the site to message the AI", () => {
    expect(approvesSite(null, "c1", "s1")).toBe(false);
    expect(approvesSite(me({ role: "operator", site_id: null }), "c1", "s1")).toBe(false);
    expect(approvesSite(me({ role: "approver", site_id: "s1" }), "c1", "s1")).toBe(true);
    expect(approvesSite(me({ role: "approver", site_id: "s2" }), "c1", "s1")).toBe(false);
    expect(approvesSite(me({ role: "approver", customer_id: "c2", site_id: null }), "c1", "s1")).toBe(false);
    expect(approvesSite(me({ role: "administrator", customer_id: "c1", site_id: null }), "c1", "s1")).toBe(true);
    // An older server says no customer: a customer grant may cover it, and the API decides.
    expect(approvesSite(me({ role: "approver", customer_id: "c2", site_id: null }), undefined, "s1")).toBe(true);
  });
});
