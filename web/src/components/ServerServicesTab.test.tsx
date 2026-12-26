import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { ServerDetail, ServiceEntry, ServiceList } from "@/lib/api";
import { server } from "@/test/campaigns";
import { stubFetch } from "@/test/fetch";

import { ServerServicesTab } from "./ServerServicesTab";

vi.mock("next/navigation", () => import("@/test/navigation"));

function detail(os_family = "debian"): ServerDetail {
  return {
    ...server({ os_family, command_kinds: { remote_services: "accepted" } }),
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

const svc = (name: string, extra: Partial<ServiceEntry> = {}): ServiceEntry => ({
  name,
  description: `${name} description`,
  state: "running",
  detail: "active (running)",
  start: "automatic",
  start_detail: "enabled",
  account: null,
  pid: null,
  protected: false,
  ...extra,
});

const list = (services: ServiceEntry[], extra: Partial<ServiceList> = {}): ServiceList => ({
  services,
  truncated: false,
  account: "monitorflow",
  can_change: true,
  ...extra,
});

beforeEach(() => {
  setActiveLocale("en");
  vi.unstubAllGlobals();
});

describe("ServerServicesTab", () => {
  it("lists services with their state and start, and filters by text and state", async () => {
    const s = detail();
    stubFetch({
      [`GET /api/servers/${s.id}/services`]: {
        status: 200,
        body: list([
          svc("nginx.service", { description: "A high performance web server" }),
          svc("cron.service", { state: "failed", detail: "failed (exit-code)" }),
          svc("monitorflow-agent.service", { protected: true }),
          svc("backup.service", { state: "stopped", detail: "inactive (dead)", start: "manual", start_detail: "disabled" }),
        ]),
      },
    });
    render(<ServerServicesTab server={s} />);
    expect(await screen.findByText(/seen as monitorflow/)).toBeInTheDocument();
    expect(screen.getByText(/Starting, stopping or changing a service is in the audit log/)).toBeInTheDocument();
    const table = screen.getByRole("table", { name: `Services of ${s.hostname}` });
    expect(within(table).getByText("A high performance web server")).toBeInTheDocument();
    expect(within(table).getByText("failed (exit-code)")).toBeInTheDocument();
    expect(within(table).getByText("No, started by hand")).toBeInTheDocument();
    expect(within(table).getByText(/Protected: it cannot be stopped/)).toBeInTheDocument();
    // Linux names no account per service.
    expect(within(table).queryByRole("columnheader", { name: "Runs as" })).not.toBeInTheDocument();

    await userEvent.click(screen.getByRole("radio", { name: "Failed 1" }));
    expect(within(table).getAllByRole("row")).toHaveLength(2);
    expect(within(table).getByText("cron.service")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("radio", { name: "All" }));
    await userEvent.type(screen.getByRole("searchbox", { name: "Filter services" }), "WEB SERVER");
    expect(within(table).getAllByRole("row")).toHaveLength(2);
    expect(within(table).getByText("nginx.service")).toBeInTheDocument();
    await userEvent.clear(screen.getByRole("searchbox", { name: "Filter services" }));
    await userEvent.type(screen.getByRole("searchbox", { name: "Filter services" }), "apache");
    expect(screen.getByText("No service matches")).toBeInTheDocument();
  });

  it("restarts a service after a confirmation that names it, then lists again", async () => {
    const s = detail();
    const fetchMock = stubFetch({
      [`GET /api/servers/${s.id}/services`]: { status: 200, body: list([svc("nginx.service")]) },
      [`POST /api/servers/${s.id}/services/actions`]: {
        status: 200,
        body: { message: "Restarted nginx.service", before: "active (running), enabled", after: "active (running), enabled" },
      },
    });
    render(<ServerServicesTab server={s} />);
    await userEvent.click(await screen.findByRole("button", { name: "Actions for nginx.service" }));
    expect(screen.getAllByRole("menuitem").map((m) => m.textContent)).toEqual(["Stop…", "Restart…", "Do not start at boot"]);
    await userEvent.click(screen.getByRole("menuitem", { name: "Restart…" }));
    expect(screen.getByText("Restart nginx.service?")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Restart nginx.service" }));
    expect(await screen.findByText("Restarted nginx.service.")).toBeInTheDocument();
    const post = fetchMock.mock.calls.find(([url]) => String(url).endsWith("/services/actions"))!;
    expect(JSON.parse(String(post[1]!.body))).toEqual({ name: "nginx.service", action: "restart" });
    const reads = fetchMock.mock.calls.filter(([url]) => String(url).endsWith("/services"));
    expect(reads.length).toBeGreaterThanOrEqual(2);
  });

  it("starts at once, and says in a banner why a change failed", async () => {
    const s = detail();
    const stopped = svc("backup.service", { state: "stopped", start: "manual" });
    stubFetch({
      [`GET /api/servers/${s.id}/services`]: { status: 200, body: list([stopped]) },
      [`POST /api/servers/${s.id}/services/actions`]: {
        status: 502,
        body: { error: "Job for backup.service failed", code: "tool_failed" },
      },
    });
    render(<ServerServicesTab server={s} />);
    await userEvent.click(await screen.findByRole("button", { name: "Actions for backup.service" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Start" }));
    expect(await screen.findByText("backup.service was not changed. The agent could not do it: Job for backup.service failed")).toBeInTheDocument();
  });

  it("offers no action where the server does not allow changes, and says how to allow them", async () => {
    const s = detail();
    stubFetch({
      [`GET /api/servers/${s.id}/services`]: {
        status: 200,
        body: list([svc("nginx.service")], { can_change: false, truncated: true }),
      },
    });
    render(<ServerServicesTab server={s} />);
    expect(await screen.findByText(/remote-access services change/)).toBeInTheDocument();
    expect(screen.getByText("Only the first 1 services by name are listed.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Actions for nginx.service" })).not.toBeInTheDocument();
  });

  it("names the account each Windows service runs as", async () => {
    const s = detail("windows");
    stubFetch({
      [`GET /api/servers/${s.id}/services`]: {
        status: 200,
        body: list([
          svc("Spooler", {
            description: "Print Spooler",
            detail: null,
            start_detail: null,
            account: "LocalSystem",
            pid: 2040,
          }),
          svc("WinDefend", { description: "Microsoft Defender Antivirus Service", detail: null, start_detail: null, protected: true }),
        ]),
      },
    });
    render(<ServerServicesTab server={s} />);
    const table = await screen.findByRole("table", { name: `Services of ${s.hostname}` });
    expect(within(table).getByRole("columnheader", { name: /Runs as/ })).toBeInTheDocument();
    expect(within(table).getByText("LocalSystem")).toBeInTheDocument();
    // A protected service that runs and starts at boot keeps that: nothing to offer.
    expect(screen.queryByRole("button", { name: "Actions for WinDefend" })).not.toBeInTheDocument();
  });

  it("explains an agent that cannot list them", async () => {
    const s = detail();
    stubFetch({
      [`GET /api/servers/${s.id}/services`]: {
        status: 503,
        body: { error: "the agent did not open the session", code: "agent_busy" },
      },
    });
    render(<ServerServicesTab server={s} />);
    expect(await screen.findByText(/The agent did not answer yet/)).toBeInTheDocument();
  });

  it("lists the failed ones first and hides templates, aliases and static units until asked", async () => {
    const s = detail();
    stubFetch({
      [`GET /api/servers/${s.id}/services`]: {
        status: 200,
        body: list([
          svc("cron.service"),
          svc("dbus.service", { start: "static", start_detail: "static" }),
          svc("nightly.service", { state: "failed", start: "static", start_detail: "static" }),
          svc("sshd.service", { start: "static", start_detail: "alias" }),
          // A System V script: started at boot, though systemd cannot enable it.
          svc("zabbix.service", { start: "static", start_detail: "generated" }),
        ]),
      },
    });
    render(<ServerServicesTab server={s} />);
    const table = await screen.findByRole("table", { name: `Services of ${s.hostname}` });
    const names = () => within(table).getAllByText(/^\w+\.service$/).map((e) => e.textContent);
    expect(names()).toEqual(["nightly.service", "cron.service", "zabbix.service"]);
    expect(screen.getByText("Services shown: 3 of 3")).toBeInTheDocument();
    expect(screen.getByRole("radio", { name: "Running 2" })).toBeInTheDocument();
    expect(screen.getByText(/^2 templates, aliases and static units are hidden/)).toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "Show everything" }));
    expect(names()).toEqual(["nightly.service", "cron.service", "dbus.service", "sshd.service", "zabbix.service"]);
    expect(screen.getByRole("radio", { name: "Running 4" })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Hide them" }));
    expect(names()).toHaveLength(3);
  });

  it("counts one service in the singular in French", async () => {
    setActiveLocale("fr");
    const s = detail();
    stubFetch({ [`GET /api/servers/${s.id}/services`]: { status: 200, body: list([svc("cron.service")]) } });
    render(<ServerServicesTab server={s} />);
    expect(await screen.findByText("1 service affiché sur 1")).toBeInTheDocument();
  });
});
