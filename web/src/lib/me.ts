import { createContext, useContext } from "react";

import { t } from "@/i18n";

import type { Me } from "./api";

/** The signed-in user, provided by `AuthGuard`; null outside it. */
export const MeContext = createContext<Me | null>(null);

export function useMe(): Me | null {
  return useContext(MeContext);
}

/** Reloads the signed-in user, after a change that alters `Me`; provided by `AuthGuard`. */
export const RefreshMeContext = createContext<() => void>(() => {});

export function useRefreshMe(): () => void {
  return useContext(RefreshMeContext);
}

/**
 * Whether `me` sees more than one customer, which alone shows customers on
 * screen: the picker, customer names and "customer" wording (ADR-0104).
 * Without it the one customer is implicit and its sites are worded plainly.
 * An older server, without the field, shows them as before.
 */
export function multiCustomer(me: Me | null): boolean {
  return me?.multi_customer ?? true;
}

export function useMultiCustomer(): boolean {
  return multiCustomer(useMe());
}

/**
 * Whether `me` sees more than one site. With a single site its name on
 * every row says nothing, so site columns and labels show only then. An
 * older server, without the field, shows them as before.
 */
export function multiSite(me: Me | null): boolean {
  return me?.multi_site ?? true;
}

export function useMultiSite(): boolean {
  return multiSite(useMe());
}

/**
 * Whether `me` has an administrator grant of any kind, which shows the
 * Settings item (ADR-0133). UX only: the API decides (ADR-0029).
 */
export function isAdministrator(me: Me | null): boolean {
  return me?.roles.some((grant) => grant.role === "administrator") ?? false;
}

/**
 * Whether `me` may enroll and revoke peers of `customerId`: an administrator
 * grant that is global or on that customer. Site grants are not enough.
 * Without `customerId`, on any customer.
 */
export function administersCustomer(me: Me | null, customerId?: string): boolean {
  return (
    me?.roles.some(
      (grant) =>
        grant.role === "administrator" &&
        grant.site_id === null &&
        (!grant.customer_id || customerId === undefined || grant.customer_id === customerId),
    ) ?? false
  );
}

/**
 * Whether `me` administers the site `siteId` of `customerId`: an administrator
 * grant on it, its customer or everything. UX only: the API decides.
 */
export function administersSite(me: Me | null, customerId: string, siteId: string): boolean {
  return (
    me?.roles.some(
      (grant) =>
        grant.role === "administrator" &&
        (grant.site_id ? grant.site_id === siteId : !grant.customer_id || grant.customer_id === customerId),
    ) ?? false
  );
}

/**
 * Whether `me` approves on the site `siteId` of `customerId`: an approver or administrator grant
 * on it, its customer or everything. UX only: the API decides.
 */
export function approvesSite(me: Me | null, customerId: string | undefined, siteId: string): boolean {
  return (
    me?.roles.some(
      (grant) =>
        (grant.role === "approver" || grant.role === "administrator") &&
        (grant.site_id ? grant.site_id === siteId : !grant.customer_id || !customerId || grant.customer_id === customerId),
    ) ?? false
  );
}

/**
 * Whether `me` is a global administrator, which mirrors need as they are
 * shared by every customer (ADR-0030). UX only.
 */
export function administersEverything(me: Me | null): boolean {
  return (
    me?.roles.some((grant) => grant.role === "administrator" && grant.customer_id === null && grant.site_id === null) ??
    false
  );
}

/**
 * Whether `me` has a role on a whole customer or on everything, which
 * campaigns need, as they span sites (ADR-0033). UX only.
 */
export function readsCustomers(me: Me | null): boolean {
  return me?.roles.some((grant) => grant.site_id === null) ?? false;
}

/**
 * Whether `me` may change all of `customerId`: an operator role or above on
 * the whole customer or on everything. UX only.
 */
export function modifiesCustomer(me: Me | null, customerId: string): boolean {
  return (
    me?.roles.some(
      (grant) => grant.role !== "viewer" && grant.site_id === null && (!grant.customer_id || grant.customer_id === customerId),
    ) ?? false
  );
}

/**
 * Whether `me` may change the monitoring settings of the site `siteId` of
 * `customerId`: an operator role or above on it, its customer or
 * everything. UX only: the API decides.
 */
export function modifiesSite(me: Me | null, customerId: string, siteId: string): boolean {
  return (
    me?.roles.some(
      (grant) =>
        grant.role !== "viewer" &&
        (grant.site_id ? grant.site_id === siteId : !grant.customer_id || grant.customer_id === customerId),
    ) ?? false
  );
}

/** The names of `me`'s roles, each once, like "administrator, viewer". */
export function roleNames(me: Me): string {
  return (
    [...new Set(me.roles.map((grant) => grant.role))].map((role) => t(`common.role.${role}`)).join(", ") ||
    t("common.role.none")
  );
}
