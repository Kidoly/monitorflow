import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { REFRESH_MS } from "@/lib/usePolledData";
import { As, me } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { setUrl } from "@/test/navigation";
import { CUSTOMER_ID, INCIDENT_ID, PENDING_ID, pending, scriptRun } from "@/test/remediation";

import { ApprovalQueue } from "./ApprovalQueue";

vi.mock("next/navigation", () => import("@/test/navigation"));

// 20 min 5 s before the fixture's deadline.
const NOW = new Date("2026-10-19T11:39:55Z");
const LIST = "GET /api/remediation/approvals";
const APPROVE = `POST /api/remediation/approvals/${PENDING_ID}/approve`;
const REJECT = `POST /api/remediation/approvals/${PENDING_ID}/reject`;
const list = (...approvals: ReturnType<typeof pending>[]) => ({ status: 200, body: { approvals } });
const decision = (state: "approved" | "rejected", command: string, edited = false) => ({
  status: 200,
  body: { id: PENDING_ID, incident_id: INCIDENT_ID, state, command, edited },
});

const card = (name = "Disk used /var on web-1") => screen.findByRole("article", { name });
const details = async (name?: string) =>
  userEvent.click(within(await card(name)).getByRole("button", { name: "Details" }));
const bodyOf = (fetchMock: ReturnType<typeof stubFetch>, key: string) => {
  const call = fetchMock.mock.calls.find(([url, init]) => `${init?.method ?? "GET"} ${String(url)}` === key);
  return call && JSON.parse(String(call[1]?.body));
};
const SERVERS = "GET /api/servers";
const server = (id: string, shell: string | null) => ({
  id,
  hostname: id,
  customer_id: CUSTOMER_ID,
  site_id: "s1",
  revoked_at: null,
  command_kinds: shell ? { shell } : null,
});

describe("ApprovalQueue", () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.setSystemTime(NOW);
    setUrl("/remediation/approvals/");
  });
  afterEach(() => vi.useRealTimers());

  it("offers no approval for a command the server would refuse, and says how to change that", async () => {
    stubFetch({ [LIST]: list(pending({ shell_acceptance: "off" })) });
    render(<ApprovalQueue />);
    expect(await screen.findByText(/AI commands are off on web-1/)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "How to turn them on" })).toHaveAttribute(
      "href",
      expect.stringContaining("tab=commands"),
    );
    expect(screen.queryByRole("button", { name: "Approve" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Edit" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Reject…" })).toBeInTheDocument();
  });

  it("speaks French when that is the language", async () => {
    setActiveLocale("fr");
    stubFetch({ [LIST]: list(pending()) });
    render(<ApprovalQueue />);
    const item = await card("Disque utilisé /var sur web-1");
    expect(within(item).getByText("Impact faible")).toBeInTheDocument();
    expect(within(item).getByText("L’IA :")).toBeInTheDocument();
    await userEvent.click(within(item).getByRole("button", { name: "Détails" }));
    expect(screen.getByText("Raisonnement de l’IA")).toBeInTheDocument();
    expect(screen.getAllByText("reste 20 min 5 s", { exact: false }).length).toBeGreaterThan(0);
    expect(screen.getByRole("button", { name: "Approuver" })).toBeInTheDocument();
    expect(screen.getByText("Une commande approuvée s’exécute une fois, et la décision va au journal d’audit.")).toBeInTheDocument();
  });

  it("says which shell runs the command", async () => {
    stubFetch({ [LIST]: list(pending({ shell: "powershell", command: "Restart-Service W3SVC" })) });
    render(<ApprovalQueue />);
    await details();
    expect(screen.getByText("Runs in Windows PowerShell, as the agent's account.")).toBeInTheDocument();
  });

  it("says when an old Windows agent cannot run the command", async () => {
    stubFetch({ [LIST]: list(pending({ shell_acceptance: "unsupported", shell: "powershell" })) });
    render(<ApprovalQueue />);
    expect(await screen.findByText(/its agent is too old for AI commands on Windows/)).toBeInTheDocument();
  });

  it("says when the server's system cannot run the command", async () => {
    stubFetch({ [LIST]: list(pending({ shell_acceptance: "unsupported" })) });
    render(<ApprovalQueue />);
    expect(await screen.findByText(/its system does not run AI commands yet/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Approve" })).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "How to turn them on" })).not.toBeInTheDocument();
  });

  it.each([null, undefined, "accepted"])("offers approval when the server said %s", async (shell_acceptance) => {
    stubFetch({ [LIST]: list(pending({ shell_acceptance })) });
    render(<ApprovalQueue />);
    expect(await screen.findByRole("button", { name: "Approve" })).toBeInTheDocument();
  });

  it("shows each waiting command as a card with its tier, command, diagnosis and a deadline counting down", async () => {
    stubFetch({
      [LIST]: list(
        pending({ alert_incident_id: "a1" }),
        pending({ id: "p2", hostname: "db-1", tier: "high_impact", command: "apt-get autoremove -y" }),
      ),
    });
    render(<ApprovalQueue />);
    const first = await card();
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent(/^Approvals 2$/);
    expect(within(first).getByText("Low-impact")).toBeInTheDocument();
    expect(within(first).getByText("journalctl --vacuum-size=500M")).toBeInTheDocument();
    expect(within(first).getByText("journald holds 29 GiB of /var")).toBeInTheDocument();
    expect(within(first).getByRole("link", { name: "web-1" })).toHaveAttribute("href", expect.stringContaining("/servers/"));
    expect(within(first).getByRole("link", { name: "View incident" })).toHaveAttribute("href", expect.stringContaining("a1"));
    expect(within(first).getByText("20 min 5 s left")).toBeInTheDocument();
    const second = await card("Disk used /var on db-1");
    expect(within(second).getByText("High-impact")).toBeInTheDocument();
    expect(within(second).queryByRole("link", { name: "View incident" })).not.toBeInTheDocument();
    await act(() => vi.advanceTimersByTimeAsync(2000));
    expect(within(first).getByText("20 min 3 s left")).toBeInTheDocument();
  });

  it("says when AI is off and how to turn it on", async () => {
    const ai = (enabled: boolean) => ({ status: 200, body: { enabled, from_config: false, has_key: false, model: "m", models: [] } });
    stubFetch({ [LIST]: list(pending()), "GET /api/settings/ai": ai(false) });
    const { unmount } = render(
      <As user={me({ role: "administrator", customer_id: null, site_id: null })}>
        <ApprovalQueue />
      </As>,
    );
    expect(await screen.findByText("AI is off.")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Turn on AI" })).toHaveAttribute("href", "/settings/ai");
    unmount();

    render(
      <As user={me()}>
        <ApprovalQueue />
      </As>,
    );
    expect(await screen.findByText(/A global administrator can turn it on/)).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Turn on AI" })).not.toBeInTheDocument();
  });

  it("says in the checklist of an empty queue that AI is off", async () => {
    const ai = { status: 200, body: { enabled: false, from_config: false, has_key: false, model: "m", models: [] } };
    stubFetch({ [LIST]: list(), "GET /api/settings/ai": ai });
    render(
      <As user={me({ role: "administrator", customer_id: null, site_id: null })}>
        <ApprovalQueue />
      </As>,
    );
    expect(await screen.findByText("AI is off")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Turn on AI" })).toHaveAttribute("href", "/settings/ai");
    expect(screen.queryByText("AI is off.")).not.toBeInTheDocument();
  });

  it("explains an empty queue: nothing to approve, and what has to be true for a command to arrive", async () => {
    stubFetch({ [LIST]: list() });
    render(<ApprovalQueue />);
    expect(await screen.findByText("Nothing to approve")).toBeInTheDocument();
    expect(screen.getByText("No command is waiting for your approval.")).toBeInTheDocument();
    expect(screen.getByText("AI commands that change a server wait here for your approval.")).toBeInTheDocument();
    const ready = screen.getByRole("region", { name: "For the AI to propose commands" });
    expect(within(ready).getByText("High impact: always held for approval")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "See what the AI did" })).toHaveAttribute(
      "href",
      expect.stringMatching(/^\/remediation\/audit\/?$/),
    );
    expect(screen.getByRole("link", { name: "Open incidents" })).toBeInTheDocument();
    expect(screen.queryByRole("radiogroup")).not.toBeInTheDocument();
  });

  it("counts the servers that accept AI commands, and links a global administrator to the others", async () => {
    stubFetch({
      [LIST]: list(),
      [SERVERS]: { status: 200, body: { servers: [server("a", "accepted"), server("b", "off"), server("c", null)] } },
    });
    const { unmount } = render(
      <As user={me({ role: "administrator", customer_id: null, site_id: null })}>
        <ApprovalQueue />
      </As>,
    );
    expect(await screen.findByText("1 of 3 servers accepts AI commands")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Allow on the others…" })).toHaveAttribute(
      "href",
      expect.stringMatching(/^\/settings\/ai\/?#ai-commands$/),
    );
    unmount();
    render(
      <As user={me({ role: "administrator", customer_id: CUSTOMER_ID, site_id: null })}>
        <ApprovalQueue />
      </As>,
    );
    expect(await screen.findByText("1 of 3 servers accepts AI commands")).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Allow on the others…" })).not.toBeInTheDocument();
    expect(screen.getByText("From the Commands tab of each server.")).toBeInTheDocument();
  });

  it("says when every server accepts AI commands", async () => {
    stubFetch({ [LIST]: list(), [SERVERS]: { status: 200, body: { servers: [server("a", "accepted")] } } });
    render(<ApprovalQueue />);
    expect(await screen.findByText("Every server accepts AI commands")).toBeInTheDocument();
  });

  it("explains an empty queue in French", async () => {
    setActiveLocale("fr");
    stubFetch({ [LIST]: list(), [SERVERS]: { status: 200, body: { servers: [server("a", "accepted"), server("b", "off")] } } });
    render(<ApprovalQueue />);
    expect(await screen.findByText("Rien à approuver")).toBeInTheDocument();
    expect(screen.getByText("Pour que l’IA puisse proposer des commandes")).toBeInTheDocument();
    expect(await screen.findByText("1 serveur sur 2 accepte les commandes IA")).toBeInTheDocument();
    expect(screen.getByText("Impact élevé : toujours soumis à approbation")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Voir ce qu’a fait l’IA" })).toBeInTheDocument();
  });

  it("says nothing about AI while it is on", async () => {
    stubFetch({
      [LIST]: list(pending()),
      "GET /api/settings/ai": { status: 200, body: { enabled: true, from_config: false, has_key: true, model: "m", models: [] } },
    });
    render(<ApprovalQueue />);
    expect(await card()).toBeInTheDocument();
    expect(screen.queryByText("AI is off.")).not.toBeInTheDocument();
  });

  it("shows the AI's reasoning, the rule and the rollback under Details, and tags a limited rollback", async () => {
    stubFetch({ [LIST]: list(pending()) });
    render(<ApprovalQueue />);
    const item = await card();
    expect(within(item).getByText("Rollback limited")).toBeInTheDocument();
    expect(screen.queryByText(/Generated text, untrusted/)).not.toBeInTheDocument();
    await details();
    expect(within(item).getByRole("button", { name: "Hide details" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText("Vacuuming archived journals frees about 28 GiB.")).toBeInTheDocument();
    expect(screen.getByText(/Generated text, untrusted/)).toBeInTheDocument();
    expect(screen.getByText(/low\.journal-vacuum · vacuums the systemd journal/)).toBeInTheDocument();
    expect(screen.getByText("No snapshot before this change: the server is not mapped to a Proxmox VM.", { exact: false })).toBeInTheDocument();
    expect(screen.getByText(/^Step 3 of 10 · paris/)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Audit log of this incident" })).toHaveAttribute(
      "href",
      expect.stringMatching(new RegExp(`^/remediation/audit/?\\?incident=${INCIDENT_ID}$`)),
    );
  });

  it("does not warn when the server is snapshotted first", async () => {
    stubFetch({ [LIST]: list(pending({ snapshots: { available: true, reason: null } })) });
    render(<ApprovalQueue />);
    await details();
    expect(screen.queryByText("Rollback limited")).not.toBeInTheDocument();
    expect(screen.getByText(/A Proxmox snapshot of the VM is taken/)).toBeInTheDocument();
  });

  it("approves as proposed and refreshes the queue", async () => {
    const fetchMock = stubFetch({
      [LIST]: [list(pending()), list()],
      [APPROVE]: decision("approved", "journalctl --vacuum-size=500M"),
    });
    render(<ApprovalQueue />);
    await userEvent.click(await screen.findByRole("button", { name: "Approve" }));
    expect(await screen.findByText(/Approved journalctl --vacuum-size=500M on web-1\. The incident resumes/)).toBeInTheDocument();
    expect(bodyOf(fetchMock, APPROVE)).toEqual({});
    expect(await screen.findByText("Nothing to approve")).toBeInTheDocument();
  });

  it("approves an edited command", async () => {
    const fetchMock = stubFetch({
      [LIST]: [list(pending()), list()],
      [APPROVE]: decision("approved", "journalctl --vacuum-size=1G", true),
    });
    render(<ApprovalQueue />);
    await userEvent.click(await screen.findByRole("button", { name: "Edit" }));
    const box = screen.getByRole("textbox", { name: "Edited command" });
    expect(box).toHaveValue("journalctl --vacuum-size=500M");
    await userEvent.clear(box);
    expect(screen.getByRole("button", { name: "Approve edited command" })).toBeDisabled();
    await userEvent.type(box, "journalctl --vacuum-size=1G");
    await userEvent.click(screen.getByRole("button", { name: "Approve edited command" }));
    expect(await screen.findByText(/Approved the edited command journalctl --vacuum-size=1G on web-1/)).toBeInTheDocument();
    expect(bodyOf(fetchMock, APPROVE)).toEqual({ command: "journalctl --vacuum-size=1G" });
  });

  it("rejects with a reason only", async () => {
    const fetchMock = stubFetch({
      [LIST]: [list(pending()), list()],
      [REJECT]: decision("rejected", "journalctl --vacuum-size=500M"),
    });
    render(<ApprovalQueue />);
    await userEvent.click(await screen.findByRole("button", { name: "Reject…" }));
    expect(screen.getByText(/sent to the AI provider\. Do not include secrets/)).toBeInTheDocument();
    const submit = screen.getByRole("button", { name: "Reject command" });
    expect(submit).toBeDisabled();
    await userEvent.type(screen.getByRole("textbox", { name: "Reason" }), "  keep the logs for the audit  ");
    await userEvent.click(submit);
    expect(await screen.findByText(/Rejected journalctl --vacuum-size=500M on web-1\. The AI gets the reason/)).toBeInTheDocument();
    expect(bodyOf(fetchMock, REJECT)).toEqual({ reason: "keep the logs for the audit" });
  });

  it("says when someone decided first", async () => {
    stubFetch({
      [LIST]: [list(pending()), list()],
      [APPROVE]: { status: 409, body: { error: "the command is no longer pending" } },
    });
    render(<ApprovalQueue />);
    await userEvent.click(await screen.findByRole("button", { name: "Approve" }));
    expect(
      await screen.findByText("Not recorded for web-1: the command is no longer pending. The queue has been refreshed."),
    ).toBeInTheDocument();
    expect(await screen.findByText("Nothing to approve")).toBeInTheDocument();
  });

  it("keeps the card with the error when a decision fails otherwise", async () => {
    stubFetch({ [LIST]: list(pending()), [APPROVE]: { status: 500, body: { error: "internal error" } } });
    render(<ApprovalQueue />);
    await userEvent.click(await screen.findByRole("button", { name: "Approve" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("could not handle the request");
    expect(screen.getByRole("button", { name: "Approve" })).toBeEnabled();
  });

  it("offers only what the user's role allows", async () => {
    stubFetch({
      [LIST]: list(
        pending({ tier: "high_impact", can_approve: false }),
        pending({ id: "p2", hostname: "db-1", can_approve: false, can_reject: false }),
      ),
    });
    render(<ApprovalQueue />);
    const first = await card();
    expect(within(first).queryByRole("button", { name: "Approve" })).not.toBeInTheDocument();
    expect(within(first).queryByRole("button", { name: "Edit" })).not.toBeInTheDocument();
    expect(within(first).getByRole("button", { name: "Reject…" })).toBeInTheDocument();
    expect(within(first).getByText("Only an administrator can approve a high-impact command.")).toBeInTheDocument();
    const second = await card("Disk used /var on db-1");
    expect(within(second).queryByRole("button", { name: "Reject…" })).not.toBeInTheDocument();
    expect(within(second).getByText("Your role can read this command but not decide on it.")).toBeInTheDocument();
  });

  it("stops offering decisions once the deadline passed", async () => {
    stubFetch({ [LIST]: list(pending({ deadline: "2026-10-19T11:39:00Z" })) });
    render(<ApprovalQueue />);
    const item = await card();
    expect(within(item).getByText("Passed")).toBeInTheDocument();
    expect(within(item).queryByRole("button", { name: "Approve" })).not.toBeInTheDocument();
    await details();
    expect(screen.getByText("Passed: the incident escalates to a human.")).toBeInTheDocument();
  });

  it("filters by tier and scope", async () => {
    setUrl(`/remediation/approvals/?customer=${CUSTOMER_ID}&tier=high_impact`);
    stubFetch({
      [LIST]: list(
        pending(),
        pending({ id: "p2", hostname: "db-1", tier: "high_impact" }),
        pending({ id: "p3", hostname: "mail-1", tier: "high_impact", customer_id: "c2" }),
      ),
    });
    render(<ApprovalQueue />);
    expect(await card("Disk used /var on db-1")).toBeInTheDocument();
    expect(screen.getAllByRole("article")).toHaveLength(1);
    expect(screen.getByRole("radio", { name: "High impact" })).toBeChecked();
    // The sidebar links the audit log: the header does not repeat it.
    expect(screen.queryByRole("link", { name: "Audit log" })).not.toBeInTheDocument();
  });

  it("says when no command of the chosen tier waits", async () => {
    setUrl("/remediation/approvals/?tier=high_impact");
    stubFetch({ [LIST]: list(pending()) });
    render(<ApprovalQueue />);
    expect(await screen.findByText("No command of this tier is waiting.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Clear filters" })).toBeInTheDocument();
  });

  it("shows script runs waiting for a decision as cards too, counted in the title", async () => {
    stubFetch({
      [LIST]: list(pending()),
      "GET /api/remediation/script-runs?state=awaiting_approval": { status: 200, body: { runs: [scriptRun()] } },
    });
    render(<ApprovalQueue />);
    const run = await card("clear-cache v2");
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent(/^Approvals 2$/);
    expect(within(run).getByText("High-impact")).toBeInTheDocument();
    expect(within(run).getByRole("button", { name: "Approve" })).toBeInTheDocument();
    expect(within(run).getByRole("link", { name: "View run" })).toHaveAttribute("href", expect.stringContaining("r1"));
  });

  it("shows a load error, then the queue", async () => {
    stubFetch({ [LIST]: [{ status: 500, body: { error: "internal error" } }, list(pending())] });
    render(<ApprovalQueue />);
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not load the approval queue");
    await act(() => vi.advanceTimersByTimeAsync(REFRESH_MS));
    expect(await card()).toBeInTheDocument();
  });
});
