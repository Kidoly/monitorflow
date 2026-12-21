import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { TAG_COLORS, api } from "@/lib/api";
import { stubFetch } from "@/test/fetch";

import { TagBadge, colorName } from "./TagBadge";

afterEach(() => {
  vi.unstubAllGlobals();
  setActiveLocale("en");
});

describe("tag badge", () => {
  it("reads as its name, its colour a dot the screen reader skips", () => {
    const { container } = render(<TagBadge name="databases" color="teal" />);
    expect(screen.getByText("databases")).toBeInTheDocument();
    const dot = container.querySelector("[aria-hidden='true']");
    expect(dot?.className).toMatch(/teal/);
    expect(container.textContent).toBe("databases");
  });

  it("names every colour in both languages", () => {
    expect(TAG_COLORS.map(colorName)).toEqual(["Gray", "Blue", "Teal", "Green", "Yellow", "Orange", "Red", "Purple"]);
    setActiveLocale("fr");
    expect(colorName("teal")).toBe("Turquoise");
  });

  it("lists the tags a customer's servers may carry", async () => {
    const fetchMock = stubFetch({ "GET /api/tags?customer_id=c1": { status: 200, body: { tags: [] } } });
    expect(await api.tags(undefined, "c1")).toEqual({ tags: [] });
    expect(String(fetchMock.mock.calls[0]?.[0])).toBe("/api/tags?customer_id=c1");
  });
});
