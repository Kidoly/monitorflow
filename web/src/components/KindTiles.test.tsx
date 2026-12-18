import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { KindTiles } from "./KindTiles";

describe("KindTiles", () => {
  it("is a radio group of named pictures", async () => {
    const onChange = vi.fn();
    render(<KindTiles label="Draw as" kinds={["chart", "gauge", "states"]} value="gauge" onChange={onChange} />);
    const group = screen.getByRole("radiogroup", { name: "Draw as" });
    expect(group.querySelectorAll("svg")).toHaveLength(3);
    expect(screen.getByRole("radio", { name: "Gauge" })).toBeChecked();
    await userEvent.click(screen.getByRole("radio", { name: "State grid" }));
    expect(onChange).toHaveBeenCalledWith("states");
  });

  it("gives each radio its kind as value and its visible words as name", () => {
    render(<KindTiles label="Draw as" kinds={["chart", "heatmap"]} value="chart" onChange={() => {}} />);
    const radios = screen.getAllByRole("radio");
    expect(radios.map((r) => (r as HTMLInputElement).value)).toEqual(["chart", "heatmap"]);
    for (const radio of radios) {
      const label = document.getElementById(radio.getAttribute("aria-labelledby")!);
      expect(label).toBeVisible();
      expect(radio).toHaveAccessibleName(label!.textContent!);
    }
  });

  it("marks the kinds not suited to the data", () => {
    render(<KindTiles label="Draw as" kinds={["chart", "pie"]} unsuited={["pie"]} value="pie" onChange={() => {}} />);
    const pie = screen.getByRole("radio", { name: "Pie" });
    expect(pie).toHaveAccessibleDescription("Not suited");
    expect(pie.closest("label")).toHaveAttribute("data-unsuited");
    expect(screen.getByRole("radio", { name: "Chart over time" })).not.toHaveAccessibleDescription();
  });
});
