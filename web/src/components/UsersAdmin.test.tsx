import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { UserAccount } from "@/lib/api";
import { As, me, single, viewer } from "@/test/admin";
import { stubFetch } from "@/test/fetch";

import { sentBody } from "./sentBodies";
import { UsersAdminPage, describeGrant } from "./UsersAdmin";

const names = {
  customers: [{ id: "c1", name: "Acme Hosting", site_count: 2 }],
  sites: [
    { id: "s2", name: "lyon-office", server_count: 0, relay_count: 0, customer_id: "c1", customer_name: "Acme", agent_auto_update: null, agent_auto_update_effective: true },
  ],
};

const root = me({ role: "administrator", customer_id: null, site_id: null });

const account = (overrides: Partial<UserAccount>): UserAccount => ({
  id: "u1",
  username: "alice",
  state: "active",
  created_at: "2026-10-28T10:00:00Z",
  roles: [{ role: "administrator", customer_id: null, site_id: null }],
  link_expires_at: null,
  ...overrides,
});

const bob = account({
  id: "u2",
  username: "bob",
  state: "invited",
  roles: [{ role: "viewer", customer_id: null, site_id: "s2" }],
  link_expires_at: "2026-11-04T10:00:00Z",
});

const NAMES = {
  "GET /api/customers": { status: 200, body: { customers: names.customers } },
  "GET /api/sites": { status: 200, body: { sites: names.sites } },
};

function renderAsRoot() {
  render(
    <As user={root}>
      <UsersAdminPage />
    </As>,
  );
}

/** The rows of the users list, once loaded. */
async function rows(name = "Users") {
  return within(await screen.findByRole("list", { name })).getAllByRole("listitem");
}

/** Opens the `⋯` menu of `username`'s row. */
async function openMenu(user: ReturnType<typeof userEvent.setup>, username: string, label = `Actions for ${username}`) {
  await user.click(screen.getByRole("button", { name: label }));
  return screen.getByRole("menu", { name: label });
}

describe("UsersAdminPage", () => {
  it("invites a user and shows the link to copy", async () => {
    const fetchMock = stubFetch({
      ...NAMES,
      "GET /api/users": { status: 200, body: { users: [account({})] } },
      "POST /api/users": { status: 201, body: { user: bob, link: { token: "ab".repeat(32), expires_at: bob.link_expires_at } } },
    });
    const user = userEvent.setup();
    renderAsRoot();
    await rows();
    // One way to add someone: the primary button of the title line, opening the form on its own.
    expect(screen.queryByRole("form")).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "+ Invite" }));
    const form = screen.getByRole("form", { name: "Invite someone" });
    expect(screen.queryByRole("list", { name: "Users" })).not.toBeInTheDocument();
    await user.type(within(form).getByLabelText("Username"), "bob");
    await user.click(within(form).getByRole("radio", { name: "Operator" }));
    expect(form).toHaveTextContent("Also changes alerts and checks, and runs updates.");
    await user.selectOptions(within(form).getByLabelText("On"), "Site lyon-office");
    await user.click(within(form).getByRole("button", { name: "Create invitation link" }));

    const link = await screen.findByLabelText("Invitation link for bob");
    expect(link).toHaveValue(`${window.location.origin}/welcome/#${"ab".repeat(32)}`);
    expect(screen.getByRole("button", { name: "Copy link" })).toBeInTheDocument();
    expect(sentBody(fetchMock, "POST /api/users")).toEqual({ username: "bob", role: "operator", site_id: "s2" });
    await user.click(screen.getByRole("button", { name: "Done" }));
    expect(await rows()).toHaveLength(1);
  });

  it("lists users with their roles, and acts on them", async () => {
    const fetchMock = stubFetch({
      ...NAMES,
      "GET /api/users": { status: 200, body: { users: [account({}), bob] } },
      "DELETE /api/users/u2/roles": { status: 200, body: { ...bob, roles: [] } },
      "PUT /api/users/u2/disabled": { status: 200, body: { ...bob, state: "disabled" } },
      "POST /api/users/u2/link": { status: 201, body: { token: "cd".repeat(32), expires_at: bob.link_expires_at } },
    });
    const user = userEvent.setup();
    renderAsRoot();
    const [mine, theirs] = await rows();
    expect(mine).toHaveTextContent(/alice.*You.*Signed in now.*Administrator · everything/);
    expect(theirs).toHaveTextContent(/bob.*Invited.*Has not opened the invitation yet/);
    expect(await within(theirs!).findByText("Viewer · Acme › lyon-office")).toBeInTheDocument();

    // No way to lock yourself out from your own row.
    const own = await openMenu(user, "alice");
    expect(within(own).getAllByRole("menuitem").map((item) => item.textContent)).toEqual([
      "Add role",
      "Remove the role administrator · everything",
    ]);
    await user.keyboard("{Escape}");

    await user.click(within(await openMenu(user, "bob")).getByRole("menuitem", { name: "Remove the role viewer · Acme › lyon-office" }));
    await vi.waitFor(() =>
      expect(sentBody(fetchMock, "DELETE /api/users/u2/roles")).toEqual({ role: "viewer", site_id: "s2" }),
    );
    await user.click(within(await openMenu(user, "bob")).getByRole("menuitem", { name: "Disable" }));
    await vi.waitFor(() => expect(sentBody(fetchMock, "PUT /api/users/u2/disabled")).toEqual({ disabled: true }));
    await user.click(within(await openMenu(user, "bob")).getByRole("menuitem", { name: "New invitation link" }));
    expect(await screen.findByLabelText("Invitation link for bob")).toHaveValue(
      `${window.location.origin}/welcome/#${"cd".repeat(32)}`,
    );
  });

  it("adds a role in a form of its own", async () => {
    const fetchMock = stubFetch({
      ...NAMES,
      "GET /api/users": { status: 200, body: { users: [account({}), bob] } },
      "POST /api/users/u2/roles": { status: 200, body: bob },
    });
    const user = userEvent.setup();
    renderAsRoot();
    await rows();
    await user.click(within(await openMenu(user, "bob")).getByRole("menuitem", { name: "Add role" }));
    const form = screen.getByRole("form", { name: "Add a role to bob" });
    await user.click(within(form).getByRole("radio", { name: "Approver" }));
    await user.click(within(form).getByRole("button", { name: "Add" }));
    await vi.waitFor(() => expect(sentBody(fetchMock, "POST /api/users/u2/roles")).toEqual({ role: "approver" }));
    expect(await rows()).toHaveLength(2);
  });

  it("removes a user once confirmed", async () => {
    const fetchMock = stubFetch({
      ...NAMES,
      "GET /api/users": { status: 200, body: { users: [account({}), bob] } },
      "DELETE /api/users/u2": { status: 204 },
    });
    const user = userEvent.setup();
    renderAsRoot();
    await rows();
    await user.click(within(await openMenu(user, "bob")).getByRole("menuitem", { name: "Remove" }));
    await user.click(within(screen.getByRole("form", { name: "Remove bob?" })).getByRole("button", { name: "Remove user" }));
    await vi.waitFor(() => expect(fetchMock.mock.calls.some(([url, init]) => String(url).endsWith("/api/users/u2") && init?.method === "DELETE")).toBe(true));
  });

  it("shows a provider's account with its groups giving the roles (ADR-0145)", async () => {
    const carol = account({
      id: "u3",
      username: "carol",
      roles: [{ role: "operator", customer_id: null, site_id: null }],
      provider: { id: "p1", name: "Keycloak", kind: "oidc" },
    });
    stubFetch({ ...NAMES, "GET /api/users": { status: 200, body: { users: [account({}), carol] } } });
    const user = userEvent.setup();
    renderAsRoot();
    const [, theirs] = await rows();
    expect(theirs).toHaveTextContent(/carol.*Roles managed by the groups of Keycloak.*Operator · everything/);
    const menu = await openMenu(user, "carol");
    expect(within(menu).getAllByRole("menuitem").map((item) => item.textContent)).toEqual(["Disable", "Remove"]);
  });

  it("explains why a change was refused", async () => {
    stubFetch({
      ...NAMES,
      "GET /api/users": { status: 200, body: { users: [account({}), account({ id: "u3", username: "carol" })] } },
      "DELETE /api/users/u3/roles": {
        status: 409,
        body: { error: "this would leave no active administrator of everything; make another user one first" },
      },
    });
    const user = userEvent.setup();
    renderAsRoot();
    await rows();
    await user.click(within(await openMenu(user, "carol")).getByRole("menuitem", { name: "Remove the role administrator · everything" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(/^This would leave no active administrator/);
  });

  it("shows other administrators their own account only", async () => {
    stubFetch(NAMES);
    const bobAdmin = me(
      { role: "administrator", customer_id: "c1", site_id: null },
      { role: "viewer", customer_id: null, site_id: "s2" },
    );
    render(
      <As user={bobAdmin}>
        <UsersAdminPage />
      </As>,
    );
    const [row] = await rows();
    expect(row).toHaveTextContent(/alice.*You.*Signed in now/);
    expect(await within(row!).findByText("Administrator · Acme Hosting")).toBeInTheDocument();
    expect(within(row!).getByText("Viewer · Acme › lyon-office")).toBeInTheDocument();
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
    expect(screen.getByText(/Only an administrator of everything invites users/)).toBeInTheDocument();
  });

  it("is only shown to administrators", () => {
    const fetchMock = stubFetch({});
    render(
      <As user={viewer}>
        <UsersAdminPage />
      </As>,
    );
    expect(screen.getByText(/needs an administrator role/)).toBeInTheDocument();
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("offers everything and sites, never customers, to a single company (ADR-0104)", async () => {
    stubFetch({
      ...NAMES,
      "GET /api/users": {
        status: 200,
        body: { users: [account({}), account({ id: "u3", username: "carol", roles: [{ role: "operator", customer_id: "c1", site_id: null }] }), bob] },
      },
    });
    const user = userEvent.setup();
    render(
      <As user={single(root)}>
        <UsersAdminPage />
      </As>,
    );
    expect(await screen.findByText("A role applies to everything or to one site")).toBeInTheDocument();
    expect(await screen.findByText("Operator · all sites")).toBeInTheDocument();
    expect(screen.getByText("Viewer · lyon-office")).toBeInTheDocument();
    expect(document.body).not.toHaveTextContent(/customer|Acme/i);
    // A few sites: the scope is a segmented control.
    await user.click(screen.getByRole("button", { name: "+ Invite" }));
    const on = within(screen.getByRole("form", { name: "Invite someone" })).getByRole("radiogroup", { name: "On" });
    expect(within(on).getAllByRole("radio").map((o) => o.textContent)).toEqual(["Everything", "lyon-office"]);
  });

  it("describes grants before the names arrive", () => {
    expect(describeGrant({ role: "viewer", customer_id: null, site_id: null }, undefined)).toBe("viewer · everything");
    expect(describeGrant({ role: "operator", customer_id: "c9", site_id: null }, names)).toBe("operator · a customer");
    expect(describeGrant({ role: "operator", customer_id: "c9", site_id: null }, names, false)).toBe("operator · all sites");
    expect(describeGrant({ role: "viewer", customer_id: null, site_id: "s2" }, names, false)).toBe("viewer · lyon-office");
  });

  it("speaks French", async () => {
    setActiveLocale("fr");
    stubFetch({ ...NAMES, "GET /api/users": { status: 200, body: { users: [account({}), bob] } } });
    const user = userEvent.setup();
    renderAsRoot();
    const [mine] = await rows("Utilisateurs");
    expect(mine).toHaveTextContent(/alice.*Vous.*Administrateur · tout/);
    expect(screen.getByRole("heading", { level: 1, name: "Utilisateurs" })).toBeInTheDocument();
    const menu = await openMenu(user, "bob", "Actions pour bob");
    expect(within(menu).getByRole("menuitem", { name: "Désactiver" })).toBeInTheDocument();
    await user.keyboard("{Escape}");
    await user.click(screen.getByRole("button", { name: "+ Inviter" }));
    expect(screen.getByRole("form", { name: "Inviter quelqu’un" })).toBeInTheDocument();
    expect(describeGrant({ role: "operator", customer_id: "c9", site_id: null }, names, false)).toBe("opérateur · tous les sites");
  });
});
