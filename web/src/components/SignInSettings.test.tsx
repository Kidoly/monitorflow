import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { IdentityProvider, IdentityProviderList, Site } from "@/lib/api";
import { As, customerAdmin, me, oneSite, single } from "@/test/admin";
import { stubFetch } from "@/test/fetch";

import { sentBody } from "./sentBodies";
import { SignInSettingsPage } from "./SignInSettings";

vi.mock("next/navigation", () => import("@/test/navigation"));

const globalAdmin = single(me({ role: "administrator", customer_id: null, site_id: null }));
const LIST = "GET /api/identity-providers";

const keycloak: IdentityProvider = {
  id: "p1",
  kind: "oidc",
  name: "Keycloak",
  enabled: false,
  has_secret: true,
  settings: {
    kind: "oidc",
    issuer: "https://id.example.com/realms/acme",
    client_id: "monitorflow",
    scopes: "openid profile email groups",
    groups_claim: "groups",
    ca_pem: null,
  },
  mappings: [{ group: "mf-admins", role: "administrator", customer_id: null, site_id: null }],
  accounts: 2,
  created_at: "2026-11-17T08:00:00Z",
  updated_at: "2026-11-17T08:00:00Z",
};

const directory: IdentityProvider = {
  ...keycloak,
  id: "p2",
  kind: "ldap",
  name: "Directory",
  settings: {
    kind: "ldap",
    url: "ldaps://ldap.example.com",
    starttls: false,
    ca_pem: null,
    bind_dn: "cn=monitorflow,dc=example,dc=com",
    user_base_dn: "ou=people,dc=example,dc=com",
    group_base_dn: null,
    nested_groups: true,
    user_filter: "(uid={username})",
    group_filter: "(member={dn})",
    group_name_attribute: "cn",
  },
};

const site = (id: string, name: string): Site => ({
  id,
  name,
  server_count: 0,
  relay_count: 0,
  customer_id: "c1",
  customer_name: "Acme",
  agent_auto_update: null,
  agent_auto_update_effective: true,
});

/** One customer, two sites. */
const PLACES = {
  "GET /api/customers": { status: 200, body: { customers: [{ id: "c1", name: "Acme", site_count: 2 }] } },
  "GET /api/sites": { status: 200, body: { sites: [site("s1", "paris"), site("s2", "lyon-office")] } },
};

function list(providers: IdentityProvider[]): { status: number; body: IdentityProviderList } {
  return {
    status: 200,
    body: { providers, redirect_uri: "https://mf.example/api/auth/oidc/callback", local_administrators: 1 },
  };
}

const page = (user = globalAdmin) =>
  render(
    <As user={user}>
      <SignInSettingsPage />
    </As>,
  );

describe("SignInSettingsPage", () => {
  beforeEach(() => vi.unstubAllGlobals());

  it("is for global administrators only", () => {
    page(customerAdmin);
    expect(screen.getByText("Sign-in settings need an administrator of everything.")).toBeInTheDocument();
  });

  it("says how people sign in today and that a local administrator stays", async () => {
    stubFetch({ [LIST]: list([]) });
    page();
    expect(await screen.findByText(/People sign in with a password kept by MonitorFlow/)).toBeInTheDocument();
    expect(screen.getByText(/1 local administrator keeps a password/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Add OpenID Connect provider" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Add LDAP directory" })).toBeInTheDocument();
  });

  it("turns a provider on only once its test passed", async () => {
    const fetchMock = stubFetch({
      [LIST]: list([]),
      "POST /api/identity-providers/test": {
        status: 200,
        body: { ok: true, error: null, oidc: { issuer: "https://id.example.com/realms/acme", keys: 2, client_checked: true }, ldap: null, roles: [] },
      },
      "POST /api/identity-providers": { status: 201, body: { ...keycloak, enabled: true } },
    });
    const user = userEvent.setup();
    page();
    await user.click(await screen.findByRole("button", { name: "Add OpenID Connect provider" }));
    const form = screen.getByRole("form", { name: "New OpenID Connect provider" });
    await user.type(within(form).getByLabelText(/^Name/), "Keycloak");
    await user.type(within(form).getByLabelText(/^Issuer address/), "https://id.example.com/realms/acme");
    await user.type(within(form).getByLabelText(/^Client ID/), "monitorflow");
    await user.type(within(form).getByLabelText(/^Client secret/), "s3cret");
    expect(within(form).getByText("https://mf.example/api/auth/oidc/callback")).toBeInTheDocument();
    const turnOn = within(form).getByRole("button", { name: "Save and turn on" });
    expect(turnOn).toBeDisabled();
    await user.click(within(form).getByRole("button", { name: "Test connection" }));
    expect(await within(form).findByText("https://id.example.com/realms/acme answered with 2 signing keys.")).toBeInTheDocument();
    expect(turnOn).toBeEnabled();
    await user.click(turnOn);
    await vi.waitFor(() => expect(sentBody(fetchMock, "POST /api/identity-providers")).toMatchObject({
      name: "Keycloak",
      enabled: true,
      secret: "s3cret",
      settings: { kind: "oidc", issuer: "https://id.example.com/realms/acme", client_id: "monitorflow" },
    }));
  });

  it("shows why a test failed", async () => {
    stubFetch({
      [LIST]: list([keycloak]),
      "POST /api/identity-providers/test": {
        status: 200,
        body: { ok: false, error: "The provider refused the client ID or the client secret.", oidc: null, ldap: null, roles: [] },
      },
    });
    const user = userEvent.setup();
    page();
    await user.click(await screen.findByRole("button", { name: "Edit" }));
    await user.click(screen.getByRole("button", { name: "Test connection" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("The provider refused the client ID or the client secret.");
    expect(screen.getByRole("button", { name: "Save and turn on" })).toBeDisabled();
  });

  it("maps groups to roles without places for a single company with one site", async () => {
    const fetchMock = stubFetch({
      [LIST]: list([keycloak]),
      "PUT /api/identity-providers/p1/groups": {
        status: 200,
        body: { mappings: [...keycloak.mappings, { group: "helpdesk", role: "viewer", customer_id: null, site_id: null }] },
      },
    });
    const user = userEvent.setup();
    page(oneSite(globalAdmin));
    await user.click(await screen.findByRole("button", { name: "Edit" }));
    const groups = screen.getByRole("form", { name: "Groups and roles" });
    expect(within(groups).queryByLabelText("Where")).not.toBeInTheDocument();
    // Nothing to pick from: the places are not even loaded.
    expect(fetchMock.mock.calls.map(([input]) => String(input))).not.toContain("/api/sites");
    await user.click(within(groups).getByRole("button", { name: "Add a group" }));
    const fields = within(groups).getAllByLabelText("Group");
    await user.type(fields[1]!, "helpdesk");
    await user.click(within(groups).getByRole("button", { name: "Save groups" }));
    await vi.waitFor(() =>
      expect(sentBody(fetchMock, "PUT /api/identity-providers/p1/groups")).toEqual({
        mappings: [
          { group: "mf-admins", role: "administrator", customer_id: null, site_id: null },
          { group: "helpdesk", role: "viewer", customer_id: null, site_id: null },
        ],
      }),
    );
  });

  it("limits a group to one site of a single company", async () => {
    const fetchMock = stubFetch({
      ...PLACES,
      [LIST]: list([keycloak]),
      "PUT /api/identity-providers/p1/groups": {
        status: 200,
        body: { mappings: [{ group: "mf-admins", role: "administrator", customer_id: null, site_id: "s2" }] },
      },
    });
    const user = userEvent.setup();
    page(single({ ...globalAdmin, multi_site: true }));
    await user.click(await screen.findByRole("button", { name: "Edit" }));
    const groups = screen.getByRole("form", { name: "Groups and roles" });
    const where = within(groups).getByLabelText("Where");
    await within(where).findByRole("option", { name: "Site lyon-office" });
    // The company's sites alone: no customer to pick.
    expect(within(where).getAllByRole("option").map((o) => o.textContent)).toEqual([
      "Everything",
      "Site paris",
      "Site lyon-office",
    ]);
    expect(within(where).queryByRole("group")).not.toBeInTheDocument();
    await user.selectOptions(where, "Site lyon-office");
    await user.click(within(groups).getByRole("button", { name: "Save groups" }));
    await vi.waitFor(() =>
      expect(sentBody(fetchMock, "PUT /api/identity-providers/p1/groups")).toEqual({
        mappings: [{ group: "mf-admins", role: "administrator", customer_id: null, site_id: "s2" }],
      }),
    );
    expect(where).toHaveValue("s:s2");
  });

  it("offers customers and their sites among several customers", async () => {
    stubFetch({ ...PLACES, [LIST]: list([keycloak]) });
    const user = userEvent.setup();
    page({ ...globalAdmin, multi_customer: true, multi_site: true });
    await user.click(await screen.findByRole("button", { name: "Edit" }));
    const where = within(screen.getByRole("form", { name: "Groups and roles" })).getByLabelText("Where");
    const acme = await within(where).findByRole("group", { name: "Acme" });
    expect(within(acme).getAllByRole("option").map((o) => o.textContent)).toEqual([
      "All of Acme",
      "Site paris",
      "Site lyon-office",
    ]);
  });

  it("names the site of the roles a directory test finds", async () => {
    stubFetch({
      ...PLACES,
      [LIST]: list([directory]),
      "POST /api/identity-providers/test": {
        status: 200,
        body: {
          ok: true,
          error: null,
          oidc: null,
          ldap: { active_directory: false, dn: "uid=alice,ou=people,dc=example,dc=com", groups: ["lyon-ops"] },
          roles: [{ role: "operator", customer_id: null, site_id: "s2" }],
        },
      },
    });
    const user = userEvent.setup();
    page(single({ ...globalAdmin, multi_site: true }));
    await user.click(await screen.findByRole("button", { name: "Edit" }));
    await within(screen.getByRole("form", { name: "Groups and roles" })).findByRole("option", { name: "Site lyon-office" });
    await user.click(screen.getByRole("button", { name: "Test connection" }));
    expect(await screen.findByText("They would sign in as operator · lyon-office.")).toBeInTheDocument();
  });

  it("forgets the test person's password once a directory is saved", async () => {
    const fetchMock = stubFetch({ [LIST]: list([directory]), "PUT /api/identity-providers/p2": { status: 200, body: directory } });
    const user = userEvent.setup();
    page();
    await user.click(await screen.findByRole("button", { name: "Edit" }));
    const person = within(screen.getByRole("group", { name: "Try a person (optional)" }));
    await user.type(person.getByLabelText("Username"), "alice");
    await user.type(person.getByLabelText("Password"), "her-password");
    await user.click(screen.getByRole("button", { name: "Save" }));
    await vi.waitFor(() => expect(sentBody(fetchMock, "PUT /api/identity-providers/p2")).toMatchObject({ name: "Directory" }));
    await vi.waitFor(() => expect(person.getByLabelText("Password")).toHaveValue(""));
    expect(person.getByLabelText("Username")).toHaveValue("alice");
    // The form and the groups editor below it are one each, not drawn twice.
    expect(screen.getAllByRole("group", { name: "Try a person (optional)" })).toHaveLength(1);
  });

  it("sets the encryption from a directory's address and never offers plain LDAP", async () => {
    stubFetch({ [LIST]: list([]) });
    const user = userEvent.setup();
    page();
    await user.click(await screen.findByRole("button", { name: "Add LDAP directory" }));
    const form = screen.getByRole("form", { name: "New LDAP directory" });
    await user.type(within(form).getByLabelText(/^Directory address/), "ldap://ldap.example.com");
    expect(within(form).getByRole("radio", { name: "StartTLS (port 389)" })).toBeChecked();
    await user.click(within(form).getByRole("radio", { name: "LDAPS (port 636)" }));
    expect(within(form).getByLabelText(/^Directory address/)).toHaveValue("ldaps://ldap.example.com");
    expect(within(form).getAllByRole("radio", { name: /port/ })).toHaveLength(2);
  });
});
