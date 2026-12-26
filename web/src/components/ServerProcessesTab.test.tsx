import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { ProcessEntry, ProcessList, ServerDetail } from "@/lib/api";
import { server } from "@/test/campaigns";
import { stubFetch } from "@/test/fetch";

import { ServerProcessesTab } from "./ServerProcessesTab";

vi.mock("next/navigation", () => import("@/test/navigation"));

function detail(): ServerDetail {
  return {
    ...server({ command_kinds: { remote_processes: "accepted" } }),
    certificate: null,
    remote_terminal: {
      can_open: true,
      can_review: true,
      recorded: true,
      idle_timeout_minutes: 15,
      desktop_clipboard: true,
      desktop_files: false,
    },
  };
}

const proc = (pid: number, name: string, cpu: number, extra: Partial<ProcessEntry> = {}): ProcessEntry => ({
  pid,
  parent_pid: 1,
  name,
  user: "www-data",
  cpu_percent: cpu,
  memory_bytes: 64 << 20,
  command_line: `/usr/sbin/${name} -g daemon off;`,
  started_at_ms: 1_766_000_000_000 + pid,
  ...extra,
});

const list = (processes: ProcessEntry[], extra: Partial<ProcessList> = {}): ProcessList => ({
  processes,
  truncated: false,
  processors: 4,
  memory_total_bytes: 8 * 1024 ** 3,
  hidden: false,
  account: "monitorflow",
  can_end: true,
  ...extra,
});

beforeEach(() => {
  setActiveLocale("en");
  vi.unstubAllGlobals();
});

describe("ServerProcessesTab", () => {
  it("lists the busiest first and filters by name, user and command line", async () => {
    const s = detail();
    stubFetch({
      [`GET /api/servers/${s.id}/processes`]: {
        status: 200,
        body: list([
          proc(812, "nginx", 2.5),
          proc(1022, "postgres", 41.2, { user: "postgres", command_line: "postgres: checkpointer" }),
          proc(77, "kworker", 0, { user: null, command_line: null }),
        ]),
      },
    });
    render(<ServerProcessesTab server={s} />);
    expect(await screen.findByText(/seen as monitorflow, with 4 processors and 8 GiB/)).toBeInTheDocument();
    expect(screen.getByText(/Ending a process is in the audit log/)).toBeInTheDocument();
    const table = screen.getByRole("table", { name: `Processes of ${s.hostname}` });
    const rows = within(table).getAllByRole("row");
    expect(within(rows[1]!).getByText("postgres: checkpointer")).toBeInTheDocument();
    expect(within(rows[1]!).getByText("41.2%")).toBeInTheDocument();
    expect(within(rows[2]!).getByText("nginx")).toBeInTheDocument();
    expect(within(rows[2]!).getByText("64 MiB")).toBeInTheDocument();
    // What the agent's account may not see says so.
    expect(within(rows[3]!).getAllByText("Not visible")).toHaveLength(2);

    await userEvent.type(screen.getByRole("searchbox", { name: "Filter processes" }), "WWW");
    expect(within(table).getAllByRole("row")).toHaveLength(2);
    expect(within(table).getByText("nginx")).toBeInTheDocument();
    await userEvent.clear(screen.getByRole("searchbox", { name: "Filter processes" }));
    await userEvent.type(screen.getByRole("searchbox", { name: "Filter processes" }), "apache");
    expect(screen.getByText("No process matches")).toBeInTheDocument();
  });

  it("ends a process after a confirmation that names it, then lists again", async () => {
    const s = detail();
    const nginx = proc(812, "nginx", 2.5);
    const fetchMock = stubFetch({
      [`GET /api/servers/${s.id}/processes`]: [
        { status: 200, body: list([nginx]) },
        { status: 200, body: list([]) },
      ],
      [`POST /api/servers/${s.id}/processes/end`]: {
        status: 200,
        body: { message: "Ended nginx (812) and 4 processes it started", count: 5 },
      },
    });
    render(<ServerProcessesTab server={s} />);
    await userEvent.click(await screen.findByRole("button", { name: "Actions for nginx (812)" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "End process…" }));
    expect(screen.getByText("End nginx (812)?")).toBeInTheDocument();
    expect(screen.getByText(/stopped by force after 5 seconds/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "End nginx and what it started" }));
    expect(await screen.findByText("Ended nginx (812) and 4 processes it started.")).toBeInTheDocument();
    expect(await screen.findByText("No process is listed")).toBeInTheDocument();
    const end = fetchMock.mock.calls.find(([url]) => String(url).endsWith("/processes/end"))!;
    expect(JSON.parse(String(end[1]!.body))).toEqual({ pid: 812, started_at_ms: nginx.started_at_ms });
  });

  it("says why a process was not ended, and keeps the question open", async () => {
    const s = detail();
    stubFetch({
      [`GET /api/servers/${s.id}/processes`]: { status: 200, body: list([proc(812, "nginx", 2.5)]) },
      [`POST /api/servers/${s.id}/processes/end`]: {
        status: 409,
        body: { error: "the process 812 is not the one listed", code: "changed" },
      },
    });
    render(<ServerProcessesTab server={s} />);
    await userEvent.click(await screen.findByRole("button", { name: "Actions for nginx (812)" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "End process…" }));
    await userEvent.click(screen.getByRole("button", { name: "End nginx and what it started" }));
    expect(await screen.findByText(/This process ended since the list was read/)).toBeInTheDocument();
    expect(screen.getByText("End nginx (812)?")).toBeInTheDocument();
  });

  it("offers no action where the server does not allow changes, and says how to allow them", async () => {
    const s = detail();
    stubFetch({
      [`GET /api/servers/${s.id}/processes`]: {
        status: 200,
        body: list([proc(812, "nginx", 2.5)], { can_end: false, hidden: true, truncated: true }),
      },
    });
    render(<ServerProcessesTab server={s} />);
    expect(await screen.findByText(/remote-access processes change/)).toBeInTheDocument();
    expect(screen.getByText(/only those of monitorflow are listed/)).toBeInTheDocument();
    expect(screen.getByText("Only the 1 busiest processes are listed.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Actions for nginx (812)" })).not.toBeInTheDocument();
  });

  it("explains an agent that cannot list them", async () => {
    const s = detail();
    stubFetch({
      [`GET /api/servers/${s.id}/processes`]: {
        status: 503,
        body: { error: "the agent did not open the session", code: "agent_busy" },
      },
    });
    render(<ServerProcessesTab server={s} />);
    expect(await screen.findByText(/The agent did not answer yet/)).toBeInTheDocument();
  });

  it("writes process IDs without separators, and one process in the singular", async () => {
    setActiveLocale("fr");
    const s = detail();
    stubFetch({
      [`GET /api/servers/${s.id}/processes`]: { status: 200, body: list([proc(1879, "nginx", 2.5)]) },
      [`POST /api/servers/${s.id}/processes/end`]: { status: 200, body: { message: "Ended nginx (1879)", count: 1 } },
    });
    render(<ServerProcessesTab server={s} />);
    expect(await screen.findByText("1 processus affiché sur 1")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Actions pour nginx (1879)" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Terminer le processus…" }));
    expect(screen.getByText(/^Terminer nginx \(1879\)/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Terminer nginx et ce qu’il a lancé" }));
    expect(await screen.findByText("nginx (1879) terminé.")).toBeInTheDocument();
  });
});
