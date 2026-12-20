import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { stubFetch } from "@/test/fetch";

import type { RemediationIncidentEvent } from "@/lib/api";

import { AiMessageBox, useAiMessage } from "./AiMessageBox";

function Box({ onSent }: { onSent: (event: RemediationIncidentEvent) => void }) {
  return <AiMessageBox sender={useAiMessage("r1", onSent)} />;
}

const POST = "POST /api/remediation/incidents/r1/messages";
const stored = {
  seq: 7,
  kind: "message",
  actor_kind: "user",
  actor_id: "u1",
  payload: { text: "Is /var still growing?", username: "alice" },
  created_at: "2026-10-19T11:50:00Z",
  prev_hash: "",
  hash: "",
};

describe("AiMessageBox", () => {
  it("sends the trimmed text on Enter, keeps Shift+Enter for a new line, and empties the box", async () => {
    const fetchMock = stubFetch({ [POST]: { status: 201, body: stored } });
    const onSent = vi.fn();
    render(<Box onSent={onSent} />);
    const box = screen.getByRole("textbox", { name: "Message the AI" });
    expect(box).toHaveAttribute("maxlength", "2000");
    expect(box).toHaveAttribute("placeholder", "E.g. “cap the journal at 500 MB”");
    // The two root actions that run without a person are said, so nobody is misled (ADR-0181).
    expect(box).toHaveAccessibleDescription(
      "It checks on its own, read-only. Anything that changes the server waits for your approval, except clearing the package cache and shrinking the journal.",
    );
    expect(screen.getByRole("button", { name: "Send" })).toBeDisabled();

    await userEvent.type(box, "  Is /var still growing?{Shift>}{Enter}{/Shift}Since 11:00  ");
    expect(fetchMock).not.toHaveBeenCalled();
    await userEvent.keyboard("{Enter}");

    await vi.waitFor(() => expect(onSent).toHaveBeenCalledWith(stored));
    const [, init] = fetchMock.mock.calls[0]!;
    expect(JSON.parse(String(init?.body))).toEqual({ text: "Is /var still growing?\nSince 11:00" });
    expect(box).toHaveValue("");
  });

  it("is disabled while it sends", async () => {
    let answer: (r: Response) => void = () => {};
    vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>((resolve) => (answer = resolve))));
    render(<Box onSent={() => {}} />);
    await userEvent.type(screen.getByRole("textbox"), "Restart it");
    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    expect(screen.getByRole("textbox")).toBeDisabled();
    expect(screen.getByRole("button", { name: "Sending…" })).toBeDisabled();
    answer(new Response(JSON.stringify(stored), { status: 201 }));
    await vi.waitFor(() => expect(screen.getByRole("textbox")).toBeEnabled());
  });

  it("says why the AI cannot take the message, and keeps it", async () => {
    stubFetch({
      [POST]: [
        { status: 409, body: { error: "AI remediation is not enabled" } },
        { status: 403, body: { error: "forbidden" } },
      ],
    });
    render(<Box onSent={() => {}} />);
    await userEvent.type(screen.getByRole("textbox"), "Check the journal{Enter}");
    expect(await screen.findByRole("alert")).toHaveTextContent("AI remediation is not enabled");
    expect(screen.getByRole("textbox")).toHaveValue("Check the journal");

    await userEvent.click(screen.getByRole("button", { name: "Send" }));
    await vi.waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Only an approver of this site can message the AI."));
  });

  it("speaks French", () => {
    setActiveLocale("fr");
    render(<Box onSent={() => {}} />);
    expect(screen.getByRole("textbox", { name: "Écrire à l’IA" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Envoyer" })).toBeInTheDocument();
  });
});
