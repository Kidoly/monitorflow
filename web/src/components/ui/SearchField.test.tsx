import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createRef } from "react";
import { describe, expect, it, vi } from "vitest";

import { SearchField } from "./SearchField";

describe("SearchField", () => {
  it("is a searchbox named by its label, passing its props to the input", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const ref = createRef<HTMLInputElement>();
    render(<SearchField label="Search settings" placeholder="Search…" onChange={onChange} ref={ref} />);
    const input = screen.getByRole("searchbox", { name: "Search settings" });
    expect(input).toHaveAttribute("placeholder", "Search…");
    expect(ref.current).toBe(input);
    await user.type(input, "smtp");
    expect(input).toHaveValue("smtp");
    expect(onChange).toHaveBeenCalledTimes(4);
  });

  it("announces and shows its shortcut", () => {
    render(<SearchField label="Search servers" shortcut="/" />);
    expect(screen.getByRole("searchbox", { name: "Search servers" })).toHaveAttribute("aria-keyshortcuts", "/");
    expect(screen.getByText("/")).toHaveAttribute("aria-hidden", "true");
  });

  it("has no shortcut unless given one", () => {
    render(<SearchField label="Search servers" />);
    expect(screen.getByRole("searchbox", { name: "Search servers" })).not.toHaveAttribute("aria-keyshortcuts");
    expect(screen.queryByText("/")).not.toBeInTheDocument();
  });
});
