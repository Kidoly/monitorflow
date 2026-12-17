import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { BackupRun, BackupsView } from "@/lib/api";
import { As, customerAdmin, me } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { setUrl } from "@/test/navigation";

import { BackupsPage, backupSummary } from "./BackupsPage";

vi.mock("next/navigation", () => import("@/test/navigation"));

const globalAdmin = me({ role: "administrator", customer_id: null, site_id: null });
const NAME = "monitorflow-backup-20261029T030000Z-daily.tar.gz";

function view(overrides: Partial<BackupsView> = {}): BackupsView {
  const at = new Date(Date.now() - 3_600_000).toISOString();
  return {
    enabled: true,
    downloads: true,
    host_dir: false,
    updater_alive: true,
    requested: false,
    keep: 7,
    last: run({ finished_at: at }),
    last_success_at: at,
    next_at: new Date(Date.now() + 20 * 3_600_000).toISOString(),
    files: [{ name: NAME, size: 3 * 1024 * 1024, created_at: at, kind: "daily" }],
    ...overrides,
  };
}

function run(overrides: Partial<BackupRun> = {}): BackupRun {
  return {
    id: "d1",
    kind: "daily",
    requested_by: "",
    state: "succeeded",
    error: null,
    warning: null,
    file: NAME,
    started_at: new Date().toISOString(),
    finished_at: new Date().toISOString(),
    ...overrides,
  };
}

function renderPage(user = globalAdmin) {
  return render(
    <As user={user}>
      <BackupsPage />
    </As>,
  );
}

describe("BackupsPage", () => {
  beforeEach(() => setUrl("/settings/backups/"));

  it("is for global administrators only", () => {
    stubFetch({});
    renderPage(customerAdmin);
    expect(screen.getByText("Backups need a global administrator")).toBeInTheDocument();
  });

  it("speaks French, without customer wording for a single company", async () => {
    setActiveLocale("fr");
    stubFetch({ "GET /api/backups": { status: 200, body: view() } });
    renderPage({ ...globalAdmin, multi_customer: false });
    expect(await screen.findByRole("heading", { name: /^Dernière sauvegarde il y a 1 h/ })).toBeInTheDocument();
    expect(screen.getByText(/Chaque jour et avant chaque mise à jour · les 7 plus récentes sont gardées/)).toBeInTheDocument();
    expect(screen.getAllByText("3 Mio").length).toBe(1);
    const table = screen.getByRole("list", { name: "Sauvegardes" });
    expect(within(table).getByText("Quotidienne")).toBeInTheDocument();
    await userEvent.click(within(table).getByRole("button", { name: "Télécharger" }));
    expect(within(table).getByText(/Quiconque a le fichier peut lire toutes les données/)).toBeInTheDocument();
  });

  it("shows the last backup, and warns about secrets before a download", async () => {
    stubFetch({ "GET /api/backups": { status: 200, body: view() } });
    renderPage();
    // The last backup time says it is backed up: no "Backed up." besides.
    const status = await screen.findByRole("heading", { name: /^Last backup 1 h ago/ });
    expect(screen.queryByText("Backed up.")).not.toBeInTheDocument();
    expect(status.parentElement).toHaveTextContent(/Next in 20 h,.* on .+ at \d\d:\d\d/);
    expect(screen.queryByText(/Anyone with the file can read every customer's data/)).not.toBeInTheDocument();
    expect(screen.getAllByText("3 MiB").length).toBe(1);
    const table = screen.getByRole("list", { name: "Backups" });
    expect(within(table).getByText("Daily")).toBeInTheDocument();
    await userEvent.click(within(table).getByRole("button", { name: "Download" }));
    expect(within(table).getByText(/Anyone with the file can read every customer's data/)).toBeInTheDocument();
    const download = within(table).getByRole("link", { name: `Download ${NAME}` });
    expect(download).toHaveAttribute("href", `/api/backups/${NAME}`);
    expect(download).toHaveAttribute("download", NAME);
    expect(screen.getByText(`deploy/restore.sh ${NAME}`)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Copy the restore command" })).toBeInTheDocument();
  });

  it("tells an update's backup from a daily one", async () => {
    const update = { name: "monitorflow-backup-20261029T040000Z-update.tar.gz", size: 1024, created_at: new Date().toISOString(), kind: "update" as const };
    stubFetch({ "GET /api/backups": { status: 200, body: view({ files: [update, ...view().files] }) } });
    renderPage();
    const list = await screen.findByRole("list", { name: "Backups" });
    expect(within(list).getAllByRole("listitem")).toHaveLength(2);
    expect(within(list).getByText("Before an update")).toBeInTheDocument();
    expect(screen.getByText(`deploy/restore.sh ${update.name}`)).toBeInTheDocument();
  });

  it("points to BACKUP_DIR when only root can read the backups", async () => {
    stubFetch({ "GET /api/backups": { status: 200, body: view({ downloads: false, host_dir: true }) } });
    renderPage();
    const table = await screen.findByRole("list", { name: "Backups" });
    expect(within(table).queryByRole("button", { name: "Download" })).toBeNull();
    expect(within(table).getByText("In BACKUP_DIR on the server")).toBeInTheDocument();
  });

  it("backs up now and follows the run", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      "GET /api/backups": [
        { status: 200, body: view() },
        { status: 200, body: view({ requested: true }) },
      ],
      "POST /api/backups": { status: 202, body: { id: "b1" } },
    });
    renderPage();
    await user.click(await screen.findByRole("button", { name: "Back up now" }));
    expect(fetchMock.mock.calls.some(([url, init]) => url === "/api/backups" && init?.method === "POST")).toBe(true);
    expect(await screen.findByRole("button", { name: "Backing up…" })).toBeDisabled();
  });

  it("makes a failure and a missing updater plain", async () => {
    stubFetch({
      "GET /api/backups": {
        status: 200,
        body: view({ updater_alive: false, last: run({ state: "failed", error: "database dump failed: refused", file: null }) }),
      },
    });
    renderPage();
    expect(await screen.findByRole("heading", { name: "The last backup failed: database dump failed: refused" })).toBeInTheDocument();
    expect(screen.getByText(/The updater is not running/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Back up now" })).toBeDisabled();
  });

  it("names the next action when there is no backup yet", async () => {
    stubFetch({ "GET /api/backups": { status: 200, body: view({ last: null, last_success_at: null, files: [] }) } });
    renderPage();
    expect(await screen.findByText("No backup yet")).toBeInTheDocument();
    expect(screen.getByText(/taken a few minutes after the server starts/)).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "Back up now" }).length).toBeGreaterThan(0);
  });
});

describe("backupSummary", () => {
  it("warns when the last good backup is old", () => {
    const now = new Date("2026-10-29T12:00:00Z");
    const old = view({ last_success_at: "2026-10-26T12:00:00Z", last: run() });
    expect(backupSummary(old, now)).toEqual(["The last backup is more than two days old.", "warn"]);
    expect(backupSummary(view({ last_success_at: "2026-10-29T03:00:00Z" }), now)[1]).toBe("ok");
  });
});
