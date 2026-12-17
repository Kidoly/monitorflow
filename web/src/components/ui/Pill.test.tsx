import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { Dot, Pill, Pills, Tag } from "./Pill";

describe("Pill", () => {
  it("is a plain button, a toggle only with pressed", () => {
    render(
      <>
        <Pill>A whole site</Pill>
        <Pill pressed>Chosen servers</Pill>
        <Pill pressed={false}>All servers</Pill>
      </>,
    );
    const plain = screen.getByRole("button", { name: "A whole site" });
    expect(plain).toHaveAttribute("type", "button");
    expect(plain).not.toHaveAttribute("aria-pressed");
    expect(screen.getByRole("button", { name: "Chosen servers", pressed: true })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "All servers", pressed: false })).toBeInTheDocument();
  });

  it("shows its count after the words and passes clicks on", async () => {
    const user = userEvent.setup();
    const onClick = vi.fn();
    render(
      <Pill count={3} onClick={onClick}>
        Slack
      </Pill>,
    );
    const pill = screen.getByRole("button", { name: /^Slack/ });
    expect(pill).toHaveTextContent("Slack3");
    await user.click(pill);
    expect(onClick).toHaveBeenCalledTimes(1);
  });

  it("does not answer clicks when disabled", async () => {
    const user = userEvent.setup();
    const onClick = vi.fn();
    render(
      <Pill disabled onClick={onClick}>
        Teams
      </Pill>,
    );
    await user.click(screen.getByRole("button", { name: "Teams" }));
    expect(onClick).not.toHaveBeenCalled();
  });
});

describe("Pills", () => {
  it("is a group named by its label", () => {
    render(
      <Pills label="Kind of update">
        <Pill pressed>Security</Pill>
        <Pill>All</Pill>
      </Pills>,
    );
    const group = screen.getByRole("group", { name: "Kind of update" });
    expect(within(group).getAllByRole("button")).toHaveLength(2);
  });

  it("is no group without a label", () => {
    render(
      <Pills>
        <Pill>Security</Pill>
      </Pills>,
    );
    expect(screen.queryByRole("group")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Security" })).toBeInTheDocument();
  });
});

describe("Tag", () => {
  it("shows its words, not as a control", () => {
    render(
      <p>
        alice <Tag tone="info">you</Tag>
      </p>,
    );
    expect(screen.getByText("you")).toBeInTheDocument();
    expect(screen.getByRole("paragraph")).toHaveTextContent("alice you");
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });
});

describe("Dot", () => {
  it("is hidden from screen readers, the words beside it say the state", () => {
    render(
      <p>
        <Dot tone="ok" />
        Online
      </p>,
    );
    const paragraph = screen.getByRole("paragraph");
    expect(paragraph).toHaveTextContent(/^Online$/);
    expect(paragraph.firstElementChild).toHaveAttribute("aria-hidden", "true");
    expect(paragraph.firstElementChild).toBeEmptyDOMElement();
  });
});
