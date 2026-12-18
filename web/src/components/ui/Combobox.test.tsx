import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";

import { Combobox, type ComboboxGroup, filterGroups, foldText } from "./Combobox";

const GROUPS: ComboboxGroup[] = [
  {
    key: "frequent",
    label: "Frequent",
    shortcuts: true,
    options: [{ value: "cpu", label: "CPU usage", detail: "in %", hint: "monitorflow_cpu_usage_ratio", keywords: "monitorflow_cpu_usage_ratio" }],
  },
  {
    key: "cpu",
    label: "Processor",
    options: [
      { value: "cpu", label: "CPU usage", detail: "in %", hint: "monitorflow_cpu_usage_ratio", keywords: "monitorflow_cpu_usage_ratio" },
      { value: "load", label: "Load average, 15 min", detail: "number", keywords: "monitorflow_cpu_load15" },
    ],
  },
  {
    key: "memory",
    label: "Mémoire",
    options: [
      { value: "mem", label: "Mémoire disponible", detail: "en %", keywords: "monitorflow_memory_available_ratio" },
      { value: "membytes", label: "Mémoire disponible", detail: "en octets", keywords: "monitorflow_memory_available_bytes" },
    ],
  },
  {
    key: "check:authentik",
    label: "Authentik (checks)",
    options: [{ value: "auth", label: "Up", chosenLabel: "Authentik: Up", detail: "number", keywords: "monitorflow_authentik_up" }],
  },
];

function Field({ onChange = vi.fn(), initial = "cpu" }: { onChange?: (value: string) => void; initial?: string }) {
  const [value, setValue] = useState(initial);
  return (
    <>
      <label id="what" htmlFor="what-input">
        Show
      </label>
      <Combobox
        id="what-input"
        labelledBy="what"
        groups={GROUPS}
        value={value}
        onChange={(v) => {
          setValue(v);
          onChange(v);
        }}
      />
      <button type="button">elsewhere</button>
    </>
  );
}

const field = () => screen.getByRole("combobox", { name: "Show" });
const active = () => {
  const id = field().getAttribute("aria-activedescendant");
  return id ? document.getElementById(id) : null;
};
const optionNames = () => screen.getAllByRole("option").map((o) => o.textContent);

describe("Combobox", () => {
  it("is a closed field holding the chosen label, its detail and a tooltip with the hint", () => {
    render(<Field />);
    const input = field();
    expect(input).toHaveAttribute("aria-expanded", "false");
    expect(input).toHaveAttribute("aria-autocomplete", "list");
    expect(input).toHaveValue("CPU usage");
    expect(input).toHaveAccessibleDescription("in %");
    expect(input).toHaveAttribute("title", "monitorflow_cpu_usage_ratio");
    expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
  });

  it("opens on ↓ with the chosen option active, moves with the arrows, Home and End", async () => {
    const user = userEvent.setup();
    render(<Field />);
    field().focus();
    await user.keyboard("{ArrowDown}");
    expect(field()).toHaveAttribute("aria-expanded", "true");
    const list = screen.getByRole("listbox", { name: "Show" });
    expect(field()).toHaveAttribute("aria-controls", list.id);
    // The focus stays in the field; the active option is named by aria-activedescendant.
    expect(field()).toHaveFocus();
    expect(active()).toHaveTextContent("CPU usage");
    expect(active()).toHaveAttribute("aria-selected", "true");
    expect(within(list).getByRole("group", { name: "Frequent" })).toContainElement(active());
    await user.keyboard("{ArrowDown}");
    expect(within(screen.getByRole("group", { name: "Processor" })).getAllByRole("option")[0]).toBe(active());
    await user.keyboard("{End}");
    expect(active()).toHaveTextContent("Up");
    await user.keyboard("{ArrowDown}");
    expect(active()).toHaveTextContent("CPU usage");
    await user.keyboard("{ArrowUp}");
    expect(active()).toHaveTextContent("Up");
    await user.keyboard("{Home}");
    expect(within(screen.getByRole("group", { name: "Frequent" })).getByRole("option")).toBe(active());
    expect(screen.getAllByRole("option", { selected: true })).toHaveLength(1);
  });

  it("shows the hint on the active option only", async () => {
    const user = userEvent.setup();
    render(<Field />);
    field().focus();
    await user.keyboard("{ArrowDown}");
    expect(active()).toHaveTextContent("monitorflow_cpu_usage_ratio");
    await user.keyboard("{ArrowDown}{ArrowDown}");
    expect(screen.queryAllByText("monitorflow_cpu_usage_ratio")).toHaveLength(0);
    expect(screen.getByRole("option", { name: "Load average, 15 min number" })).toBe(active());
  });

  it("narrows as one types, by label, group, detail or keyword, accents ignored, shortcuts hidden", async () => {
    const user = userEvent.setup();
    render(<Field />);
    await user.click(field());
    expect(field()).toHaveAttribute("aria-expanded", "true");
    await user.keyboard("memoire");
    expect(optionNames()).toEqual(["Mémoire disponible en %", "Mémoire disponible en octets"]);
    expect(active()).toHaveTextContent("Mémoire disponible en %");
    expect(screen.getByRole("status")).toHaveTextContent("2 results");

    await user.clear(field());
    await user.keyboard("cpu");
    // In the Processor group only: the Frequent shortcut would repeat it.
    expect(screen.queryByRole("group", { name: "Frequent" })).not.toBeInTheDocument();
    // The first is active, with its technical name.
    expect(optionNames()).toEqual(["CPU usage monitorflow_cpu_usage_ratio in %", "Load average, 15 min number"]);

    await user.clear(field());
    await user.keyboard("authentik");
    expect(optionNames()).toEqual(["Up number"]);
    await user.clear(field());
    await user.keyboard("available_bytes");
    expect(optionNames()).toEqual(["Mémoire disponible en octets"]);
    await user.clear(field());
    await user.keyboard("dispo octets");
    expect(optionNames()).toEqual(["Mémoire disponible en octets"]);

    await user.clear(field());
    await user.keyboard("nothing like it");
    expect(screen.queryAllByRole("option")).toHaveLength(0);
    expect(screen.getByText("Nothing matches.")).toBeInTheDocument();
  });

  it("chooses with Enter and shows the chosen label with its group when it has one", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<Field onChange={onChange} />);
    await user.click(field());
    await user.keyboard("authentik{Enter}");
    expect(onChange).toHaveBeenCalledWith("auth");
    expect(field()).toHaveAttribute("aria-expanded", "false");
    expect(field()).toHaveValue("Authentik: Up");
    expect(field()).toHaveFocus();
  });

  it("closes on Escape without choosing, the chosen label back, and keeps Escape from the page", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const pageEscape = vi.fn();
    render(
      <div onKeyDown={(e) => e.key === "Escape" && pageEscape()}>
        <Field onChange={onChange} />
      </div>,
    );
    await user.click(field());
    await user.keyboard("mem{ArrowDown}{Escape}");
    expect(field()).toHaveAttribute("aria-expanded", "false");
    expect(field()).toHaveValue("CPU usage");
    expect(onChange).not.toHaveBeenCalled();
    expect(pageEscape).not.toHaveBeenCalled();
    // Closed, Escape is the page's again.
    await user.keyboard("{Escape}");
    expect(pageEscape).toHaveBeenCalledTimes(1);
  });

  it("opens on Enter without submitting the form", async () => {
    const user = userEvent.setup();
    const submit = vi.fn((e: { preventDefault: () => void }) => e.preventDefault());
    render(
      <form onSubmit={submit}>
        <Field />
      </form>,
    );
    field().focus();
    await user.keyboard("{Enter}");
    expect(field()).toHaveAttribute("aria-expanded", "true");
    await user.keyboard("{Enter}");
    expect(submit).not.toHaveBeenCalled();
  });

  it("works with the mouse: the arrow opens, a click chooses, a click elsewhere closes", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<Field onChange={onChange} />);
    await user.click(screen.getByRole("button", { name: "Show the choices" }));
    expect(field()).toHaveAttribute("aria-expanded", "true");
    expect(field()).toHaveFocus();
    await user.hover(screen.getByRole("option", { name: "Mémoire disponible en octets" }));
    expect(active()).toHaveTextContent("en octets");
    await user.click(screen.getByRole("option", { name: "Mémoire disponible en octets" }));
    expect(onChange).toHaveBeenCalledWith("membytes");
    expect(field()).toHaveValue("Mémoire disponible");
    expect(field()).toHaveAccessibleDescription("en octets");

    await user.click(field());
    expect(field()).toHaveAttribute("aria-expanded", "true");
    await user.click(screen.getByRole("button", { name: "elsewhere" }));
    expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
  });

  it("closes on Tab without choosing", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<Field onChange={onChange} />);
    await user.click(field());
    await user.keyboard("load{Tab}");
    expect(onChange).not.toHaveBeenCalled();
    expect(field()).toHaveValue("CPU usage");
    expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
  });
});

describe("filterGroups", () => {
  it("keeps every group and option without a query, and drops empty groups with one", () => {
    expect(filterGroups(GROUPS, "").map((g) => g.group.key)).toEqual(["frequent", "cpu", "memory", "check:authentik"]);
    expect(filterGroups(GROUPS, "processor").map((g) => [g.group.key, g.options.length])).toEqual([["cpu", 2]]);
  });

  it("folds case and accents", () => {
    expect(foldText("Mémoire Été")).toBe("memoire ete");
  });
});
