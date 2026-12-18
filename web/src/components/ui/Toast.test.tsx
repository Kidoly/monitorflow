import { act, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { TOAST_MS, Toast } from "./Toast";

function Saved({ onClose = vi.fn() }: { onClose?: () => void }) {
  const [message, setMessage] = useState<string | null>("Dashboard saved");
  return (
    <Toast
      message={message}
      onClose={() => {
        onClose();
        setMessage(null);
      }}
    />
  );
}

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe("Toast", () => {
  it("says its message in a status region, which stays empty without one", () => {
    const { rerender } = render(<Toast message={null} onClose={() => {}} />);
    expect(screen.getByRole("status")).toBeEmptyDOMElement();
    rerender(<Toast message="Dashboard saved" onClose={() => {}} />);
    expect(screen.getByRole("status")).toHaveTextContent("Dashboard saved");
  });

  it("closes with its button", () => {
    const onClose = vi.fn();
    render(<Saved onClose={onClose} />);
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(screen.queryByText("Dashboard saved")).toBeNull();
  });

  it("goes after about four seconds", () => {
    const onClose = vi.fn();
    render(<Saved onClose={onClose} />);
    act(() => vi.advanceTimersByTime(TOAST_MS - 100));
    expect(screen.getByText("Dashboard saved")).toBeInTheDocument();
    act(() => vi.advanceTimersByTime(100));
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(screen.queryByText("Dashboard saved")).toBeNull();
  });

  it("stays while the pointer is over it or focus is inside", () => {
    render(<Saved />);
    const toast = screen.getByText("Dashboard saved").parentElement!;
    fireEvent.mouseEnter(toast);
    act(() => vi.advanceTimersByTime(TOAST_MS * 3));
    expect(screen.getByText("Dashboard saved")).toBeInTheDocument();
    fireEvent.mouseLeave(toast);
    fireEvent.focus(screen.getByRole("button", { name: "Close" }));
    act(() => vi.advanceTimersByTime(TOAST_MS * 3));
    expect(screen.getByText("Dashboard saved")).toBeInTheDocument();
    fireEvent.blur(screen.getByRole("button", { name: "Close" }));
    act(() => vi.advanceTimersByTime(TOAST_MS));
    expect(screen.queryByText("Dashboard saved")).toBeNull();
  });
});
