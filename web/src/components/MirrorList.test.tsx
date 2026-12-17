import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { As, customerAdmin, me } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { MIRROR_ID, mirror } from "@/test/mirrors";
import { setUrl } from "@/test/navigation";

import { MirrorListPage } from "./MirrorList";

vi.mock("next/navigation", () => import("@/test/navigation"));

const globalAdmin = me({ role: "administrator", customer_id: null, site_id: null });
const ROCKY = "9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d";

function mirrors() {
  return [
    mirror(),
    mirror({
      id: ROCKY,
      name: "rocky-9",
      family: "dnf",
      upstream_url: "https://dl.rockylinux.org/pub/rocky/9/BaseOS/x86_64/os/",
      distribution: "",
      components: [],
      architectures: ["x86_64"],
      last_run: { ...mirror().last_run!, id: "r2", state: "failed", error: "reposync exited with 1" },
    }),
  ];
}

describe("MirrorListPage", () => {
  beforeEach(() => setUrl("/admin/mirrors/"));

  it("speaks French when that is the language", async () => {
    setActiveLocale("fr");
    stubFetch({ "GET /api/mirrors": { status: 200, body: { mirrors: mirrors(), keep_snapshots: 7 } } });
    render(
      <As user={globalAdmin}>
        <MirrorListPage />
      </As>,
    );
    const table = await screen.findByRole("table", { name: "debian-bookworm" });
    expect(within(table).getByRole("columnheader", { name: /Prochaine synchro/ })).toBeInTheDocument();
    expect(within(table).getByRole("columnheader", { name: /Dépôt/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Ajouter un miroir" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Tout synchroniser" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Résumé" })).toHaveTextContent("1 miroir en échec");
    // Retention is told on each mirror's page, not repeated under the list.
    expect(screen.queryByText(/Chaque miroir garde/)).not.toBeInTheDocument();
    expect(screen.queryByText(/Ouvrez un miroir/)).not.toBeInTheDocument();
  });

  it("lists distributions problems first, each repository with its last run and served snapshot", async () => {
    stubFetch({ "GET /api/mirrors": { status: 200, body: { mirrors: mirrors(), keep_snapshots: 7 } } });
    render(
      <As user={globalAdmin}>
        <MirrorListPage />
      </As>,
    );
    await screen.findByRole("table", { name: "rocky-9" });
    const tables = screen.getAllByRole("table");
    expect(tables.map((table) => table.getAttribute("aria-label"))).toEqual(["rocky-9", "debian-bookworm"]);
    const rocky = screen.getByRole("region", { name: "rocky-9" });
    expect(rocky).toHaveTextContent("dnf · x86_64 · 1 repository");
    const [rockyRow] = within(tables[0]!).getAllByRole("row").slice(1);
    expect(rockyRow).toHaveTextContent("dl.rockylinux.org/pub/rocky/9/BaseOS/x86_64/os");
    expect(within(rockyRow!).getByText("Failed")).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "debian-bookworm" })).toHaveTextContent("apt · amd64 arm64 · main contrib · 1 repository");
    const [debianRow] = within(tables[1]!).getAllByRole("row").slice(1);
    expect(debianRow).toHaveTextContent("deb.debian.org/debian · bookworm");
    expect(debianRow).toHaveTextContent("20261022T143000Z");
    expect(within(debianRow!).getByRole("link", { name: /^Main/ })).toHaveAttribute(
      "href",
      expect.stringContaining(`id=${MIRROR_ID}`),
    );
    expect(screen.getByRole("region", { name: "Summary" })).toHaveTextContent("1 mirror failed its last run");
  });

  it("groups the repositories of a distribution under the catalog's name and syncs them together", async () => {
    const user = userEvent.setup();
    const repo = (n: number, name: string, distribution: string) =>
      mirror({ id: `0000000${n}-0000-4000-8000-000000000000`, name, distribution, components: ["main"] });
    const fetchMock = stubFetch({
      "GET /api/mirrors": {
        status: 200,
        body: {
          mirrors: [
            repo(1, "debian-13-updates", "trixie-updates"),
            repo(2, "debian-13", "trixie"),
            repo(3, "debian-13-security", "trixie-security"),
          ],
          keep_snapshots: 7,
        },
      },
      "GET /api/mirrors/catalog": {
        status: 200,
        body: { tools: { available: true, problem: null }, disk: null, distributions: [{ id: "debian-13", name: "Debian 13 (trixie)" }] },
      },
      "POST /api/mirrors/00000001-0000-4000-8000-000000000000/sync": { status: 202, body: mirror().last_run },
      "POST /api/mirrors/00000002-0000-4000-8000-000000000000/sync": { status: 202, body: mirror().last_run },
      "POST /api/mirrors/00000003-0000-4000-8000-000000000000/sync": { status: 202, body: mirror().last_run },
    });
    render(
      <As user={globalAdmin}>
        <MirrorListPage />
      </As>,
    );
    const heading = await screen.findByRole("heading", { name: /^Debian 13/ });
    expect(heading).toHaveTextContent("Debian 13 · trixie");
    const rows = within(screen.getByRole("table", { name: "Debian 13" })).getAllByRole("row").slice(1);
    expect(rows.map((r) => within(r).getAllByRole("cell")[0]!.textContent)).toEqual([
      "Main (debian-13)deb.debian.org/debian · trixie",
      "Security (debian-13-security)deb.debian.org/debian · trixie-security",
      "Updates (debian-13-updates)deb.debian.org/debian · trixie-updates",
    ]);
    expect(screen.getByRole("region", { name: "Summary" })).toHaveTextContent("The 3 mirrors are up to date");
    await user.click(screen.getByRole("button", { name: "Sync Debian 13" }));
    const syncs = fetchMock.mock.calls.filter(([url]) => String(url).endsWith("/sync"));
    expect(syncs).toHaveLength(3);
  });

  it("filters by last run and family in the URL", async () => {
    const user = userEvent.setup();
    setUrl("/admin/mirrors/?run=failed");
    stubFetch({ "GET /api/mirrors": { status: 200, body: { mirrors: mirrors(), keep_snapshots: 7 } } });
    render(
      <As user={globalAdmin}>
        <MirrorListPage />
      </As>,
    );
    expect(await screen.findByRole("combobox", { name: "Last run" })).toHaveValue("failed");
    expect(screen.getByRole("region", { name: "rocky-9" })).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "debian-bookworm" })).not.toBeInTheDocument();
    await user.selectOptions(screen.getByRole("combobox", { name: "Last run" }), "");
    await user.selectOptions(screen.getByRole("combobox", { name: "Family" }), "apt");
    expect(window.location.search).toBe("?family=apt");
    expect(screen.queryByRole("region", { name: "rocky-9" })).not.toBeInTheDocument();
    expect(screen.getByRole("region", { name: "debian-bookworm" })).toBeInTheDocument();
  });

  it("starts a sync and says why one is refused", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      "GET /api/mirrors": { status: 200, body: { mirrors: mirrors(), keep_snapshots: 7 } },
      [`POST /api/mirrors/${MIRROR_ID}/sync`]: [
        { status: 202, body: mirror().last_run },
        { status: 409, body: { error: "a job of this mirror is already running" } },
      ],
    });
    render(
      <As user={globalAdmin}>
        <MirrorListPage />
      </As>,
    );
    const sync = await screen.findByRole("button", { name: "Sync repository debian-bookworm" });
    expect(sync).toHaveTextContent("Sync");
    // A sync publishes the snapshot: no second button to tell apart.
    expect(screen.queryByRole("button", { name: /Snapshot/ })).not.toBeInTheDocument();
    expect(sync).toHaveAttribute("title", expect.stringMatching(/then publishes a snapshot/));
    await user.click(sync);
    expect(fetchMock).toHaveBeenCalledWith(`/api/mirrors/${MIRROR_ID}/sync`, expect.objectContaining({ method: "POST" }));
    await user.click(await screen.findByRole("button", { name: "Sync repository debian-bookworm" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Cannot start a sync of debian-bookworm: a job of this mirror is already running.",
    );
  });

  it("disables Sync while a run is going", async () => {
    const running = mirror({ last_run: { ...mirror().last_run!, state: "running", finished_at: null } });
    stubFetch({ "GET /api/mirrors": { status: 200, body: { mirrors: [running] } } });
    render(
      <As user={globalAdmin}>
        <MirrorListPage />
      </As>,
    );
    expect(await screen.findByRole("button", { name: "Sync repository debian-bookworm" })).toBeDisabled();
    // Nothing else to start: no button for the distribution or for every mirror.
    expect(screen.queryByRole("button", { name: "Sync all" })).not.toBeInTheDocument();
    expect(screen.getByRole("table")).toHaveTextContent(/Running\s*since (\d+ \w{3} )?\d\d:\d\d/);
    expect(screen.getByRole("region", { name: "Summary" })).toHaveTextContent("1 mirror is syncing");
  });

  describe("adding a mirror", () => {
    const GIB = 1024 ** 3;
    const catalog = (overrides = {}) => ({
      tools: { available: true, problem: null },
      disk: { free_bytes: 200 * GIB, total_bytes: 1000 * GIB },
      distributions: [
        {
          id: "debian-13",
          name: "Debian 13 (trixie)",
          family: "apt",
          size_bytes: 150 * GIB,
          on_demand_size_bytes: 5 * GIB,
          index_bytes: GIB,
          added: false,
          problem: null,
          on_demand_problem: null,
        },
        {
          id: "rocky-9",
          name: "Rocky Linux 9",
          family: "dnf",
          size_bytes: 60 * GIB,
          on_demand_size_bytes: 8 * GIB,
          index_bytes: 2 * GIB,
          added: true,
          problem: null,
          on_demand_problem: null,
        },
        {
          id: "ubuntu-24.04",
          name: "Ubuntu 24.04 LTS (noble)",
          family: "apt",
          size_bytes: 280 * GIB,
          on_demand_size_bytes: 6 * GIB,
          index_bytes: GIB,
          added: false,
          problem: "Ubuntu 24.04 LTS (noble) needs about 280 GiB and this server has 200 GiB free.",
          on_demand_problem: null,
        },
      ],
      ...overrides,
    });

    it("guides from the empty state to a synced distribution in one click", async () => {
      const user = userEvent.setup();
      const fetchMock = stubFetch({
        "GET /api/mirrors": { status: 200, body: { mirrors: [] } },
        "GET /api/mirrors/catalog": { status: 200, body: catalog() },
        "POST /api/mirrors": { status: 201, body: { mirrors: [mirror()] } },
      });
      render(
        <As user={globalAdmin}>
          <MirrorListPage />
        </As>,
      );
      expect(await screen.findByText("No mirrors yet")).toBeInTheDocument();
      expect(screen.queryByText(/monitorflow-server/)).not.toBeInTheDocument();
      await user.click(within(screen.getByText("No mirrors yet").parentElement!).getByRole("button", { name: "Add a mirror" }));

      const table = await screen.findByRole("table", { name: "Distributions" });
      expect(screen.getByText(/200 GiB free of 1,000 GiB on this server/)).toBeInTheDocument();
      // Both sizes, on demand chosen (ADR-0142).
      expect(within(table).getByText("about 150 GiB full, about 5 GiB on demand")).toBeInTheDocument();
      expect(within(table).getByText("Added")).toBeInTheDocument();
      expect(screen.getByRole("radio", { name: /^On demand/ })).toBeChecked();
      expect(screen.getByText(/a package never fetched cannot be installed/)).toBeInTheDocument();
      // On demand, Ubuntu fits: its indexes do.
      expect(within(table).getByRole("button", { name: "Add Ubuntu 24.04 LTS (noble)" })).toBeEnabled();
      // In full, it does not. The server's English sentence is not shown:
      // the column and the header already give both numbers.
      await user.click(screen.getByRole("radio", { name: /^Full/ }));
      expect(within(table).getByText("Not enough free space")).toBeInTheDocument();
      expect(screen.queryByText(/needs about 280 GiB/)).not.toBeInTheDocument();
      expect(within(table).queryByRole("button", { name: /Ubuntu/ })).not.toBeInTheDocument();
      await user.click(screen.getByRole("radio", { name: /^On demand/ }));

      await user.click(within(table).getByRole("button", { name: "Add Debian 13 (trixie)" }));
      expect(fetchMock).toHaveBeenCalledWith(
        "/api/mirrors",
        expect.objectContaining({
          method: "POST",
          body: JSON.stringify({ distribution: "debian-13", mode: "on_demand" }),
        }),
      );
      expect(await screen.findByRole("status")).toHaveTextContent(
        "Debian 13 (trixie) added. The first sync starts within a minute",
      );
      expect(screen.queryByRole("table", { name: "Distributions" })).not.toBeInTheDocument();
    });

    it("says in French why a distribution does not fit, with one way of writing sizes", async () => {
      const user = userEvent.setup();
      setActiveLocale("fr");
      const free = 3.3 * GIB;
      stubFetch({
        "GET /api/mirrors": { status: 200, body: { mirrors: mirrors(), keep_snapshots: 7 } },
        "GET /api/mirrors/catalog": {
          status: 200,
          body: catalog({
            disk: { free_bytes: free, total_bytes: 20 * GIB },
            distributions: [
              {
                id: "debian-13",
                name: "Debian 13 (trixie)",
                family: "apt",
                size_bytes: 150 * GIB,
                on_demand_size_bytes: 5 * GIB,
                index_bytes: GIB,
                added: false,
                problem: "Debian 13 (trixie) needs about 150 GiB and this server has 3.3 GiB free.",
                on_demand_problem: null,
              },
            ],
          }),
        },
      });
      render(
        <As user={globalAdmin}>
          <MirrorListPage />
        </As>,
      );
      await user.click(await screen.findByRole("button", { name: "Ajouter un miroir" }));
      const table = await screen.findByRole("table", { name: "Distributions" });
      expect(screen.getByText(/3,3\sGio libres sur 20\sGio/)).toBeInTheDocument();
      expect(within(table).getByText(/environ 150\sGio en complet, environ 5\sGio à la demande/)).toBeInTheDocument();
      await user.click(screen.getByRole("radio", { name: /^Complet/ }));
      expect(within(table).getByText("Pas assez d’espace libre")).toBeInTheDocument();
      expect(screen.queryByText(/needs about/)).not.toBeInTheDocument();
    });

    it("says what to do when the tools are not running", async () => {
      const user = userEvent.setup();
      stubFetch({
        "GET /api/mirrors": { status: 200, body: { mirrors: mirrors(), keep_snapshots: 7 } },
        "GET /api/mirrors/catalog": {
          status: 200,
          body: catalog({ tools: { available: false, problem: "the mirror tools are not running: refused" } }),
        },
      });
      render(
        <As user={globalAdmin}>
          <MirrorListPage />
        </As>,
      );
      await user.click(await screen.findByRole("button", { name: "Add a mirror" }));
      expect(await screen.findByRole("alert")).toHaveTextContent("up -d mirror");
      expect(await screen.findByRole("button", { name: "Add Debian 13 (trixie)" })).toBeDisabled();
    });

    it("shows a refusal of the server in its own words", async () => {
      const user = userEvent.setup();
      stubFetch({
        "GET /api/mirrors": { status: 200, body: { mirrors: mirrors(), keep_snapshots: 7 } },
        "GET /api/mirrors/catalog": { status: 200, body: catalog() },
        "POST /api/mirrors": {
          status: 409,
          body: { error: "Debian 13 (trixie) needs about 150 GiB and this server has 90 GiB free." },
        },
      });
      render(
        <As user={globalAdmin}>
          <MirrorListPage />
        </As>,
      );
      await user.click(await screen.findByRole("button", { name: "Add a mirror" }));
      await user.click(await screen.findByRole("button", { name: "Add Debian 13 (trixie)" }));
      expect(await screen.findByRole("alert")).toHaveTextContent(
        "Debian 13 (trixie) needs about 150 GiB and this server has 90 GiB free.",
      );
    });
  });

  it("shows the on-demand storage against its cap and sets the cap", async () => {
    const user = userEvent.setup();
    const GIB = 1024 ** 3;
    const cache = (overrides = {}) => ({
      cap_bytes: 100 * GIB,
      default_cap_bytes: 100 * GIB,
      cap_set: false,
      used_bytes: 12.5 * GIB,
      index_bytes: 1.5 * GIB,
      package_bytes: 11 * GIB,
      packages: 2817,
      over_cap: false,
      ...overrides,
    });
    const fetchMock = stubFetch({
      "GET /api/mirrors": { status: 200, body: { mirrors: mirrors(), keep_snapshots: 7 } },
      "GET /api/mirrors/cache": [{ status: 200, body: cache() }, { status: 200, body: cache({ cap_bytes: 50 * GIB, cap_set: true, over_cap: true }) }],
      "PUT /api/mirrors/cache": { status: 200, body: cache({ cap_bytes: 50 * GIB, cap_set: true }) },
    });
    render(
      <As user={globalAdmin}>
        <MirrorListPage />
      </As>,
    );
    const section = await screen.findByRole("region", { name: "Storage" });
    expect(section).toHaveTextContent("Used now: 12.5 GiB (12.5%). 2,817 packages kept.");
    expect(section).toHaveTextContent("served in the last 14 days");
    expect(screen.getByRole("region", { name: "Summary" })).toHaveTextContent("Storage: 12.5 GiB of 100 GiB2,817 packages");
    const field = within(section).getByRole("textbox", { name: "Cap" });
    await user.clear(field);
    await user.type(field, "0.5");
    expect(within(section).getByRole("button", { name: "Save the cap" })).toBeDisabled();
    expect(section).toHaveTextContent("The cap is at least 1 GiB.");
    await user.clear(field);
    await user.type(field, "50");
    await user.click(within(section).getByRole("button", { name: "Save the cap" }));
    expect(fetchMock).toHaveBeenCalledWith(
      "/api/mirrors/cache",
      expect.objectContaining({ method: "PUT", body: JSON.stringify({ cap_bytes: 50 * GIB }) }),
    );
    expect(await within(section).findByText("Cap saved.")).toBeInTheDocument();
    expect(await within(section).findByText(/The cap is smaller than what campaigns/)).toBeInTheDocument();
    expect(within(section).getByRole("button", { name: "Use the default (100 GiB)" })).toBeInTheDocument();
  });

  it("marks a mirror being removed and starts nothing on it", async () => {
    stubFetch({
      "GET /api/mirrors": {
        status: 200,
        body: { mirrors: [mirror({ deleting_at: "2026-10-22T15:00:00Z" })], keep_snapshots: 7 },
      },
    });
    render(
      <As user={globalAdmin}>
        <MirrorListPage />
      </As>,
    );
    const row = (await screen.findByText("Being removed")).closest("tr")!;
    expect(within(row).getByRole("button", { name: "Sync repository debian-bookworm" })).toBeDisabled();
  });

  it("is for global administrators only", () => {
    render(
      <As user={customerAdmin}>
        <MirrorListPage />
      </As>,
    );
    expect(screen.getByText("Mirrors need a global administrator")).toBeInTheDocument();
  });
});
