import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { CheckRecommendation } from "@/lib/api";
import { stubFetch } from "@/test/fetch";

import { sentBodies } from "./sentBodies";
import { CheckRecommendations } from "./CheckRecommendations";

vi.mock("next/navigation", () => import("@/test/navigation"));

const ROUTE = "GET /api/servers/srv-1/recommendations";
const down = (metric: string) => ({ metric, comparison: "<", warning: null, critical: 1, duration_s: 60 });
const ACCEPT = "POST /api/servers/srv-1/recommendations/accept";
const postgres: CheckRecommendation = {
  key: "postgresql",
  title: "PostgreSQL is running",
  evidence: ["postgresql@16-main.service is running", "port 5432 is listening"],
  checks: [
    { kind: "systemd", params: { units: "postgresql@16-main.service" }, interval_ms: null, alerts: [down("active")], asks: [] },
    { kind: "port", params: { port: "5432", host: "127.0.0.1" }, interval_ms: 30_000, alerts: [down("up")], asks: [] },
  ],
  note: null,
  dismissed_by: null,
  dismissed_at: null,
};
const share: CheckRecommendation = {
  key: "share:/mnt/backup",
  title: "/mnt/backup is a share on nas.lan",
  evidence: ["/mnt/backup is mounted from nas.lan (nfs4)"],
  checks: [{ kind: "port", params: { port: "2049", host: "nas.lan" }, interval_ms: null, alerts: [down("up")], asks: [] }],
  note: null,
  dismissed_by: "alice",
  dismissed_at: new Date().toISOString(),
};

const props = { serverId: "srv-1", osFamily: "debian", intervalMs: 60_000, onAdded: vi.fn() };

describe("CheckRecommendations", () => {
  it("adds every proposed check with its alert in one call", async () => {
    const user = userEvent.setup();
    const onAdded = vi.fn();
    const fetchMock = stubFetch({
      [ROUTE]: [
        { status: 200, body: { reported_at: new Date().toISOString(), recommendations: [postgres, share] } },
        { status: 200, body: { reported_at: new Date().toISOString(), recommendations: [share] } },
      ],
      [ACCEPT]: { status: 201, body: { added: [] } },
    });
    render(<CheckRecommendations {...props} canEdit onAdded={onAdded} />);

    const box = await screen.findByRole("region", { name: "Recommended checks" });
    expect(box).toHaveTextContent("From what the agent saw");
    expect(box).toHaveTextContent("postgresql@16-main.service is running, port 5432 is listening.");
    expect(box).toHaveTextContent("Adds: Service postgresql@16-main.service, Port 5432, each with its alert.");
    expect(box).not.toHaveTextContent("Port 2049 on nas.lan");
    // The dismissed one waits behind its button.
    expect(box).not.toHaveTextContent("/mnt/backup");

    await user.click(within(box).getByRole("button", { name: "Add 2 checks for PostgreSQL is running" }));
    await vi.waitFor(() => expect(onAdded).toHaveBeenCalled());
    // The server adds what it proposes: the request names the recommendation only.
    expect(sentBodies(fetchMock, ACCEPT)).toEqual([{ accept: [{ key: "postgresql" }] }]);
    expect(await within(box).findByText("Nothing to add: what runs here is checked.")).toBeInTheDocument();
  });

  it("edits the proposed checks in the fields of Add a check before adding them", async () => {
    const user = userEvent.setup();
    const onAdded = vi.fn();
    const fetchMock = stubFetch({
      [ROUTE]: { status: 200, body: { reported_at: new Date().toISOString(), recommendations: [postgres] } },
      [ACCEPT]: [{ status: 409, body: { error: "a check named `port_5433` exists already on this server or its site", code: "conflict" } }, { status: 201, body: { added: [] } }],
    });
    render(<CheckRecommendations {...props} canEdit onAdded={onAdded} />);

    const edit = await screen.findByRole("button", { name: "Edit before adding: PostgreSQL is running" });
    expect(edit).toHaveTextContent("Edit…");
    await user.click(edit);
    const form = screen.getByRole("form", { name: "Checks to add for PostgreSQL is running" });
    expect(within(form).getByRole("heading", { name: "Checks to add for PostgreSQL is running" })).toBeInTheDocument();
    // The form's buttons take the place of the recommendation's: one Add on screen.
    expect(screen.queryByRole("button", { name: "Add 2 checks for PostgreSQL is running" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Dismiss PostgreSQL is running" })).not.toBeInTheDocument();
    const service = within(form).getByRole("group", { name: "Service postgresql@16-main.service" });
    const port = within(form).getByRole("group", { name: "Port 5432" });
    expect(within(service).getByRole("textbox", { name: "Service" })).toHaveValue("postgresql@16-main.service");
    expect(within(service).getByRole("textbox", { name: "Service" })).toHaveFocus();
    expect(within(port).getByRole("textbox", { name: "Address" })).toHaveValue("127.0.0.1");

    const portField = within(port).getByRole("textbox", { name: "Port" });
    await user.clear(portField);
    await user.type(portField, "70000");
    await user.click(within(form).getByRole("button", { name: "Add 2 checks" }));
    expect(within(port).getByText("Enter a port from 1 to 65535.")).toBeInTheDocument();
    expect(sentBodies(fetchMock, ACCEPT)).toEqual([]);

    await user.clear(portField);
    await user.type(portField, "5433");
    await user.click(within(service).getByRole("switch", { name: "Raise a critical alert when it fails" }));
    await user.click(within(form).getByRole("button", { name: "Add 2 checks" }));
    // The server's refusal stays in the form, which keeps what was typed.
    expect(await within(form).findByRole("alert")).toHaveTextContent("a check named `port_5433` exists already");
    await user.click(within(form).getByRole("button", { name: "Add 2 checks" }));
    await vi.waitFor(() => expect(onAdded).toHaveBeenCalled());
    expect(screen.queryByRole("form")).not.toBeInTheDocument();
    expect(sentBodies(fetchMock, ACCEPT)[1]).toEqual({
      accept: [
        {
          key: "postgresql",
          changes: [
            {
              // Switched off, its alert goes without levels; the site's interval, as it proposes none.
              check: { kind: "systemd", params: { units: "postgresql@16-main.service" } },
              params: { units: "postgresql@16-main.service" },
              interval_ms: 60_000,
              alerts: [{ metric: "active", warning: null, critical: null }],
            },
            {
              // Its alert as proposed, and the interval it proposes.
              check: { kind: "port", params: { port: "5432", host: "127.0.0.1" } },
              params: { port: "5433", host: "127.0.0.1" },
              interval_ms: 30_000,
            },
          ],
        },
      ],
    });
  });

  it("opens the form when a check needs a value only a person has, like a Proxmox VE token", async () => {
    const user = userEvent.setup();
    const onAdded = vi.fn();
    const node = { host: "127.0.0.1", port: "8006", token_id: "monitorflow@pve!monitorflow" };
    const proxmox: CheckRecommendation = {
      key: "proxmox",
      title: "Proxmox VE is running",
      evidence: ["pveproxy.service is running", "port 8006 is listening"],
      checks: [
        { kind: "systemd", params: { units: "pveproxy.service" }, interval_ms: null, alerts: [down("active")], asks: [] },
        { kind: "port", params: { port: "8006", host: "127.0.0.1" }, interval_ms: null, alerts: [down("up")], asks: [] },
        { kind: "proxmox", params: node, interval_ms: null, alerts: [down("quorate")], asks: ["token"] },
      ],
      note: { en: "Create a read-only token with pveum.", fr: "Créez un jeton en lecture seule avec pveum." },
      dismissed_by: null,
      dismissed_at: null,
    };
    const fetchMock = stubFetch({
      [ROUTE]: { status: 200, body: { reported_at: new Date().toISOString(), recommendations: [proxmox] } },
      [ACCEPT]: { status: 201, body: { added: [] } },
    });
    render(<CheckRecommendations {...props} canEdit onAdded={onAdded} />);

    expect(await screen.findByText("Create a read-only token with pveum.")).toBeInTheDocument();
    // Its label ends with an ellipsis: it opens the form rather than adding.
    const add = screen.getByRole("button", { name: "Add 3 checks for Proxmox VE is running…" });
    expect(add).toHaveTextContent("Add 3 checks…");
    await user.click(add);
    const form = screen.getByRole("form", { name: "Checks to add for Proxmox VE is running" });
    expect(sentBodies(fetchMock, ACCEPT)).toEqual([]);
    const check = within(form).getByRole("group", { name: "Proxmox VE" });
    expect(within(check).getByRole("textbox", { name: "Token ID" })).toHaveValue("monitorflow@pve!monitorflow");
    const token = within(check).getByLabelText("Token secret");
    expect(token).toHaveValue("");

    await user.click(within(form).getByRole("button", { name: "Add 3 checks" }));
    expect(within(check).getByText("Enter the token secret.")).toBeInTheDocument();
    expect(sentBodies(fetchMock, ACCEPT)).toEqual([]);

    await user.type(token, "0b6e8c1a-secret");
    await user.click(within(form).getByRole("button", { name: "Add 3 checks" }));
    await vi.waitFor(() => expect(onAdded).toHaveBeenCalled());
    const [sent] = sentBodies(fetchMock, ACCEPT) as { accept: { key: string; changes: { check: unknown; params: unknown }[] }[] }[];
    expect(sent!.accept[0]!.key).toBe("proxmox");
    expect(sent!.accept[0]!.changes[2]).toMatchObject({ check: { kind: "proxmox", params: node }, params: { ...node, token: "0b6e8c1a-secret" } });
  });

  it("offers no alert switch for a check that proposes none", async () => {
    const user = userEvent.setup();
    const redis: CheckRecommendation = {
      ...postgres,
      key: "redis",
      title: "Redis is running",
      checks: [{ kind: "port", params: { port: "6379", host: "127.0.0.1" }, interval_ms: null, alerts: [], asks: [] }],
    };
    const fetchMock = stubFetch({
      [ROUTE]: { status: 200, body: { reported_at: new Date().toISOString(), recommendations: [redis] } },
      [ACCEPT]: { status: 201, body: { added: [] } },
    });
    render(<CheckRecommendations {...props} canEdit />);

    await user.click(await screen.findByRole("button", { name: "Edit before adding: Redis is running" }));
    const form = screen.getByRole("form", { name: "Checks to add for Redis is running" });
    expect(within(form).queryByRole("switch")).not.toBeInTheDocument();
    // Cancel closes it and gives the focus back to Edit.
    await user.click(within(form).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("form")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Edit before adding: Redis is running" })).toHaveFocus();
    expect(sentBodies(fetchMock, ACCEPT)).toEqual([]);

    await user.keyboard("{Enter}");
    await user.click(screen.getByRole("button", { name: "Add check" }));
    const port = { port: "6379", host: "127.0.0.1" };
    await vi.waitFor(() =>
      expect(sentBodies(fetchMock, ACCEPT)).toEqual([
        { accept: [{ key: "redis", changes: [{ check: { kind: "port", params: port }, params: port, interval_ms: 60_000 }] }] },
      ]),
    );
  });

  it("shows a rule's note, its commands as code, in the interface's language", async () => {
    const docker: CheckRecommendation = {
      ...postgres,
      key: "docker",
      title: "Docker is running",
      evidence: ["docker.service is running", "/var/run/docker.sock exists but the agent may not use it"],
      checks: [{ kind: "docker", params: {}, interval_ms: null, alerts: [], asks: [] }],
      note: { en: "Run `sudo usermod -aG docker monitorflow` to allow it.", fr: "Lancez `sudo usermod -aG docker monitorflow` pour le permettre." },
    };
    stubFetch({ [ROUTE]: { status: 200, body: { reported_at: new Date().toISOString(), recommendations: [docker] } } });
    const { unmount } = render(<CheckRecommendations {...props} canEdit />);
    const command = await screen.findByText("sudo usermod -aG docker monitorflow");
    expect(command.tagName).toBe("CODE");
    expect(command.parentElement).toHaveTextContent("Run sudo usermod -aG docker monitorflow to allow it.");
    unmount();

    setActiveLocale("fr");
    render(<CheckRecommendations {...props} canEdit />);
    expect((await screen.findByText("sudo usermod -aG docker monitorflow")).parentElement).toHaveTextContent(
      "Lancez sudo usermod -aG docker monitorflow pour le permettre.",
    );
  });

  it("asks for what a check needs before adding it", async () => {
    const user = userEvent.setup();
    const database: CheckRecommendation = {
      ...postgres,
      checks: [{ kind: "postgresql", params: { host: "127.0.0.1" }, interval_ms: null, alerts: [], asks: ["password"] }],
    };
    const fetchMock = stubFetch({
      [ROUTE]: { status: 200, body: { reported_at: new Date().toISOString(), recommendations: [database] } },
      [ACCEPT]: { status: 201, body: { added: [] } },
    });
    render(<CheckRecommendations {...props} canEdit />);

    // No Add in one click: it opens the form, and Edit would be the same.
    const add = await screen.findByRole("button", { name: "Add the check for PostgreSQL is running…" });
    expect(add).toHaveTextContent("Add check…");
    expect(screen.queryByRole("button", { name: "Edit before adding: PostgreSQL is running" })).not.toBeInTheDocument();
    await user.click(add);
    const form = screen.getByRole("form", { name: "Checks to add for PostgreSQL is running" });
    await user.click(within(form).getByRole("button", { name: "Add check" }));
    expect(form).toHaveTextContent("Enter the password.");
    expect(sentBodies(fetchMock, ACCEPT)).toEqual([]);

    await user.type(within(form).getByLabelText("Password"), "s3cret");
    await user.click(within(form).getByRole("button", { name: "Add check" }));
    await vi.waitFor(() => expect(sentBodies(fetchMock, ACCEPT)).toHaveLength(1));
    const [body] = sentBodies(fetchMock, ACCEPT) as { accept: { changes: { params: Record<string, string> }[] }[] }[];
    expect(body!.accept[0]!.changes[0]!.params).toMatchObject({ host: "127.0.0.1", password: "s3cret" });
  });

  it("speaks French, what the agent found included", async () => {
    setActiveLocale("fr");
    stubFetch({ [ROUTE]: { status: 200, body: { reported_at: new Date().toISOString(), recommendations: [postgres, share] } } });
    render(<CheckRecommendations {...props} canEdit />);
    expect(await screen.findByRole("heading", { name: "Contrôles recommandés" })).toBeInTheDocument();
    expect(screen.getByText("PostgreSQL fonctionne")).toBeInTheDocument();
    expect(screen.getByText("postgresql@16-main.service fonctionne, le port 5432 est à l’écoute.")).toBeInTheDocument();
    expect(screen.getByText("Ajoute : Service postgresql@16-main.service, Port 5432, chacun avec son alerte.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Ajouter 2 contrôles pour « PostgreSQL fonctionne »" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Modifier avant d’ajouter : PostgreSQL fonctionne" })).toHaveTextContent("Modifier…");
    expect(screen.getByRole("button", { name: "Afficher les écartés (1)" })).toBeInTheDocument();
  });

  it("shows a recommendation's note in French", async () => {
    setActiveLocale("fr");
    const note = { en: "Create a read-only token with pveum.", fr: "Créez un jeton en lecture seule avec pveum." };
    stubFetch({ [ROUTE]: { status: 200, body: { reported_at: new Date().toISOString(), recommendations: [{ ...postgres, note }] } } });
    render(<CheckRecommendations {...props} canEdit />);
    expect(await screen.findByText(note.fr)).toBeInTheDocument();
    expect(screen.queryByText(note.en)).not.toBeInTheDocument();
  });

  it("dismisses, shows dismissed ones and brings them back", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      [ROUTE]: { status: 200, body: { reported_at: new Date().toISOString(), recommendations: [postgres, share] } },
      "POST /api/servers/srv-1/recommendations/dismiss": { status: 204 },
      "POST /api/servers/srv-1/recommendations/restore": { status: 204 },
    });
    render(<CheckRecommendations {...props} canEdit />);

    await user.click(await screen.findByRole("button", { name: "Dismiss PostgreSQL is running" }));
    await user.click(screen.getByRole("button", { name: "Show dismissed (1)" }));
    expect(screen.getByText("Dismissed by alice.")).toBeInTheDocument();
    expect(screen.queryByText(/each with its alert/)).toHaveTextContent("Adds: Service postgresql@16-main.service, Port 5432, each with its alert.");
    await user.click(screen.getByRole("button", { name: "Bring back" }));
    await vi.waitFor(() => expect(sentBodies(fetchMock, "POST /api/servers/srv-1/recommendations/restore")).toEqual([{ key: "share:/mnt/backup" }]));
    expect(sentBodies(fetchMock, "POST /api/servers/srv-1/recommendations/dismiss")).toEqual([{ key: "postgresql" }]);
  });

  it("says why there is nothing, and shows no buttons to viewers", async () => {
    stubFetch({ [ROUTE]: { status: 200, body: { reported_at: null, recommendations: [] } } });
    const { unmount } = render(<CheckRecommendations {...props} osFamily="windows" canEdit />);
    expect(await screen.findByText("This Windows agent has not reported what runs on its server yet. Older agents do not, and update by themselves.")).toBeInTheDocument();
    unmount();

    stubFetch({ [ROUTE]: { status: 200, body: { reported_at: new Date().toISOString(), recommendations: [postgres] } } });
    render(<CheckRecommendations {...props} canEdit={false} />);
    expect(await screen.findByText("PostgreSQL is running")).toBeInTheDocument();
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });
});
