import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { setUrl } from "@/test/navigation";

import { FilterBar, NoMatches } from "./FilterBar";

vi.mock("next/navigation", () => import("@/test/navigation"));

const query = () => Object.fromEntries(new URLSearchParams(window.location.search));

function renderBar(onChange = vi.fn()) {
  render(
    <FilterBar
      filters={[
        {
          name: "status",
          label: "Status",
          options: [
            { value: "online", label: "Online" },
            { value: "offline", label: "Offline" },
          ],
        },
        { kind: "toggle", name: "incidents", label: "Has incidents" },
      ]}
      search={{ name: "q", label: "Search", placeholder: "Search hosts…" }}
      onChange={onChange}
      trailing={<button type="button">Problems first</button>}
    />,
  );
  return onChange;
}

describe("FilterBar", () => {
  beforeEach(() => setUrl("/?customer=acme"));

  it("writes each change into the URL with replaceState and reports it", async () => {
    const user = userEvent.setup();
    const replaceState = vi.spyOn(window.history, "replaceState");
    const pushState = vi.spyOn(window.history, "pushState");
    const onChange = renderBar();

    await user.selectOptions(screen.getByRole("combobox", { name: "Status" }), "offline");
    expect(query()).toEqual({ customer: "acme", status: "offline" });
    expect(onChange).toHaveBeenLastCalledWith(new URLSearchParams("customer=acme&status=offline"));

    await user.click(screen.getByRole("button", { name: "Has incidents" }));
    expect(query()).toEqual({ customer: "acme", status: "offline", incidents: "1" });
    expect(screen.getByRole("button", { name: "Has incidents" })).toHaveAttribute("aria-pressed", "true");

    await user.type(screen.getByRole("searchbox", { name: "Search" }), "web");
    expect(query()).toEqual({ customer: "acme", status: "offline", incidents: "1", q: "web" });

    expect(replaceState).toHaveBeenCalled();
    expect(pushState).not.toHaveBeenCalled();
  });

  it("reads its state from the URL", () => {
    setUrl("/?status=online&incidents=1&q=db");
    renderBar();
    expect(screen.getByRole("combobox", { name: "Status" })).toHaveValue("online");
    expect(screen.getByRole("option", { name: "Status: Online" })).toHaveProperty("selected", true);
    expect(screen.getByRole("button", { name: "Has incidents" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("searchbox", { name: "Search" })).toHaveValue("db");
  });

  it("ignores unknown values", () => {
    setUrl("/?status=exploded");
    renderBar();
    expect(screen.getByRole("combobox", { name: "Status" })).toHaveValue("");
  });

  it("clears its own keys only, keeping the scope and page keys", async () => {
    const user = userEvent.setup();
    setUrl("/servers/view/?id=s1&customer=acme&status=online&q=db&incidents=1");
    renderBar();
    await user.click(screen.getByRole("button", { name: "Clear" }));
    expect(query()).toEqual({ id: "s1", customer: "acme" });
    expect(window.location.pathname).toBe("/servers/view/");
    expect(screen.getByRole("searchbox", { name: "Search" })).toHaveValue("");
    expect(screen.queryByRole("button", { name: "Clear" })).not.toBeInTheDocument();
  });

  it("also clears the keys another control sets, in the active language", async () => {
    const user = userEvent.setup();
    setActiveLocale("fr");
    try {
      setUrl("/?customer=acme&state=critical");
      render(<FilterBar filters={[]} clears={["state"]} />);
      await user.click(screen.getByRole("button", { name: "Effacer" }));
      expect(query()).toEqual({ customer: "acme" });
    } finally {
      setActiveLocale("en");
    }
  });
});

describe("FilterBar chips", () => {
  beforeEach(() => setUrl("/?customer=acme"));

  function renderChips(onChange = vi.fn()) {
    render(
      <FilterBar
        filters={[
          {
            kind: "chips",
            name: "state",
            label: "Quick filters",
            all: { label: "All", count: 16 },
            options: [
              { value: "offline", label: "Offline", count: 1, tone: "bad" },
              { value: "linux", label: "Linux", count: 15 },
            ],
          },
        ]}
        onChange={onChange}
      />,
    );
    return onChange;
  }

  const chip = (name: string) => within(screen.getByRole("group", { name: "Quick filters" })).getByRole("button", { name: new RegExp(`^${name}`) });

  it("presses All when the URL has no value, and shows the counts", () => {
    renderChips();
    const group = screen.getByRole("group", { name: "Quick filters" });
    expect(within(group).getAllByRole("button")).toHaveLength(3);
    expect(chip("All")).toHaveAttribute("aria-pressed", "true");
    expect(chip("All")).toHaveTextContent("All16");
    expect(chip("Offline")).toHaveAttribute("aria-pressed", "false");
    expect(chip("Offline")).toHaveTextContent("Offline1");
    expect(chip("Linux")).toHaveAttribute("aria-pressed", "false");
  });

  it("writes the chosen option into the URL and reports it; All removes it", async () => {
    const user = userEvent.setup();
    const onChange = renderChips();

    await user.click(chip("Offline"));
    expect(query()).toEqual({ customer: "acme", state: "offline" });
    expect(onChange).toHaveBeenLastCalledWith(new URLSearchParams("customer=acme&state=offline"));
    expect(chip("Offline")).toHaveAttribute("aria-pressed", "true");
    expect(chip("All")).toHaveAttribute("aria-pressed", "false");

    // The chosen pill again changes nothing.
    await user.click(chip("Offline"));
    expect(onChange).toHaveBeenCalledTimes(1);

    await user.click(chip("Linux"));
    expect(query()).toEqual({ customer: "acme", state: "linux" });
    expect(chip("Offline")).toHaveAttribute("aria-pressed", "false");

    await user.click(chip("All"));
    expect(query()).toEqual({ customer: "acme" });
    expect(onChange).toHaveBeenLastCalledWith(new URLSearchParams("customer=acme"));
    expect(chip("All")).toHaveAttribute("aria-pressed", "true");
    expect(onChange).toHaveBeenCalledTimes(3);
  });

  it("reads the chosen pill from the URL, All for an unknown value", () => {
    setUrl("/?state=linux");
    const { unmount } = render(
      <FilterBar
        filters={[{ kind: "chips", name: "state", label: "Quick filters", all: { label: "All" }, options: [{ value: "linux", label: "Linux" }] }]}
      />,
    );
    expect(chip("Linux")).toHaveAttribute("aria-pressed", "true");
    expect(chip("All")).toHaveAttribute("aria-pressed", "false");
    unmount();

    setUrl("/?state=exploded");
    renderChips();
    expect(chip("All")).toHaveAttribute("aria-pressed", "true");
  });

  it("is cleared by Clear", async () => {
    const user = userEvent.setup();
    setUrl("/?customer=acme&state=offline");
    renderChips();
    await user.click(screen.getByRole("button", { name: "Clear" }));
    expect(query()).toEqual({ customer: "acme" });
    expect(chip("All")).toHaveAttribute("aria-pressed", "true");
  });
});

describe("NoMatches", () => {
  beforeEach(() => setUrl("/?customer=acme&status=online&q=web"));

  it("clears the filters it names, the search box too, and keeps the scope", async () => {
    render(
      <>
        <FilterBar filters={[]} search={{ name: "q", label: "Search" }} />
        <NoMatches names={["status", "q"]}>No servers match these filters.</NoMatches>
      </>,
    );
    expect(screen.getByLabelText("Search")).toHaveValue("web");

    await userEvent.click(screen.getByRole("button", { name: "Clear filters" }));

    expect(query()).toEqual({ customer: "acme" });
    expect(screen.getByLabelText("Search")).toHaveValue("");
  });
});
