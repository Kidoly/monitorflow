import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { DemoBanner } from "./DemoBanner";

vi.mock("next/navigation", () => import("@/test/navigation"));

afterEach(() => vi.useRealTimers());

describe("DemoBanner", () => {
  it("says a link needs a server instead of opening a 404", () => {
    vi.useFakeTimers();
    render(
      <>
        <DemoBanner />
        <a href="/api/availability?format=pdf" download>
          <b>PDF</b>
        </a>
        <a href="#reports">Reports</a>
      </>,
    );
    expect(screen.getByRole("status")).toHaveTextContent("Live demo with made-up data");
    // `fireEvent` returns false when the click was stopped.
    expect(fireEvent.click(screen.getByText("Reports"))).toBe(true);
    expect(fireEvent.click(screen.getByText("PDF"))).toBe(false);
    expect(screen.getByRole("status")).toHaveTextContent("This is a demo: there is no server behind this link.");
    act(() => void vi.advanceTimersByTime(6000));
    expect(screen.getByRole("status")).toHaveTextContent("Live demo with made-up data");
  });
});
