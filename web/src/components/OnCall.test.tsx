import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { Contact, OnCallSchedule, OnCallTurn } from "@/lib/api";
import { formatWhen } from "@/lib/onCall";
import { As, customerAdmin, me } from "@/test/admin";
import { stubFetch } from "@/test/fetch";

import { OnCallPage } from "./OnCall";

vi.mock("next/navigation", () => import("@/test/navigation"));

const HOUR = 3_600_000;
/** Read once: turns that start together must have the very same start. */
const NOW = Date.now();
const at = (hours: number) => new Date(NOW + hours * HOUR).toISOString();

function turn(username: string | null, from: number, to: number, overrides: Partial<OnCallTurn> = {}): OnCallTurn {
  return { seat: 0, starts_at: at(from), ends_at: at(to), user_id: username && `id-${username}`, username, override_id: null, problem: null, ...overrides };
}

const NOW_TURN = turn("alice", -24, 144);
const NEXT_TURN = turn("bob", 144, 312);

function schedule(overrides: Partial<OnCallSchedule> = {}): OnCallSchedule {
  const turns = [NOW_TURN, NEXT_TURN];
  return {
    id: "s1",
    name: "Ops",
    customer_id: "c1",
    customer_name: "acme",
    site_id: null,
    site_name: null,
    time_zone: "Europe/Paris",
    rotation: "weekly",
    handoff_time: "09:00",
    handoff_day: 1,
    members: [
      { user_id: "id-alice", username: "alice", problem: null },
      { user_id: "id-bob", username: "bob", problem: null },
    ],
    people_per_turn: 1,
    follow_up_only: false,
    overrides: [],
    now: NOW_TURN,
    next: NEXT_TURN,
    now_all: [NOW_TURN],
    next_all: [NEXT_TURN],
    turns,
    fallback: ["boss"],
    mail_host: "smtp.example.com",
    can_manage: true,
    ...overrides,
  };
}

const contact: Contact = {
  email: "alice@example.com",
  kind: null,
  settings: null,
  has_secret: false,
  last_sent_at: null,
  last_error: null,
  last_error_at: null,
};
const noContact: Contact = { ...contact, email: null };
const bodyOf = (call: Parameters<typeof fetch> | undefined) => JSON.parse(String(call?.[1]?.body)) as Record<string, unknown>;
const people = {
  status: 200,
  body: {
    people: [
      { id: "id-alice", username: "alice", has_contact: true },
      { id: "id-bob", username: "bob", has_contact: true },
      { id: "id-carol", username: "carol", has_contact: false },
    ],
  },
};

describe("OnCallPage", () => {
  it("says who is on call now and next, in plain words", async () => {
    stubFetch({
      "GET /api/on-call/schedules": { status: 200, body: { schedules: [schedule()] } },
      "GET /api/on-call/contact": { status: 200, body: contact },
    });
    render(
      <As user={customerAdmin}>
        <OnCallPage />
      </As>,
    );
    const card = await screen.findByRole("region", { name: "Ops" });
    expect(within(card).getByText("All of acme · Hands off every Monday at 09:00, Europe/Paris time")).toBeInTheDocument();
    expect(within(card).getByText("On call now").nextSibling).toHaveTextContent("alice");
    expect(within(card).getByText("Next").nextSibling).toHaveTextContent("bob");
    expect(within(card).getByText(`from ${formatWhen(new Date(NEXT_TURN.starts_at))}`)).toBeInTheDocument();
    const turns = within(card).getByRole("list", { name: "Coming weeks of Ops" });
    expect(within(turns).getAllByRole("listitem")).toHaveLength(2);
    expect(within(turns).getAllByRole("listitem")[0]).toHaveTextContent(new RegExp(`^Now → ${formatWhen(new Date(NOW_TURN.ends_at))}alice`));
    expect(within(card).getByRole("group", { name: "The next two weeks of Ops" })).toHaveTextContent(/alice · .+ → .+bob · /);
    expect(within(card).queryByText(/nobody can be told/)).not.toBeInTheDocument();
    // The banner says it first, and nothing is left to set up.
    const now = screen.getByRole("region", { name: "On call now" });
    expect(now).toHaveTextContent(`On call nowaliceUntil ${formatWhen(new Date(NOW_TURN.ends_at))}.`);
    expect(screen.queryByRole("region", { name: "Getting started" })).not.toBeInTheDocument();
    expect(screen.getByLabelText("Email")).toHaveValue("alice@example.com");
    expect(screen.getByText("By alice@example.com.")).toBeInTheDocument();
  });

  it("speaks French when that is the language", async () => {
    setActiveLocale("fr");
    stubFetch({
      "GET /api/on-call/schedules": { status: 200, body: { schedules: [schedule()] } },
      "GET /api/on-call/contact": { status: 200, body: contact },
    });
    render(
      <As user={customerAdmin}>
        <OnCallPage />
      </As>,
    );
    const card = await screen.findByRole("region", { name: "Ops" });
    expect(within(card).getByText("Tout acme · Relève chaque lundi à 09:00, fuseau Europe/Paris")).toBeInTheDocument();
    expect(within(card).getByText("D’astreinte maintenant").nextSibling).toHaveTextContent("alice");
    const turns = within(card).getByRole("list", { name: "Semaines à venir de Ops" });
    expect(within(turns).getAllByRole("listitem")[0]).toHaveTextContent(/^Maintenant → /);
    expect(screen.getByText("Qui est prévenu en personne quand une alerte tombe, et qui prend le relais.")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Astreinte" })).toBeInTheDocument();
    expect(screen.getByText("Comment vous joindre")).toBeInTheDocument();
  });

  it("shows gaps before they happen, and who is told instead", async () => {
    const gap = turn("bob", 144, 312, { problem: "no_contact" });
    stubFetch({
      "GET /api/on-call/schedules": { status: 200, body: { schedules: [schedule({ turns: [turn("alice", -24, 144), gap], next: gap })] } },
      "GET /api/on-call/contact": { status: 200, body: contact },
    });
    render(
      <As user={customerAdmin}>
        <OnCallPage />
      </As>,
    );
    const banner = await screen.findByText(/nobody can be told in person/);
    expect(banner.parentElement).toHaveTextContent(
      "bob has not added an email address or a chat. During this gap, boss is told instead.",
    );
    expect(screen.getByText(/Gap: bob has not added/)).toBeInTheDocument();
  });

  it("puts someone else on call for a turn in a few clicks", async () => {
    const fetchMock = stubFetch({
      "GET /api/on-call/schedules": { status: 200, body: { schedules: [schedule()] } },
      "GET /api/on-call/contact": { status: 200, body: contact },
      "GET /api/on-call/people?customer_id=c1": people,
      "POST /api/on-call/schedules/s1/overrides": { status: 201, body: schedule() },
    });
    render(
      <As user={customerAdmin}>
        <OnCallPage />
      </As>,
    );
    const next = NEXT_TURN;
    await userEvent.click(await screen.findByRole("button", { name: `Someone else covers bob from ${formatWhen(new Date(next.starts_at))}` }));
    const form = screen.getByRole("form", { name: "Someone else covers" });
    expect(within(form).getByText("Instead of bob.")).toBeInTheDocument();
    // Bob is not offered to cover himself.
    await screen.findByRole("option", { name: "carol" });
    expect(within(form).queryByRole("option", { name: "bob" })).not.toBeInTheDocument();
    await userEvent.selectOptions(within(form).getByLabelText(/Who covers/), "alice");
    await userEvent.click(within(form).getByRole("button", { name: "Cover" }));
    const body = bodyOf(fetchMock.mock.calls.find((c) => c[1]?.method === "POST"));
    expect(body.user_id).toBe("id-alice");
    // The turn's own period, to the minute.
    expect(Math.abs(Date.parse(String(body.starts_at)) - Date.parse(next.starts_at))).toBeLessThan(60_000);
    expect(Math.abs(Date.parse(String(body.ends_at)) - Date.parse(next.ends_at))).toBeLessThan(60_000);
  });

  it("creates a schedule with people in turn", async () => {
    const fetchMock = stubFetch({
      "GET /api/on-call/schedules": { status: 200, body: { schedules: [] } },
      "GET /api/on-call/contact": { status: 200, body: contact },
      "GET /api/customers": { status: 200, body: { customers: [{ id: "c1", name: "acme", site_count: 1 }] } },
      "GET /api/sites": { status: 200, body: { sites: [{ id: "site-1", name: "paris", customer_id: "c1", customer_name: "acme", server_count: 1 }] } },
      "GET /api/on-call/people?customer_id=c1": people,
      "POST /api/on-call/schedules": { status: 201, body: schedule() },
    });
    render(
      <As user={customerAdmin}>
        <OnCallPage />
      </As>,
    );
    // The intro just above already says alerts go to the channels besides.
    expect(await screen.findByText("No schedule. Here is what a simple schedule of your 3 users taking turns would look like.")).toBeInTheDocument();
    expect(screen.queryByText(/Times are shown in your time zone/)).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "New schedule" }));
    const form = screen.getByRole("form", { name: "New schedule" });
    // The legend and the Add someone field say it: no third sentence.
    expect(within(form).queryByText(/Nobody yet/)).toBeNull();
    expect(within(form).getByText("The first person is on call from now.")).toBeInTheDocument();
    await userEvent.selectOptions(within(form).getByLabelText(/On call for/), "All of acme");
    await screen.findByRole("option", { name: "bob" });
    await userEvent.selectOptions(within(form).getByLabelText("Add someone"), "bob");
    await userEvent.selectOptions(within(form).getByLabelText("Add someone"), "carol (no email or chat yet)");
    expect(within(form).getByText(/carol has not said how to reach them/)).toBeInTheDocument();
    await userEvent.click(within(form).getByRole("button", { name: "Move carol up" }));
    await userEvent.selectOptions(within(form).getByLabelText("On"), "Friday");
    await userEvent.click(within(form).getByRole("button", { name: "Create schedule" }));
    const body = bodyOf(fetchMock.mock.calls.find((c) => c[1]?.method === "POST"));
    expect(body).toMatchObject({
      customer_id: "c1",
      site_id: null,
      rotation: "weekly",
      handoff_day: 5,
      handoff_time: "09:00",
      members: ["id-carol", "id-bob"],
      people_per_turn: 1,
      follow_up_only: false,
    });
    expect(typeof body.time_zone).toBe("string");
  });

  it("makes a second level told only when nobody acknowledges, and adds its step", async () => {
    const second = schedule({ id: "s2", name: "Second level", follow_up_only: true });
    const administrators = { after_minutes: 15, on_call: [], users: [], channels: [], administrators: true };
    const fetchMock = stubFetch({
      "GET /api/on-call/schedules": { status: 200, body: { schedules: [second] } },
      "GET /api/on-call/contact": { status: 200, body: contact },
      "GET /api/follow-up/policies": {
        status: 200,
        body: { policies: [], default_steps: [administrators], schedules: [{ id: "s2", name: "Second level", customer_id: "c1", site_id: null }], channels: [] },
      },
      "PUT /api/follow-up/policies": { status: 200, body: {} },
    });
    render(
      <As user={customerAdmin}>
        <OnCallPage />
      </As>,
    );
    const card = await screen.findByRole("region", { name: "Second level" });
    expect(within(card).getByText(/Only for follow-ups/)).toBeInTheDocument();
    expect(await within(card).findByText("Nobody on it is told yet.")).toBeInTheDocument();
    await userEvent.click(within(card).getByRole("button", { name: "Tell them after 15 minutes" }));
    const body = bodyOf(fetchMock.mock.calls.find((c) => c[1]?.method === "PUT"));
    // The place had the default: the administrators still come after.
    expect(body).toEqual({
      customer_id: "c1",
      site_id: null,
      steps: [{ after_minutes: 15, on_call: ["s2"], users: [], channels: [], administrators: false }, administrators],
    });
  });

  it("says which step tells a second level", async () => {
    const second = schedule({ id: "s2", name: "Second level", follow_up_only: true });
    const step = { after_minutes: 10, on_call: [{ id: "s2", name: "Second level" }], users: [], channels: [], administrators: false };
    const policy = { id: "p1", customer_id: "c1", customer_name: "acme", site_id: null, site_name: null, steps: [{ ...step, on_call: [] }, step], updated_at: at(-1) };
    stubFetch({
      "GET /api/on-call/schedules": { status: 200, body: { schedules: [second] } },
      "GET /api/on-call/contact": { status: 200, body: contact },
      "GET /api/follow-up/policies": { status: 200, body: { policies: [policy], default_steps: [], schedules: [], channels: [] } },
    });
    render(
      <As user={customerAdmin}>
        <OnCallPage />
      </As>,
    );
    const card = await screen.findByRole("region", { name: "Second level" });
    expect(await within(card).findByText("Told after 20 minutes without acknowledgement: step 2 of the follow-up of acme.")).toBeInTheDocument();
  });

  it("puts several people on call at once and covers one of them", async () => {
    const bob = turn("bob", -24, 144, { seat: 1 });
    const carol = turn("carol", 144, 312);
    const dan = turn("dan", 144, 312, { seat: 1 });
    const pair = schedule({
      people_per_turn: 2,
      members: ["alice", "bob", "carol", "dan"].map((n) => ({ user_id: `id-${n}`, username: n, problem: null })),
      now_all: [NOW_TURN, bob],
      next_all: [carol, dan],
      next: carol,
      turns: [NOW_TURN, bob, carol, dan],
    });
    const fetchMock = stubFetch({
      "GET /api/on-call/schedules": { status: 200, body: { schedules: [pair] } },
      "GET /api/on-call/contact": { status: 200, body: contact },
      "GET /api/on-call/people?customer_id=c1": people,
      "POST /api/on-call/schedules/s1/overrides": { status: 201, body: pair },
      "PUT /api/on-call/schedules/s1": { status: 200, body: pair },
      "GET /api/customers": { status: 200, body: { customers: [{ id: "c1", name: "acme", site_count: 1 }] } },
      "GET /api/sites": { status: 200, body: { sites: [] } },
    });
    render(
      <As user={customerAdmin}>
        <OnCallPage />
      </As>,
    );
    const card = await screen.findByRole("region", { name: "Ops" });
    expect(within(card).getByText(/2 people at once/)).toBeInTheDocument();
    expect(within(card).getByText("On call now").nextSibling).toHaveTextContent("alice and bob");
    expect(within(card).getByText("Next").nextSibling).toHaveTextContent("carol and dan");

    // Covering without a turn asks whose place.
    await userEvent.click(within(card).getByRole("button", { name: "Someone else covers…" }));
    const form = screen.getByRole("form", { name: "Someone else covers" });
    await userEvent.selectOptions(within(form).getByLabelText("In the place of"), "bob");
    await screen.findByRole("option", { name: "carol" });
    await userEvent.selectOptions(within(form).getByLabelText(/Who covers/), "carol");
    await userEvent.click(within(form).getByRole("button", { name: "Cover" }));
    const cover = bodyOf(fetchMock.mock.calls.find((c) => c[1]?.method === "POST"));
    expect(cover).toMatchObject({ user_id: "id-carol", seat: 1 });

    // The form keeps the number and says how turns go.
    await userEvent.click(await within(card).findByRole("button", { name: "Edit" }));
    const edit = await screen.findByRole("form", { name: "Edit Ops" });
    expect(within(edit).getByLabelText(/^On call at once/)).toHaveValue("2");
    expect(within(edit).getByText(/alice and bob first, then the next 2/)).toBeInTheDocument();
    await userEvent.selectOptions(within(edit).getByLabelText(/^On call at once/), "3");
    await userEvent.click(within(edit).getByRole("button", { name: "Save" }));
    const saved = bodyOf(fetchMock.mock.calls.find((c) => c[1]?.method === "PUT"));
    expect(saved.people_per_turn).toBe(3);
  });

  it("says nobody is on call yet, and makes the rotation it shows in one click", async () => {
    const fetchMock = stubFetch({
      "GET /api/on-call/schedules": { status: 200, body: { schedules: [] } },
      "GET /api/on-call/contact": { status: 200, body: contact },
      "GET /api/customers": { status: 200, body: { customers: [{ id: "c1", name: "acme", site_count: 1 }] } },
      "GET /api/sites": { status: 200, body: { sites: [] } },
      "GET /api/on-call/people?customer_id=c1": people,
      "GET /api/follow-up/policies": {
        status: 200,
        body: { policies: [], default_steps: [{ after_minutes: 15, on_call: [], users: [], channels: [], administrators: true }], schedules: [], channels: [] },
      },
      "POST /api/on-call/schedules": { status: 201, body: schedule() },
    });
    render(
      <As user={customerAdmin}>
        <OnCallPage />
      </As>,
    );
    const now = await screen.findByRole("region", { name: "On call now" });
    await vi.waitFor(() =>
      expect(now).toHaveTextContent(
        "NobodyA critical alert reaches nobody in person, only the channels. The administrators are told after 15 minutes, if nobody acknowledges.",
      ),
    );
    expect(within(now).getByRole("link", { name: "Create a schedule" })).toHaveAttribute("href", "#planning");
    const steps = screen.getByRole("list", { name: "Steps to set up on call" });
    expect(within(steps).getAllByRole("listitem").map((step) => step.textContent)).toEqual([
      "1Done: How you are reachedBy alice@example.com.Done",
      "2To do: A scheduleWho is on call, and when it hands off.To do",
      "3Done: The follow-upThe default is on.Default",
    ]);
    const planning = await screen.findByRole("region", { name: "Schedule" });
    expect(await within(planning).findByRole("group", { name: "Preview" })).toHaveTextContent(/alice · .+ → Mon 09:00bob · Mon 09:00 → Mon 09:00/);
    // The follow-up starts from the default: the alert, then the administrators.
    const chain = await screen.findByRole("list", { name: "Steps of Default" });
    expect(within(chain).getAllByRole("listitem").map((step) => step.textContent)).toEqual([
      "Critical alertRight awayThe person on call and the channels",
      "→Without acknowledgementAfter 15 minutesthe administrators of the place",
      "→+ Add a step",
    ]);
    await userEvent.click(within(planning).getByRole("button", { name: "Create this schedule" }));
    const body = bodyOf(fetchMock.mock.calls.find((c) => c[1]?.method === "POST"));
    expect(body).toMatchObject({
      name: "All of acme",
      customer_id: "c1",
      site_id: null,
      rotation: "weekly",
      handoff_day: 1,
      handoff_time: "09:00",
      members: ["id-alice", "id-bob", "id-carol"],
      people_per_turn: 1,
      follow_up_only: false,
    });
  });

  it("lets a member look without managing, and asks how to reach them", async () => {
    const fetchMock = stubFetch({
      "GET /api/on-call/schedules": { status: 200, body: { schedules: [schedule({ can_manage: false, fallback: [], mail_host: null })] } },
      "GET /api/on-call/contact": { status: 200, body: noContact },
      "PUT /api/on-call/contact": { status: 200, body: contact },
    });
    render(
      <As user={me({ role: "operator", customer_id: "c1", site_id: null })}>
        <OnCallPage />
      </As>,
    );
    const card = await screen.findByRole("region", { name: "Ops" });
    expect(within(card).queryByRole("button", { name: /Cover|Edit|Delete/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "New schedule" })).not.toBeInTheDocument();
    expect(screen.getByText("When you are on call, alerts come to you here, besides the team's channels.")).toBeInTheDocument();
    // What is left to set up, the email first.
    const steps = screen.getByRole("list", { name: "Steps to set up on call" });
    expect(within(steps).getAllByRole("listitem").map((step) => step.textContent)).toEqual([
      "1To do: How you are reachedYour email address is not set.To do",
      "2Done: A schedule1 schedule.Done",
    ]);
    expect(screen.getByRole("button", { name: "Send a test alert" })).toBeDisabled();
    await userEvent.type(screen.getByLabelText("Email"), "alice@example.com");
    const also = screen.getByRole("group", { name: "Also by" });
    expect(within(also).getByRole("link", { name: /^Phone/ })).toHaveAttribute("href", expect.stringMatching(/^\/mobile\//));
    await userEvent.click(within(also).getByRole("button", { name: "Slack" }));
    expect(within(also).getByRole("button", { name: "Slack" })).toHaveAttribute("aria-pressed", "true");
    await userEvent.type(screen.getByLabelText(/Slack webhook URL/), "https://hooks.slack.com/services/T/B/X");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    const body = bodyOf(fetchMock.mock.calls.find((c) => c[1]?.method === "PUT"));
    expect(body).toEqual({
      email: "alice@example.com",
      kind: "slack",
      settings: {},
      secret: "https://hooks.slack.com/services/T/B/X",
    });
    expect(await screen.findByText("Saved.")).toBeInTheDocument();
  });

  it("no longer says someone cannot be told once they saved their email", async () => {
    const untold = turn("alice", -24, 144, { problem: "no_contact" });
    stubFetch({
      "GET /api/on-call/schedules": [
        { status: 200, body: { schedules: [schedule({ now: untold, now_all: [untold], turns: [untold, NEXT_TURN] })] } },
        { status: 200, body: { schedules: [schedule()] } },
      ],
      "GET /api/on-call/contact": [
        { status: 200, body: noContact },
        { status: 200, body: contact },
      ],
      "PUT /api/on-call/contact": { status: 200, body: contact },
    });
    render(
      <As user={me({ role: "operator", customer_id: "c1", site_id: null })}>
        <OnCallPage />
      </As>,
    );
    expect((await screen.findAllByText(/has not added an email address or a chat/)).length).toBeGreaterThan(0);
    await userEvent.type(screen.getByLabelText("Email"), "alice@example.com");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Saved.")).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByText(/has not added an email address or a chat/)).not.toBeInTheDocument());
  });

  it("says in French why a test alert did not leave", async () => {
    setActiveLocale("fr");
    stubFetch({
      "GET /api/on-call/schedules": { status: 200, body: { schedules: [schedule()] } },
      "GET /api/on-call/contact": { status: 200, body: contact },
      "POST /api/on-call/contact/test": {
        status: 200,
        body: {
          results: [
            {
              kind: "email",
              ok: false,
              error: "No email channel can send it yet. An administrator adds one under Notifications; its mail server also writes to people on call.",
            },
          ],
        },
      },
    });
    render(
      <As user={me({ role: "operator", customer_id: "c1", site_id: null })}>
        <OnCallPage />
      </As>,
    );
    await userEvent.click(await screen.findByRole("button", { name: "Envoyer une alerte de test" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Aucun canal e-mail ne peut encore l’envoyer.");
  });
});
