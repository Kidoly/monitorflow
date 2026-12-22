import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { AiSettings, AiSubscriptionStatus } from "@/lib/api";
import { As, customerAdmin, me } from "@/test/admin";
import { stubFetch } from "@/test/fetch";

import { AiSettingsPage, CLAUDE_LOGIN } from "./AiSettings";

vi.mock("next/navigation", () => import("@/test/navigation"));

const globalAdmin = me({ role: "administrator", customer_id: null, site_id: null });
const AI = "/api/settings/ai";
const GITHUB = "https://github.com/Kidoly/monitorflow/releases/latest/download";
const install = {
  status: 200,
  body: { source: "github", custom_url: null, source_from_config: false, custom_url_from_config: false, github_url: GITHUB, central: null },
};

const address = {
  status: 200,
  body: { address: "mf.example", default: "mf.example", names: ["mf.example"], certified: true, upstream_url: "https://mf.example:7443", enroll_url: "https://mf.example:7445" },
};

function settings(overrides: Partial<AiSettings> = {}): AiSettings {
  return {
    enabled: false,
    from_config: false,
    provider: "anthropic",
    has_key: false,
    base_url: null,
    model: "claude-opus-5-5",
    models: [
      { id: "claude-opus-5-5", name: "Claude Opus 5.5", note: "Recommended: the best diagnoses", fit: "recommended" },
      { id: "claude-sonnet-5-5", name: "Claude Sonnet 5.5", note: "Half the price, for most incidents", fit: "half_price" },
      { id: "claude-next", name: "Claude Next", note: "From a newer server" },
    ],
    ...overrides,
  };
}

const ok = (body: AiSettings) => ({ status: 200, body });
/** What the server says to run, here with another container name than the compose install's. */
const LOGIN = "sudo docker exec -it mf-server monitorflow-server claude-login";
const LOGOUT = "sudo docker exec -it mf-server monitorflow-server claude-logout";
const plan = (overrides: Partial<AiSubscriptionStatus> = {}) => ({
  status: 200,
  body: {
    installed: false,
    version: null,
    signed_in: false,
    subscription: false,
    plan: null,
    email: null,
    error: null,
    login_command: LOGIN,
    ...overrides,
  } satisfies AiSubscriptionStatus,
});
const signedIn = plan({ installed: true, version: "2.1.352", signed_in: true, subscription: true, plan: "max", email: "admin@example.com" });
const page = () =>
  render(
    <As user={globalAdmin}>
      <AiSettingsPage />
    </As>,
  );
const sent = (fetchMock: ReturnType<typeof stubFetch>, method: string) =>
  JSON.parse(String(fetchMock.mock.calls.find(([, init]) => init?.method === method)?.[1]?.body));

describe("AiSettingsPage", () => {
  beforeEach(() => vi.unstubAllGlobals());

  it("is for global administrators only", () => {
    render(
      <As user={customerAdmin}>
        <AiSettingsPage />
      </As>,
    );
    expect(screen.getByText("AI setup needs a global administrator")).toBeInTheDocument();
  });

  it("speaks French", async () => {
    setActiveLocale("fr");
    const user = userEvent.setup();
    stubFetch({ [`GET ${AI}`]: ok(settings()) });
    page();
    expect(await screen.findByText("Inactive")).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "IA" })).not.toBeChecked();
    // The model's fit comes from the server as a code: the page words it.
    expect(screen.getByRole("option", { name: "Claude Opus 5.5 · recommandé" })).toBeInTheDocument();
    // The segment already names the vendor: the note says only where the data goes.
    expect(screen.getByText(/^Les incidents sont envoyés à Anthropic, sans les secrets\.$/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Activer l’IA" })).toBeDisabled();
    expect(screen.getByLabelText(/^Clé d’API/)).toBeInTheDocument();
    await user.click(screen.getByRole("radio", { name: "Autre ou local" }));
    expect(screen.getByText(/pour que rien n’en sorte/)).toBeInTheDocument();
    expect(screen.getByText(/un contexte de 32\s000 jetons/)).toBeInTheDocument();
  });

  it("walks through key, test and enable, then shows the command for servers", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      [`GET ${AI}`]: ok(settings()),
      [`POST ${AI}/test`]: [
        { status: 200, body: { ok: false, error: "Anthropic refused this API key." } },
        { status: 200, body: { ok: true, error: null } },
      ],
      [`PUT ${AI}`]: ok(settings({ enabled: true, has_key: true, model: "claude-sonnet-5-5" })),
      "GET /api/settings/agent-install": install,
      "GET /api/settings/public-address": address,
    });
    page();
    expect(await screen.findByRole("switch", { name: "AI" })).not.toBeChecked();
    // Without a key, the switch cannot turn AI on: the form does.
    expect(screen.getByRole("switch", { name: "AI" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Enable AI" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Test" })).toBeDisabled();
    expect(screen.getByRole("option", { name: "Claude Opus 5.5 · recommended" })).toBeInTheDocument();

    await user.type(screen.getByLabelText(/^API key/), "sk-ant-1");
    await user.selectOptions(screen.getByLabelText(/Model/), "claude-sonnet-5-5");
    await user.click(screen.getByRole("button", { name: "Test" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Anthropic refused this API key.");
    await user.click(screen.getByRole("button", { name: "Test" }));
    expect(await screen.findByText("The model answered.")).toBeInTheDocument();
    expect(sent(fetchMock, "POST")).toEqual({ provider: "anthropic", api_key: "sk-ant-1", base_url: null, model: "claude-sonnet-5-5" });

    await user.click(screen.getByRole("button", { name: "Enable AI" }));
    expect(await screen.findByRole("switch", { name: "AI" })).toBeChecked();
    expect(screen.getByText("On")).toBeInTheDocument();
    expect(sent(fetchMock, "PUT")).toEqual({
      provider: "anthropic",
      api_key: "sk-ant-1",
      base_url: null,
      model: "claude-sonnet-5-5",
      enabled: true,
    });
    // The stored key shows as dots; Replace opens the field, empty to keep it.
    expect(screen.queryByPlaceholderText("Saved; leave empty to keep it")).not.toBeInTheDocument();
    expect(screen.getByRole("group", { name: "API key" })).toHaveTextContent("saved");
    await user.click(screen.getByRole("button", { name: "Replace" }));
    expect(screen.getByLabelText(/^API key/)).toHaveValue("");
    expect(screen.getByLabelText(/^API key/)).toHaveAttribute("placeholder", "Saved; leave empty to keep it");
    // AI commands are turned on from each server's page now (ADR-0098).
    expect(await screen.findByText("The AI checks by itself, read only. Its fixes always wait for an approval.")).toBeInTheDocument();
    expect(screen.queryByLabelText("Command that allows AI commands")).not.toBeInTheDocument();
  });

  it("shows where each server stands, with a link to act on it", async () => {
    const server = (id: string, command_kinds: Record<string, string> | null) => ({ id, hostname: `web-${id}`, command_kinds });
    stubFetch({
      [`GET ${AI}`]: ok(settings({ enabled: true, has_key: true })),
      "GET /api/settings/agent-install": install,
      "GET /api/settings/public-address": address,
      "GET /api/servers": {
        status: 200,
        body: {
          servers: [
            server("1", { shell: "accepted" }),
            server("2", { shell: "off" }),
            server("3", null),
            server("4", { shell: "unsupported" }),
            server("5", { apply_updates: "accepted" }),
          ],
          next_cursor: null,
        },
      },
    });
    page();
    expect(await screen.findByText(/of 5 servers accepts AI commands/)).toHaveTextContent(/^1 of 5 servers accepts AI commands$/);
    // The others are behind a button, by what stops them.
    expect(screen.queryByText(/^Off:/)).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "See the 4 that do not" }));
    expect(screen.getByText(/Turn them on for every server at once/)).toBeInTheDocument();
    expect(screen.getByText(/^Off:/)).toHaveTextContent(/web-2$/);
    expect(screen.getByRole("link", { name: "web-2" })).toHaveAttribute("href", expect.stringContaining("id=2&tab=commands"));
    // Not reporting is its own group, even from an agent that reports other kinds.
    expect(screen.getByText(/^Not known yet/)).toHaveTextContent(/web-3, web-5$/);
    expect(screen.getByText(/^Their agent is too old/)).toHaveTextContent(/web-4$/);
  });

  it("turns AI commands on on every server after confirmation, and lists those that cannot", async () => {
    const fetchMock = stubFetch({
      [`GET ${AI}`]: ok(settings({ enabled: true, has_key: true })),
      "GET /api/settings/agent-install": install,
      "GET /api/settings/public-address": address,
      "GET /api/servers": {
        status: 200,
        body: { servers: [{ id: "1", hostname: "web-1", command_kinds: { shell: "off" } }], next_cursor: null },
      },
      "POST /api/remediation/ai-commands": {
        status: 200,
        body: { queued: ["1"], skipped: [{ id: "2", hostname: "db-1", reason: "run the installer there" }] },
      },
    });
    page();
    await userEvent.click(await screen.findByRole("button", { name: "Turn on on every server…" }));
    expect(screen.getByText("Turn AI commands on on every server?")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Turn on for all" }));
    expect(await screen.findByText(/Turning on on 1 server\./)).toBeInTheDocument();
    expect(screen.getByText("db-1: run the installer there")).toBeInTheDocument();
    expect(sent(fetchMock, "POST")).toEqual({ on: true });
    expect(screen.getByRole("button", { name: "Turn off on every server…" })).toBeInTheDocument();
  });

  it("says no server accepts AI commands without listing them all", async () => {
    stubFetch({
      [`GET ${AI}`]: ok(settings({ enabled: true, has_key: true })),
      "GET /api/settings/agent-install": install,
      "GET /api/settings/public-address": address,
      "GET /api/servers": {
        status: 200,
        body: {
          servers: ["1", "2"].map((id) => ({ id, hostname: `web-${id}`, command_kinds: { shell: "off" } })),
          next_cursor: null,
        },
      },
    });
    page();
    expect(await screen.findByText("No server accepts AI commands yet: the AI diagnoses their alerts without running anything.")).toBeInTheDocument();
    expect(screen.queryByText(/^Off:/)).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "web-1" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^See the/ })).not.toBeInTheDocument();
  });

  it("falls back to the server's note for a model it does not know", async () => {
    const user = userEvent.setup();
    stubFetch({ [`GET ${AI}`]: ok(settings()) });
    page();
    await user.selectOptions(await screen.findByLabelText(/Model/), "claude-next");
    expect(screen.getByText("From a newer server")).toBeInTheDocument();
  });

  it("still says where to turn them on when the servers cannot be read", async () => {
    stubFetch({
      [`GET ${AI}`]: ok(settings({ enabled: true, has_key: true })),
      "GET /api/settings/agent-install": install,
      "GET /api/settings/public-address": address,
      "GET /api/servers": { status: 500, body: { error: "database unavailable" } },
    });
    page();
    expect(await screen.findByText(/Its fixes always wait for an approval/)).toBeInTheDocument();
    expect(screen.queryByText(/accepts? AI commands/)).not.toBeInTheDocument();
  });

  it("shows why enabling failed", async () => {
    const user = userEvent.setup();
    stubFetch({
      [`GET ${AI}`]: ok(settings({ has_key: true })),
      [`PUT ${AI}`]: { status: 400, body: { error: "This Anthropic account has no credit left." } },
    });
    page();
    await user.click(await screen.findByRole("button", { name: "Enable AI" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("no credit left");
  });

  it("turns off and removes the key", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      [`GET ${AI}`]: ok(settings({ enabled: true, has_key: true })),
      [`PUT ${AI}`]: ok(settings({ has_key: true })),
      [`DELETE ${AI}`]: ok(settings()),
      "GET /api/settings/agent-install": install,
      "GET /api/settings/public-address": address,
    });
    page();
    await user.click(await screen.findByRole("switch", { name: "AI" }));
    expect(await screen.findByText("Off")).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "AI" })).not.toBeChecked();
    expect(sent(fetchMock, "PUT")).toEqual({
      provider: "anthropic",
      api_key: null,
      base_url: null,
      model: "claude-opus-5-5",
      enabled: false,
    });

    await user.click(screen.getByRole("button", { name: "Remove key" }));
    await user.click(await screen.findByRole("button", { name: "Remove" }));
    expect(await screen.findByPlaceholderText("sk-ant-…")).toBeInTheDocument();
  });

  it("sets the language of diagnoses, the people's by default, also when the configuration sets AI", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      [`GET ${AI}`]: ok(settings({ enabled: true, from_config: true, has_key: true, language: null, effective_language: "fr" })),
      [`PUT ${AI}/language`]: [
        ok(settings({ enabled: true, from_config: true, has_key: true, language: "en", effective_language: "en" })),
        { status: 500, body: { error: "internal", message: "database down" } },
      ],
      "GET /api/servers": { status: 200, body: { servers: [] } },
    });
    page();
    const select = await screen.findByRole("combobox", { name: /^The AI writes its diagnosis and reasons in/ });
    expect(select).toHaveValue("auto");
    expect(screen.getByRole("option", { name: "The language most people use (Français)" })).toBeInTheDocument();
    await user.selectOptions(select, "en");
    expect(sent(fetchMock, "PUT")).toEqual({ language: "en" });
    expect(await screen.findByRole("option", { name: "The language most people use" })).toBeInTheDocument();
    expect(select).toHaveValue("en");
    await user.selectOptions(select, "auto");
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not save the language");
  });

  it("switches check suggestions on alone, off by default even with AI on", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      [`GET ${AI}`]: ok(settings({ enabled: true, from_config: true, has_key: true, check_suggestions: false })),
      [`PUT ${AI}/check-suggestions`]: ok(settings({ enabled: true, from_config: true, has_key: true, check_suggestions: true })),
      "GET /api/servers": { status: 200, body: { servers: [] } },
    });
    page();
    const toggle = await screen.findByRole("switch", { name: "Check suggestions" });
    expect(toggle).not.toBeChecked();
    expect(screen.getByText(/Each ask is one paid request to the provider/)).toBeInTheDocument();
    await user.click(toggle);
    expect(sent(fetchMock, "PUT")).toEqual({ enabled: true });
    await vi.waitFor(() => expect(screen.getByRole("switch", { name: "Check suggestions" })).toBeChecked());
  });

  it("says the configuration takes precedence and offers only the test", async () => {
    const user = userEvent.setup();
    stubFetch({
      [`GET ${AI}`]: ok(settings({ enabled: true, from_config: true, has_key: true, model: "claude-custom" })),
      [`POST ${AI}/test`]: { status: 200, body: { ok: true, error: null } },
      "GET /api/settings/agent-install": install,
      "GET /api/settings/public-address": address,
    });
    page();
    expect(await screen.findByText(/takes precedence over this page/)).toBeInTheDocument();
    // No form to show the model: the configuration's panel names it.
    expect(screen.getByText("Model: claude-custom")).toBeInTheDocument();
    expect(screen.queryByLabelText(/^API key/)).not.toBeInTheDocument();
    // The configuration turns AI on or off, not the switch.
    expect(screen.getByRole("switch", { name: "AI" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "Test" }));
    expect(await screen.findByText("The model answered.")).toBeInTheDocument();
  });

  it("sets up a local model with an address, its listed models and no key", async () => {
    const user = userEvent.setup();
    const LOCAL = "http://ollama.lan:11434/v1";
    const fetchMock = stubFetch({
      [`GET ${AI}`]: ok(settings()),
      [`POST ${AI}/models`]: { status: 200, body: { models: ["llama3.1:8b", "qwen3:8b"], error: null } },
      [`POST ${AI}/test`]: { status: 200, body: { ok: true, error: null } },
      [`PUT ${AI}`]: ok(settings({ enabled: true, provider: "openai_compatible", base_url: LOCAL, model: "llama3.1:8b" })),
      "GET /api/settings/agent-install": install,
      "GET /api/settings/public-address": address,
    });
    page();
    await user.click(await screen.findByRole("radio", { name: "Other or local" }));
    expect(screen.getByText(/nothing leaves it/)).toBeInTheDocument();
    expect(screen.getByText(/Small local models diagnose less well/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Enable AI" })).toBeDisabled();

    await user.type(screen.getByLabelText(/^Address/), LOCAL);
    expect(screen.getByText(/Sent unencrypted over your network/)).toBeInTheDocument();
    await user.tab();
    expect(await screen.findByText("2 models on this server: pick one or type its name.")).toBeInTheDocument();
    // The first listed model fills an empty field.
    expect(screen.getByLabelText(/^Model/)).toHaveValue("llama3.1:8b");
    expect(screen.getByLabelText(/only if the server asks/)).toHaveAttribute("placeholder", "Usually none for a local model");

    await user.click(screen.getByRole("button", { name: "Test" }));
    expect(await screen.findByText("The model answered.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Enable AI" }));
    expect(await screen.findByRole("switch", { name: "AI" })).toBeChecked();
    expect(screen.getByLabelText(/^Model/)).toHaveValue("llama3.1:8b");
    expect(sent(fetchMock, "PUT")).toEqual({
      provider: "openai_compatible",
      api_key: null,
      base_url: LOCAL,
      model: "llama3.1:8b",
      enabled: true,
    });
  });

  it("asks for the key again when a local model's address changes", async () => {
    const user = userEvent.setup();
    const LOCAL = "http://ollama.lan:11434/v1";
    stubFetch({
      [`GET ${AI}`]: ok(settings({ provider: "openai_compatible", has_key: true, base_url: LOCAL, model: "qwen3:8b" })),
      [`POST ${AI}/models`]: { status: 200, body: { models: ["qwen3:8b"], error: null } },
    });
    page();
    expect(await screen.findByRole("group", { name: /only if the server asks/ })).toHaveTextContent("saved");
    const addressField = screen.getByLabelText(/^Address/);
    // A trailing slash is the same address.
    await user.type(addressField, "/");
    expect(screen.getByRole("group", { name: /only if the server asks/ })).toBeInTheDocument();
    await user.clear(addressField);
    await user.type(addressField, "https://elsewhere.example/v1");
    expect(screen.getByLabelText(/only if the server asks/)).toHaveAttribute("placeholder", "Enter it again for the new address");
  });

  it("asks OpenAI for a key, and does not reuse another provider's", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      [`GET ${AI}`]: ok(settings({ has_key: true })),
      [`POST ${AI}/models`]: { status: 200, body: { models: [], error: "OpenAI refused this API key." } },
    });
    page();
    await user.click(await screen.findByRole("radio", { name: "OpenAI" }));
    const key = screen.getByLabelText(/^API key/);
    expect(key).toHaveAttribute("placeholder", "sk-…");
    expect(screen.getByLabelText(/^Model/)).toHaveValue("gpt-5.1");
    expect(screen.getByRole("button", { name: "Enable AI" })).toBeDisabled();
    await user.type(key, "sk-bad");
    await user.tab();
    expect(await screen.findByText(/Could not list the models, type the name instead: OpenAI refused/)).toBeInTheDocument();
    expect(sent(fetchMock, "POST")).toEqual({ provider: "openai", api_key: "sk-bad", base_url: null });
  });

  describe("with a Claude subscription", () => {
    beforeEach(() => vi.useFakeTimers({ shouldAdvanceTime: true }));
    afterEach(() => vi.useRealTimers());

    it("gives the one command until Claude Code is signed in, then tests and enables it", async () => {
      const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
      const fetchMock = stubFetch({
        [`GET ${AI}`]: ok(settings()),
        [`GET ${AI}/subscription`]: [plan(), signedIn],
        [`POST ${AI}/test`]: { status: 200, body: { ok: true, error: null } },
        [`PUT ${AI}`]: ok(settings({ enabled: true, provider: "claude_subscription", model: "claude-sonnet-5-5" })),
        "GET /api/settings/agent-install": install,
        "GET /api/settings/public-address": address,
      });
      const asked = () => fetchMock.mock.calls.filter(([url]) => url === `${AI}/subscription`).length;
      page();
      await user.click(await screen.findByRole("radio", { name: "Claude subscription" }));
      expect(screen.getByText(/counts against your plan's limits/)).toBeInTheDocument();
      expect(await screen.findByText("Claude Code is not on this server yet.")).toBeInTheDocument();
      expect(screen.getByLabelText("Command that installs and signs in Claude Code")).toHaveTextContent(LOGIN);
      expect(screen.getByRole("button", { name: "Copy the command" })).toBeInTheDocument();
      // The sign-in happens in Claude Code, on the server: no key here.
      expect(screen.queryByLabelText(/^API key/)).not.toBeInTheDocument();
      expect(screen.getByRole("button", { name: "Enable AI" })).toBeDisabled();
      expect(screen.getByRole("button", { name: "Test" })).toBeDisabled();

      // The page asks again every 3 s while it waits for the sign-in.
      await act(() => vi.advanceTimersByTimeAsync(3_000));
      expect(await screen.findByText(/as admin@example\.com, Claude Max plan/)).toBeInTheDocument();
      expect(screen.getByText(/Claude Code 2\.1\.352/)).toBeInTheDocument();
      expect(screen.queryByLabelText("Command that installs and signs in Claude Code")).not.toBeInTheDocument();
      expect(screen.getByText(LOGOUT)).toBeInTheDocument();
      // Signed in, it asks at the page's pace only.
      const before = asked();
      await act(() => vi.advanceTimersByTimeAsync(6_000));
      expect(asked()).toBe(before);

      await user.selectOptions(screen.getByLabelText(/Model/), "claude-sonnet-5-5");
      await user.click(screen.getByRole("button", { name: "Test" }));
      expect(await screen.findByText("The model answered.")).toBeInTheDocument();
      expect(sent(fetchMock, "POST")).toEqual({
        provider: "claude_subscription",
        api_key: null,
        base_url: null,
        model: "claude-sonnet-5-5",
      });
      await user.click(screen.getByRole("button", { name: "Enable AI" }));
      expect(await screen.findByRole("switch", { name: "AI" })).toBeChecked();
      expect(sent(fetchMock, "PUT")).toEqual({
        provider: "claude_subscription",
        api_key: null,
        base_url: null,
        model: "claude-sonnet-5-5",
        enabled: true,
      });
    });

    it("says in French when Claude Code uses a Console account rather than a plan", async () => {
      setActiveLocale("fr");
      stubFetch({
        [`GET ${AI}`]: ok(settings({ provider: "claude_subscription" })),
        [`GET ${AI}/subscription`]: plan({ installed: true, signed_in: true, subscription: false, email: "admin@example.com" }),
      });
      page();
      expect(await screen.findByText(/en tant que admin@example\.com/)).toBeInTheDocument();
      expect(screen.getByText(/Connecté avec un compte Anthropic Console/)).toBeInTheDocument();
      expect(screen.getByText(/pour une équipe, utilisez une clé d’API Anthropic/)).toBeInTheDocument();
      expect(screen.getByText(LOGOUT)).toBeInTheDocument();
      // Signed in: the server tests the plan before turning AI on.
      expect(screen.getByRole("button", { name: "Activer l’IA" })).toBeEnabled();
    });

    it("still gives the command when the sign-in cannot be read", async () => {
      stubFetch({
        [`GET ${AI}`]: ok(settings({ provider: "claude_subscription" })),
        [`GET ${AI}/subscription`]: plan({ installed: true, error: "Claude Code did not answer in time." }),
      });
      page();
      expect(await screen.findByText("Could not read Claude Code's sign-in: Claude Code did not answer in time.")).toBeInTheDocument();
      expect(screen.getByLabelText("Command that installs and signs in Claude Code")).toHaveTextContent(LOGIN);
      // Not known to be signed out: Test says what is wrong.
      expect(screen.getByRole("button", { name: "Test" })).toBeEnabled();
    });

    it("gives the compose install's command when the server cannot be asked", async () => {
      stubFetch({
        [`GET ${AI}`]: ok(settings({ provider: "claude_subscription" })),
        [`GET ${AI}/subscription`]: { status: 500, body: { error: "internal", message: "database down" } },
      });
      page();
      expect(await screen.findByText(/^Could not read Claude Code's sign-in/)).toBeInTheDocument();
      expect(screen.getByLabelText("Command that installs and signs in Claude Code")).toHaveTextContent(CLAUDE_LOGIN);
    });

    it("names the plan when the configuration sets it", async () => {
      stubFetch({
        [`GET ${AI}`]: ok(settings({ enabled: true, from_config: true, provider: "claude_subscription" })),
        "GET /api/settings/agent-install": install,
        "GET /api/settings/public-address": address,
      });
      page();
      expect(await screen.findByText("Model: Claude Opus 5.5 through your Claude subscription")).toBeInTheDocument();
    });
  });
});
