import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";

import { type Choice, ChoiceTiles, LinkTiles } from "./ChoiceTiles";

type Kind = "email" | "slack" | "teams" | "webhook";

const OPTIONS: Choice<Kind>[] = [
  { value: "email", label: "E-mail", note: "SMTP" },
  { value: "slack", label: "Slack", note: "Webhook" },
  { value: "teams", label: "Teams", disabled: true },
  { value: "webhook", label: "Webhook" },
];

function Controlled({
  onChange = vi.fn(),
  initial = null,
  options = OPTIONS,
}: {
  onChange?: (value: Kind) => void;
  initial?: Kind | null;
  options?: Choice<Kind>[];
}) {
  const [value, setValue] = useState<Kind | null>(initial);
  return (
    <ChoiceTiles
      label="Kind of channel"
      options={options}
      value={value}
      onChange={(v) => {
        setValue(v);
        onChange(v);
      }}
    />
  );
}

const tabStops = () => screen.getAllByRole("radio").filter((radio) => radio.getAttribute("tabindex") === "0");

describe("ChoiceTiles", () => {
  it("is a named radio group with the chosen tile checked and the only tab stop", () => {
    render(<Controlled initial="slack" />);
    const group = screen.getByRole("radiogroup", { name: "Kind of channel" });
    expect(within(group).getAllByRole("radio")).toHaveLength(4);
    expect(screen.getByRole("radio", { name: /^Slack/ })).toBeChecked();
    expect(screen.getByRole("radio", { name: /^E-mail/ })).not.toBeChecked();
    expect(screen.getByRole("radio", { name: /^E-mail/ })).toHaveTextContent("E-mailSMTP");
    expect(tabStops()).toEqual([screen.getByRole("radio", { name: /^Slack/ })]);
    expect(screen.getByRole("radio", { name: "Teams" })).toBeDisabled();
  });

  it("puts the tab stop on the first enabled tile when none is chosen", () => {
    const options = [{ ...OPTIONS[0]!, disabled: true }, ...OPTIONS.slice(1)];
    render(<Controlled options={options} />);
    expect(screen.queryByRole("radio", { checked: true })).not.toBeInTheDocument();
    expect(tabStops()).toEqual([screen.getByRole("radio", { name: /^Slack/ })]);
  });

  it("chooses on click, and not again on the chosen tile", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<Controlled onChange={onChange} />);
    await user.click(screen.getByRole("radio", { name: /^E-mail/ }));
    expect(screen.getByRole("radio", { name: /^E-mail/ })).toBeChecked();
    await user.click(screen.getByRole("radio", { name: /^E-mail/ }));
    await user.click(screen.getByRole("radio", { name: "Teams" }));
    expect(onChange.mock.calls).toEqual([["email"]]);
  });

  it("moves and chooses with the arrow keys, skipping disabled tiles and wrapping", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<Controlled onChange={onChange} initial="email" />);
    await user.tab();
    expect(screen.getByRole("radio", { name: /^E-mail/ })).toHaveFocus();

    await user.keyboard("{ArrowRight}");
    expect(screen.getByRole("radio", { name: /^Slack/ })).toHaveFocus();
    expect(screen.getByRole("radio", { name: /^Slack/ })).toBeChecked();
    // Teams is disabled: the next tile is Webhook.
    await user.keyboard("{ArrowDown}");
    expect(screen.getByRole("radio", { name: "Webhook" })).toHaveFocus();
    expect(screen.getByRole("radio", { name: "Webhook" })).toBeChecked();
    // From the last tile it wraps to the first.
    await user.keyboard("{ArrowRight}");
    expect(screen.getByRole("radio", { name: /^E-mail/ })).toHaveFocus();
    await user.keyboard("{ArrowLeft}");
    expect(screen.getByRole("radio", { name: "Webhook" })).toHaveFocus();
    await user.keyboard("{ArrowUp}");
    expect(screen.getByRole("radio", { name: /^Slack/ })).toHaveFocus();

    expect(onChange.mock.calls).toEqual([["slack"], ["webhook"], ["email"], ["webhook"], ["slack"]]);
    expect(tabStops()).toEqual([screen.getByRole("radio", { name: /^Slack/ })]);
  });

  it("leaves the group with a single Tab", async () => {
    const user = userEvent.setup();
    render(
      <>
        <Controlled initial="slack" />
        <button type="button">Next</button>
      </>,
    );
    await user.tab();
    expect(screen.getByRole("radio", { name: /^Slack/ })).toHaveFocus();
    await user.tab();
    expect(screen.getByRole("button", { name: "Next" })).toHaveFocus();
  });
});

describe("LinkTiles", () => {
  it("is a named list of links, each with its note", () => {
    render(
      <LinkTiles
        label="Add a channel"
        items={[
          { href: "/settings/notifications/new/?kind=email", label: "E-mail", note: "SMTP" },
          { href: "/settings/notifications/new/?kind=slack", label: "Slack" },
        ]}
      />,
    );
    const list = screen.getByRole("list", { name: "Add a channel" });
    const links = within(list).getAllByRole("link");
    expect(links).toHaveLength(2);
    expect(links[0]).toHaveAttribute("href", expect.stringMatching(/^\/settings\/notifications\/new\/?\?kind=email$/));
    expect(links[0]).toHaveTextContent("E-mailSMTP");
    expect(within(list).getByRole("link", { name: "Slack" })).toHaveAttribute("href", expect.stringMatching(/kind=slack$/));
  });
});
