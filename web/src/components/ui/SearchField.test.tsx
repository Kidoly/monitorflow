import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createRef } from "react";
import { describe, expect, it, vi } from "vitest";

import { type PlainKey, t } from "@/i18n";
import { LOCALES, setActiveLocale } from "@/i18n/locale";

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

/** What an Inter 14 px character takes at most on average in these texts, in pixels. */
const CHARACTER = 7.1;
/** The magnifier, the gap, the padding and the border around the text. */
const AROUND = 48;

describe("search placeholders", () => {
  it("fit their field in every language", () => {
    const dir = join(__dirname, "..");
    const cut: string[] = [];
    let seen = 0;
    for (const path of readdirSync(dir, { recursive: true, encoding: "utf8" })) {
      if (!path.endsWith(".tsx") || path.endsWith(".test.tsx")) continue;
      const source = readFileSync(join(dir, path), "utf8");
      // `<SearchField …>`, and the `search={{ … }}` of a filter bar.
      for (const [field] of source.matchAll(/<SearchField\b[^]*?\/>|search=\{\{[^]*?\}\}/g)) {
        const key = /placeholder(?:: |=\{)t\("([^"]+)"\)/.exec(field)?.[1];
        if (!key) continue;
        seen += 1;
        const width = Number(/width(?:: |=\{)(\d+)/.exec(field)?.[1] ?? 280);
        for (const locale of LOCALES) {
          setActiveLocale(locale);
          const text = t(key as PlainKey);
          if (text.length * CHARACTER > width - AROUND) cut.push(`${path}: ${text}`);
        }
      }
    }
    expect(seen).toBeGreaterThan(8);
    expect(cut).toEqual([]);
  });
});
