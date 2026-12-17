import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { setActiveLocale } from "@/i18n/locale";

import { Checklist, Steps } from "./Steps";

/** What a screen reader reads of `element`: its text without what is aria-hidden. */
function spoken(element: HTMLElement): string {
  const copy = element.cloneNode(true) as HTMLElement;
  copy.querySelectorAll('[aria-hidden="true"]').forEach((node) => node.remove());
  return copy.textContent ?? "";
}

describe("Checklist", () => {
  it("reads each line's state before its words, the mark hidden", () => {
    render(
      <Checklist
        items={[
          { key: "ai", state: "done", label: "AI is on" },
          { key: "rules", state: "partial", label: "Two rules out of five" },
          { key: "approvers", state: "todo", label: "Nobody approves yet", action: <button type="button">Add approvers</button> },
        ]}
      />,
    );
    const items = within(screen.getByRole("list")).getAllByRole("listitem");
    expect(items.map(spoken)).toEqual([
      "Done: AI is on",
      "Partly done: Two rules out of five",
      "To do: Nobody approves yetAdd approvers",
    ]);
    expect(within(items[0]!).getByText("✓")).toHaveAttribute("aria-hidden", "true");
    expect(within(items[2]!).getByText("!")).toHaveAttribute("aria-hidden", "true");
    expect(within(items[2]!).getByRole("button", { name: "Add approvers" })).toBeInTheDocument();
  });

  it("reads the state in the active language", () => {
    setActiveLocale("fr");
    render(<Checklist items={[{ key: "ai", state: "done", label: "IA activée" }]} />);
    expect(spoken(screen.getByRole("listitem"))).toBe("Fait: IA activée");
  });
});

describe("Steps", () => {
  it("is an ordered list named by its label, each step read with its state", () => {
    render(
      <Steps
        label="Set up on-call"
        steps={[
          { key: "schedule", state: "done", title: "A schedule", description: "Weekly, 3 people" },
          { key: "channel", state: "partial", title: "A channel", description: "E-mail only" },
          { key: "escalation", state: "todo", title: "An escalation", action: <a href="/on-call/escalation/">Set it up</a> },
        ]}
      />,
    );
    const list = screen.getByRole("list", { name: "Set up on-call" });
    expect(list.tagName).toBe("OL");
    const items = within(list).getAllByRole("listitem");
    // The number and the default tag repeat what the list and the state say: hidden.
    expect(items.map(spoken)).toEqual([
      "Done: A scheduleWeekly, 3 people",
      "Partly done: A channelE-mail only",
      "To do: An escalationSet it up",
    ]);
    expect(within(items[0]!).getByText("1")).toHaveAttribute("aria-hidden", "true");
    expect(within(items[2]!).getByRole("link", { name: "Set it up" })).toBeInTheDocument();
  });

  it("shows the state's words as the default tag", () => {
    render(
      <Steps
        label="Set up on-call"
        steps={[
          { key: "schedule", state: "done", title: "A schedule" },
          { key: "escalation", state: "todo", title: "An escalation" },
        ]}
      />,
    );
    const items = screen.getAllByRole("listitem");
    // Once read before the title, once drawn as the tag.
    expect(items[0]).toHaveTextContent("1Done: A scheduleDone");
    expect(items[1]).toHaveTextContent("2To do: An escalationTo do");
  });

  it("reads a tag of its own", () => {
    render(<Steps label="Set up on-call" steps={[{ key: "phone", state: "todo", title: "A phone number", tag: "Optional" }]} />);
    const item = screen.getByRole("listitem");
    expect(spoken(item)).toBe("To do: A phone numberOptional");
    expect(item).not.toHaveTextContent("To do: A phone numberTo do");
  });
});
