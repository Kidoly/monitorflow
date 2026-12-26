import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { ImportItem, ImportRun } from "@/lib/api";
import { As, me, oneSite, viewer } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { setUrl } from "@/test/navigation";

import { ImportPage } from "./ImportPage";

vi.mock("next/navigation", () => import("@/test/navigation"));

const admin = oneSite(
  me({ role: "administrator", customer_id: null, site_id: null }),
);

const SOURCES = {
  sources: [
    {
      id: "example",
      name: "Example tool",
      extensions: ["yaml"],
      many_files: true,
      max_bytes: 1000,
      connect: [
        {
          key: "url",
          secret: false,
          optional: false,
          placeholder: "https://monitoring.example.com",
        },
        { key: "token", secret: true, optional: false, placeholder: "" },
      ],
    },
  ],
};

const SITES = {
  sites: [
    { id: "site-1", name: "paris", customer_id: "c1", customer_name: "acme" },
  ],
};

const items: ImportItem[] = [
  {
    id: "server:web-01",
    kind: "server",
    list: "exact",
    origin: { kind: "host", name: "web-01" },
    hosts: ["web-01"],
    present: false,
    needs: [],
    create: {
      object: "server",
      peer_id: "web-01",
      hostname: "web-01",
      os_family: "debian",
      addresses: [],
    },
  },
  {
    id: "check:web-01:service_nginx",
    kind: "check",
    list: "exact",
    origin: { kind: "item", name: "nginx running" },
    hosts: ["web-01"],
    present: false,
    needs: ["server:web-01"],
    create: {
      object: "check",
      server: "web-01",
      kind: "systemd",
      name: "service_nginx",
      interval_ms: 60000,
      params: { units: "nginx" },
    },
  },
  {
    id: "check:web-01:http_shop",
    kind: "check",
    list: "approximated",
    note: {
      code: "web_password",
      args: { username: "monitor" },
      text: "english",
    },
    origin: { kind: "web_scenario", name: "Shop" },
    hosts: ["web-01"],
    present: false,
    needs: ["server:web-01"],
    create: {
      object: "check",
      server: "web-01",
      kind: "http",
      name: "http_shop",
      interval_ms: 60000,
      params: { url: "https://shop/" },
    },
  },
  {
    id: "other:item:traffic",
    kind: "other",
    list: "not_movable",
    note: { code: "network_traffic", text: "english" },
    origin: { kind: "item", name: "Bits received", detail: "net.if.in[eth0]" },
    hosts: ["web-01"],
    present: false,
    needs: [],
  },
];

function run(overrides: Partial<ImportRun> = {}): ImportRun {
  return {
    id: "r1",
    source: "example",
    source_name: "Example tool",
    site_id: "site-1",
    site_name: "paris",
    input: "export.yaml",
    state: "preview",
    created_at: "2026-11-17T09:00:00Z",
    created_by: "alice",
    expires_at: "2026-11-18T09:00:00Z",
    confirmed_at: null,
    undone_at: null,
    counts: {
      exact: 2,
      approximated: 1,
      not_movable: 1,
      present: 0,
      to_create: 3,
    },
    items,
    result: null,
    ...overrides,
  };
}

function renderPage(user = admin) {
  return render(
    <As user={user}>
      <ImportPage />
    </As>,
  );
}

describe("ImportPage", () => {
  beforeEach(() => {
    setActiveLocale("en");
    setUrl("/settings/import/");
  });

  it("is for administrators only", () => {
    stubFetch({});
    renderPage(viewer);
    expect(screen.getByText("Administrators only")).toBeInTheDocument();
  });

  it("connects with a token it does not keep, and opens the preview", async () => {
    const fetchMock = stubFetch({
      "GET /api/imports/sources": { status: 200, body: SOURCES },
      "GET /api/sites": { status: 200, body: SITES },
      "GET /api/imports": { status: 200, body: { imports: [] } },
      "POST /api/imports": { status: 201, body: run() },
    });
    renderPage();
    // The tool's tiles, then files or its API.
    expect(await screen.findByRole("radio", { name: "Example tool" })).toBeChecked();
    expect(screen.getByLabelText("Files")).toHaveAttribute("type", "file");
    expect(screen.getByRole("region", { name: "Which tool?" })).toHaveTextContent(/Servers in the site paris · times read in/);
    await userEvent.click(screen.getByRole("radio", { name: "API" }));
    const read = screen.getByRole("button", { name: "Read and preview" });
    expect(read).toBeDisabled();
    await userEvent.type(
      screen.getByLabelText("Address"),
      "https://monitoring.example.com",
    );
    await userEvent.type(screen.getByLabelText("API token"), "s3cret");
    expect(screen.getByLabelText("API token")).toHaveAttribute(
      "type",
      "password",
    );
    await userEvent.click(read);
    const post = fetchMock.mock.calls.find(
      ([, init]) => init?.method === "POST",
    );
    // One site: the server picks it.
    expect(JSON.parse(String(post?.[1]?.body))).toEqual({
      source: "example",
      connection: { url: "https://monitoring.example.com", token: "s3cret" },
      // Maintenance windows without a zone are read in the browser's.
      time_zone: Intl.DateTimeFormat().resolvedOptions().timeZone,
    });
    expect(
      await screen.findByText("Example tool: export.yaml"),
    ).toBeInTheDocument();
    // The answer is the preview: it is not asked for again.
    expect(fetchMock.mock.calls.some(([url]) => String(url).endsWith("/r1"))).toBe(false);
  });

  it("takes export files dropped on its zone, and changes the site's time zone on demand", async () => {
    const fetchMock = stubFetch({
      "GET /api/imports/sources": { status: 200, body: SOURCES },
      "GET /api/sites": { status: 200, body: SITES },
      "GET /api/imports": { status: 200, body: { imports: [] } },
      "POST /api/imports": { status: 400, body: { error: "nothing to read in export.yaml" } },
    });
    renderPage();
    const read = await screen.findByRole("button", { name: "Read and preview" });
    expect(read).toBeDisabled();
    const zone = screen.getByText("Drop your export files here").closest("label")!;
    expect(zone).toHaveTextContent("or click to choose them · .yaml · several at once");
    const file = new File(["hosts: []"], "export.yaml", { type: "text/yaml" });
    fireEvent.drop(zone, { dataTransfer: { files: [file] } });
    expect(await screen.findByRole("list", { name: "1 file chosen" })).toHaveTextContent("export.yaml");
    await userEvent.click(screen.getByRole("button", { name: "Change" }));
    await userEvent.selectOptions(screen.getByLabelText("Time zone of the source"), "UTC");
    expect(screen.getByRole("region", { name: "Which tool?" })).toHaveTextContent("times read in UTC");
    await userEvent.click(read);
    expect(await screen.findByRole("alert")).toHaveTextContent("nothing to read in export.yaml");
    const post = fetchMock.mock.calls.find(([, init]) => init?.method === "POST");
    expect(JSON.parse(String(post?.[1]?.body))).toEqual({
      source: "example",
      time_zone: "UTC",
      files: [{ name: "export.yaml", content: "hosts: []" }],
    });
  });

  it("refuses files past the tool's limit without sending them", async () => {
    const fetchMock = stubFetch({
      "GET /api/imports/sources": { status: 200, body: SOURCES },
      "GET /api/sites": { status: 200, body: SITES },
      "GET /api/imports": { status: 200, body: { imports: [] } },
    });
    renderPage();
    const read = await screen.findByRole("button", { name: "Read and preview" });
    const zone = screen.getByText("Drop your export files here").closest("label")!;
    const file = new File(["x".repeat(1001)], "export.yaml");
    fireEvent.drop(zone, { dataTransfer: { files: [file] } });
    await userEvent.click(read);
    expect(await screen.findByRole("alert")).toHaveTextContent("These files are too large");
    expect(fetchMock.mock.calls.some(([, init]) => init?.method === "POST")).toBe(false);
  });

  it("shows the three lists, leaves out what needs an unticked server, and confirms the rest", async () => {
    setUrl("/settings/import/?id=r1");
    const fetchMock = stubFetch({
      "GET /api/imports/r1": { status: 200, body: run() },
      "POST /api/imports/r1/confirm": {
        status: 200,
        body: run({
          state: "confirmed",
          expires_at: null,
          confirmed_at: "2026-11-17T09:05:00Z",
          result: {
            created: {},
            skipped: 3,
            present: 0,
            failed: [],
            removed: {},
            kept_servers: [],
          },
        }),
      },
    });
    renderPage();
    expect(
      await screen.findByRole("heading", { name: "Same in MonitorFlow" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("heading", { name: "Approximated" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("heading", { name: "Cannot be moved" }),
    ).toBeInTheDocument();
    expect(
      screen.getByText(
        "Passwords are not imported: set the password of monitor in the check after the import.",
      ),
    ).toBeInTheDocument();
    expect(
      screen.getByText(
        "MonitorFlow measures interface traffic but does not move thresholds on it: add one on the server's page.",
      ),
    ).toBeInTheDocument();
    expect(screen.getByText("net.if.in[eth0]")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Create 3 items" }),
    ).toBeEnabled();

    await userEvent.click(screen.getByRole("checkbox", { name: "web-01" }));
    const nginx = screen.getByRole("checkbox", { name: "Service nginx" });
    expect(nginx).toBeDisabled();
    expect(nginx).not.toBeChecked();
    expect(
      screen.getByRole("button", { name: "Create 0 items" }),
    ).toBeDisabled();

    await userEvent.click(screen.getByRole("checkbox", { name: "web-01" }));
    await userEvent.click(
      screen.getByRole("checkbox", { name: "Service nginx" }),
    );
    await userEvent.click(
      screen.getByRole("button", { name: "Create 2 items" }),
    );
    const post = fetchMock.mock.calls.find(
      ([, init]) => init?.method === "POST",
    );
    expect(JSON.parse(String(post?.[1]?.body))).toEqual({
      skip: ["check:web-01:service_nginx"],
    });
    expect(await screen.findByText("Imported")).toBeInTheDocument();
  });

  describe("with thousands of items", () => {
    const SERVERS = 1200;
    const many: ImportItem[] = [
      ...Array.from({ length: SERVERS }, (_, i) => ({
        ...items[0]!,
        id: `server:srv-${i}`,
        origin: { kind: "device", name: `srv-${i}` },
        hosts: [`srv-${i}`],
        create: { object: "server" as const, peer_id: `srv-${i}`, hostname: `srv-${i}`, os_family: "debian", addresses: [] },
      })),
      ...Array.from({ length: SERVERS }, (_, i) => ({
        ...items[1]!,
        id: `check:srv-${i}:service_nginx`,
        hosts: [`srv-${i}`],
        needs: [`server:srv-${i}`],
      })),
      items[3]!,
    ];
    const big = run({ items: many, counts: { exact: 2 * SERVERS, approximated: 0, not_movable: 1, present: 0, to_create: 2 * SERVERS } });
    const button = (name: string) => screen.getByRole("button", { name });

    async function open() {
      setUrl("/settings/import/?id=r1");
      const fetchMock = stubFetch({
        "GET /api/imports/r1": { status: 200, body: big },
        "POST /api/imports/r1/confirm": { status: 409, body: { error: "too old" } },
      });
      renderPage();
      await screen.findByRole("heading", { name: "Same in MonitorFlow" });
      return fetchMock;
    }

    it("shows the first lines of each group, and more on demand from the keyboard", async () => {
      await open();
      expect(screen.getAllByRole("listitem").length).toBeLessThan(120);
      expect(screen.getAllByText("50 of 1,200 shown")).toHaveLength(2);
      const [more] = screen.getAllByRole("button", { name: "Show 50 more" });
      more!.focus();
      await userEvent.keyboard("{Enter}");
      const added = screen.getByRole("checkbox", { name: "srv-50" }).closest("li");
      expect(added).toHaveFocus();
      expect(screen.getByText("100 of 1,200 shown")).toBeInTheDocument();
    });

    it("ticks a whole group and counts the lines not shown", async () => {
      const fetchMock = await open();
      expect(button("Create 2,400 items")).toBeEnabled();
      const servers = () => screen.getByRole("checkbox", { name: "Tick all 1,200, Servers" });
      const checks = () => screen.getByRole("checkbox", { name: "Tick all 1,200, Checks" });
      await userEvent.click(screen.getByRole("checkbox", { name: "srv-0" }));
      expect(button("Create 2,398 items")).toBeEnabled();
      expect(servers()).toBePartiallyChecked();
      expect(checks()).toBePartiallyChecked();
      // Mixed: ticks what was unticked, then unticks everything.
      await userEvent.click(servers());
      expect(button("Create 2,400 items")).toBeEnabled();
      await userEvent.click(servers());
      expect(button("Create 0 items")).toBeDisabled();
      expect(servers()).not.toBeChecked();
      // Every check needs its server: nothing here to tick.
      expect(checks()).toBeDisabled();
      await userEvent.click(servers());
      await userEvent.click(checks());
      await userEvent.click(button("Create 1,200 items"));
      const post = fetchMock.mock.calls.find(([, init]) => init?.method === "POST");
      const { skip } = JSON.parse(String(post?.[1]?.body)) as { skip: string[] };
      expect(skip).toHaveLength(SERVERS);
      expect(skip).toContain("check:srv-1199:service_nginx");
    });

    it("finds a line that is not shown, and ticks only what the search found", async () => {
      await open();
      const search = screen.getByRole("searchbox", { name: "Search these items" });
      await userEvent.type(search, "srv-119");
      // srv-119 and srv-1190 to srv-1199, each with its check.
      expect(await screen.findByText("22 items found")).toBeInTheDocument();
      await userEvent.click(screen.getByRole("checkbox", { name: "Tick the 11 found, Servers" }));
      expect(button("Create 2,378 items")).toBeEnabled();
      await userEvent.clear(search);
      await userEvent.type(search, "nothing like it");
      expect(await screen.findByText("No item matches this search.")).toBeInTheDocument();
      expect(button("Create 2,378 items")).toBeEnabled();
      await userEvent.clear(search);
      await userEvent.type(search, "eth0");
      expect(await screen.findByText("Bits received")).toBeVisible();
    });
  });

  it("says what a confirmation created, and undoes it", async () => {
    setUrl("/settings/import/?id=r1");
    const result = {
      created: { server: 1, check: 2 },
      skipped: 0,
      present: 1,
      failed: [],
      removed: {},
      kept_servers: [],
    };
    stubFetch({
      "GET /api/imports/r1": {
        status: 200,
        body: run({ state: "confirmed", expires_at: null, result }),
      },
      "POST /api/imports/r1/undo": {
        status: 200,
        body: run({
          state: "undone",
          expires_at: null,
          result: {
            ...result,
            removed: { check: 2 },
            kept_servers: ["web-01"],
          },
        }),
      },
    });
    renderPage();
    expect(
      await screen.findByText(/Created 1 server, 2 checks\./),
    ).toBeInTheDocument();
    expect(
      screen.getByText(/The server waits for its agent/),
    ).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "Undo this import…" }),
    );
    await userEvent.click(
      screen.getByRole("button", { name: "Undo the import" }),
    );
    expect(await screen.findByText(/Removed 2 checks\./)).toBeInTheDocument();
    expect(
      screen.getByText(/Kept, as their agent took them over: web-01\./),
    ).toBeInTheDocument();
  });

  it("speaks French", async () => {
    setActiveLocale("fr");
    setUrl("/settings/import/?id=r1");
    stubFetch({ "GET /api/imports/r1": { status: 200, body: run() } });
    renderPage();
    expect(
      await screen.findByRole("heading", { name: "Pareil dans MonitorFlow" }),
    ).toBeInTheDocument();
    const list = screen
      .getByRole("heading", { name: "Ne peut pas être repris" })
      .closest("section")!;
    expect(
      within(list).getByText(
        "MonitorFlow mesure le trafic des interfaces mais n’en reprend pas les seuils : ajoutez-en un sur la page du serveur.",
      ),
    ).toBeInTheDocument();
  });
});
