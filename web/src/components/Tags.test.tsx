import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { Tag } from "@/lib/api";
import { As, customerAdmin, me, single } from "@/test/admin";
import { stubFetch } from "@/test/fetch";

import { TagsPage, ownersOf, tagRequestOf } from "./Tags";
import { EMPTY_RULE, draftOfRule, rulesOf } from "./TagRules";

vi.mock("next/navigation", () => import("@/test/navigation"));

const ok = (body: unknown) => ({ status: 200, body });
const global = me({ role: "administrator", customer_id: null, site_id: null });
const customers = [
  { id: "c1", name: "Acme", site_count: 1 },
  { id: "c2", name: "Globex", site_count: 1 },
];

const tag = (overrides: Partial<Tag> = {}): Tag => ({
  id: "t1",
  customer_id: null,
  customer_name: null,
  name: "databases",
  color: "teal",
  description: "PostgreSQL and MariaDB",
  priority: 50,
  rules: [{ software: "postgresql*" }],
  server_count: 3,
  can_change: true,
  created_at: "2026-12-01T09:00:00Z",
  updated_at: "2026-12-01T09:00:00Z",
  ...overrides,
});

const bodyOf = (fetchMock: ReturnType<typeof stubFetch>, method: string) =>
  JSON.parse(String(fetchMock.mock.calls.find((c) => c[1]?.method === method)?.[1]?.body)) as Record<string, unknown>;

afterEach(() => {
  vi.unstubAllGlobals();
  setActiveLocale("en");
});

describe("tags", () => {
  const draft = {
    owner: "*",
    name: " databases ",
    color: "teal" as const,
    description: " ",
    priority: "70",
    rules: [{ ...EMPTY_RULE, software: " postgresql* " }, EMPTY_RULE],
  };

  it("turn the form into a request, keeping a tag's customer on a change, or say why not", () => {
    expect(tagRequestOf(draft, null)).toEqual({
      customer_id: null,
      name: "databases",
      color: "teal",
      description: "",
      priority: 70,
      rules: [{ software: "postgresql*" }],
    });
    expect(tagRequestOf({ ...draft, owner: "c1" }, null)).toMatchObject({
      customer_id: "c1",
    });
    expect(tagRequestOf(draft, tag())).toEqual({
      name: "databases",
      color: "teal",
      description: "",
      priority: 70,
      rules: [{ software: "postgresql*" }],
    });
    expect(tagRequestOf({ ...draft, name: " " }, null)).toBe("Give the tag a name.");
    expect(tagRequestOf({ ...draft, priority: "101" }, null)).toBe("The priority is a whole number from 0 to 100.");
    expect(tagRequestOf({ ...draft, priority: "1.5" }, null)).toBe("The priority is a whole number from 0 to 100.");
  });

  it("keep the fields a rule gives, and drop a rule left empty", () => {
    const rule = { system: "debian", site_id: "site-1", hostname: "db-*" };
    expect(rulesOf([draftOfRule(rule), EMPTY_RULE, { ...EMPTY_RULE, service: "  " }])).toEqual([rule]);
  });

  it("are made for every customer by global administrators only", () => {
    expect(ownersOf(global, customers).map((o) => o.name)).toEqual(["Every customer", "Acme", "Globex"]);
    expect(ownersOf(customerAdmin, customers).map((o) => o.id)).toEqual(["c1"]);
  });

  it("are made from Settings, without a customer to choose when there is one", async () => {
    const fetchMock = stubFetch({
      "GET /api/tags": [ok({ tags: [] }), ok({ tags: [tag()] })],
      "GET /api/customers": ok({ customers: customers.slice(0, 1) }),
      "GET /api/sites": ok({
        sites: [{ id: "site-1", name: "paris", customer_id: "c1", customer_name: "Acme", server_count: 2, relay_count: 0 }],
      }),
      "POST /api/tags/preview": ok({
        total: 2,
        servers: [
          { id: "s1", hostname: "db-1", site_id: "site-1", site_name: "paris" },
          { id: "s2", hostname: "db-2", site_id: "site-1", site_name: "paris" },
        ],
      }),
      "POST /api/tags": ok(tag()),
    });
    render(
      <As user={single(global)}>
        <TagsPage />
      </As>,
    );
    expect(await screen.findByText(/No tags yet/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "New tag…" }));
    const form = await screen.findByRole("form", { name: "New tag" });
    expect(within(form).queryByLabelText("Customer")).not.toBeInTheDocument();
    await userEvent.type(within(form).getByLabelText(/Name/), "databases");
    await userEvent.click(within(form).getByRole("button", { name: "Teal" }));
    expect(within(form).getByRole("button", { name: "Teal" })).toHaveAttribute("aria-pressed", "true");
    await userEvent.clear(within(form).getByLabelText(/Priority/));
    await userEvent.type(within(form).getByLabelText(/Priority/), "70");
    await userEvent.click(within(form).getByRole("button", { name: "Add a rule" }));
    const rule = within(form).getByRole("group", { name: "Rule 1" });
    await userEvent.type(within(rule).getByLabelText("Host name"), "db-*");
    await userEvent.selectOptions(within(rule).getByLabelText("Site"), "paris");
    await userEvent.click(within(form).getByRole("button", { name: "Show the servers it matches" }));
    expect(await within(form).findByRole("status")).toHaveTextContent("2 servers match now: db-1, db-2.");
    expect(bodyOf(fetchMock, "POST")).toEqual({ customer_id: null, rules: [{ site_id: "site-1", hostname: "db-*" }] });
    await userEvent.click(within(form).getByRole("button", { name: "Create tag" }));
    const create = fetchMock.mock.calls.find(([url, init]) => url === "/api/tags" && init?.method === "POST");
    expect(JSON.parse(String(create?.[1]?.body))).toEqual({
      customer_id: null,
      name: "databases",
      color: "teal",
      description: "",
      priority: 70,
      rules: [{ site_id: "site-1", hostname: "db-*" }],
    });
    expect(await screen.findByText("databases")).toBeInTheDocument();
    expect(screen.getByRole("cell", { name: "1 rule" })).toBeInTheDocument();
  });

  it("show their customer when there are several, and changes only for those who manage them", async () => {
    stubFetch({
      "GET /api/tags": ok({
        tags: [
          tag(),
          tag({
            id: "t2",
            name: "production",
            customer_id: "c2",
            customer_name: "Globex",
            rules: null,
            can_change: false,
          }),
        ],
      }),
    });
    render(
      <As user={global}>
        <TagsPage />
      </As>,
    );
    const table = await screen.findByRole("table", { name: "Tags" });
    expect(within(table).getByRole("cell", { name: "Every customer" })).toBeInTheDocument();
    expect(within(table).getByRole("cell", { name: "Globex" })).toBeInTheDocument();
    expect(within(table).getByRole("cell", { name: "Not shown" })).toBeInTheDocument();
    expect(within(table).getByRole("button", { name: "Actions on databases" })).toBeInTheDocument();
    expect(within(table).queryByRole("button", { name: "Actions on production" })).not.toBeInTheDocument();
  });

  it("are changed with their rules, keeping their customer", async () => {
    const fetchMock = stubFetch({
      "GET /api/tags": ok({ tags: [tag()] }),
      "GET /api/customers": ok({ customers }),
      "GET /api/sites": ok({ sites: [] }),
      "PUT /api/tags/t1": ok(tag()),
    });
    render(
      <As user={global}>
        <TagsPage />
      </As>,
    );
    await userEvent.click(await screen.findByRole("button", { name: "Actions on databases" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Change…" }));
    const form = await screen.findByRole("form", { name: "Change databases" });
    expect(within(form).queryByLabelText("Customer")).not.toBeInTheDocument();
    const rule = within(form).getByRole("group", { name: "Rule 1" });
    expect(within(rule).getByLabelText("Software")).toHaveValue("postgresql*");
    await userEvent.click(within(rule).getByRole("button", { name: "Remove rule 1" }));
    await userEvent.click(within(form).getByRole("button", { name: "Save" }));
    expect(bodyOf(fetchMock, "PUT")).toEqual({
      name: "databases",
      color: "teal",
      description: "PostgreSQL and MariaDB",
      priority: 50,
      rules: [],
    });
  });

  it("say what still uses a tag when its removal is refused", async () => {
    stubFetch({
      "GET /api/tags": ok({ tags: [tag()] }),
      "DELETE /api/tags/t1": {
        status: 409,
        body: {
          error: 'The tag is in use by campaign "Patch Tuesday": change or remove them first.',
        },
      },
    });
    render(
      <As user={single(global)}>
        <TagsPage />
      </As>,
    );
    await userEvent.click(await screen.findByRole("button", { name: "Actions on databases" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Remove…" }));
    const confirm = screen.getByRole("form", {
      name: "Remove the tag databases?",
    });
    expect(confirm).toHaveTextContent("It comes off its 3 servers");
    await userEvent.click(within(confirm).getByRole("button", { name: "Remove the tag" }));
    expect(await within(confirm).findByRole("alert")).toHaveTextContent('in use by campaign "Patch Tuesday"');
  });

  it("speak French", async () => {
    setActiveLocale("fr");
    stubFetch({ "GET /api/tags": ok({ tags: [tag({ rules: [] })] }) });
    render(
      <As user={single(global)}>
        <TagsPage />
      </As>,
    );
    expect(await screen.findByRole("heading", { name: "Étiquettes" })).toBeInTheDocument();
    expect(screen.getByRole("cell", { name: "À la main" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Nouvelle étiquette…" })).toBeInTheDocument();
  });
});
