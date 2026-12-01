import { render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { WEB1 } from "@/test/campaigns";
import { stubFetch } from "@/test/fetch";

import { RESIZE_DELAY_MS, RemoteDesktop } from "./RemoteDesktop";

// IronRDP's web component and RDP module need a real browser: stand-ins that record what the page asks.
vi.mock("@devolutions/iron-remote-desktop", () => ({}));
vi.mock("@devolutions/iron-remote-desktop-rdp", () => ({
  init: async () => {},
  Backend: {},
  displayControl: (on: boolean) => ({ extension: "display_control", on }),
  RdpFileTransferProvider: class {},
}));

/** IronRDP's `UserInteraction`, recording the configuration and the calls. */
function fakeClient() {
  const sizes: unknown[] = [];
  const extensions: unknown[] = [];
  const builder = {
    withUsername: () => builder,
    withPassword: () => builder,
    withServerDomain: () => builder,
    withDestination: () => builder,
    withProxyAddress: () => builder,
    withAuthToken: () => builder,
    withDesktopSize: (size: unknown) => (sizes.push(size), builder),
    withExtension: (extension: unknown) => (extensions.push(extension), builder),
    build: () => ({}),
  };
  const ui = {
    configBuilder: () => builder,
    setEnableClipboard: vi.fn(),
    setEnableAutoClipboard: vi.fn(),
    // The session runs until the test ends.
    connect: vi.fn(async () => ({ run: () => new Promise(() => {}) })),
    setVisibility: vi.fn(),
    setScale: vi.fn(),
    resize: vi.fn(),
    shutdown: vi.fn(),
    ctrlAltDel: vi.fn(),
  };
  return { ui, sizes, extensions };
}

/** jsdom has no ResizeObserver: one whose callback the test calls. */
let resized: (() => void) | null = null;
class FakeResizeObserver {
  constructor(callback: ResizeObserverCallback) {
    resized = () => callback([], this as unknown as ResizeObserver);
  }
  observe() {}
  disconnect() {
    resized = null;
  }
}

beforeEach(() => {
  setActiveLocale("en");
  vi.unstubAllGlobals();
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
});

afterEach(() => {
  vi.useRealTimers();
});

describe("RemoteDesktop", () => {
  it("asks for a desktop the size of its box, follows the box, and ends the session with the page", async () => {
    const client = fakeClient();
    const fetchMock = stubFetch({
      [`POST /api/servers/${WEB1}/remote-sessions`]: {
        status: 201,
        body: { session: { id: "s1", clipboard: false, file_transfer: false }, token: "t", token_expires_at: "", socket: "" },
      },
      "POST /api/remote-sessions/s1/close": { status: 204 },
    });
    const onState = vi.fn();
    const { unmount } = render(
      <RemoteDesktop
        serverId={WEB1}
        hostname="web-1"
        takeAccount={() => ({ username: "Administrator", password: "s3cret", domain: "" })}
        onState={onState}
        onControls={() => {}}
      />,
    );
    const box = screen.getByRole("application", { name: "Remote desktop of the server" });
    let size = { width: 1840, height: 1013 };
    Object.defineProperty(box, "clientWidth", { get: () => size.width, configurable: true });
    Object.defineProperty(box, "clientHeight", { get: () => size.height, configurable: true });
    const element = await waitFor(() => {
      const found = box.querySelector("iron-remote-desktop");
      expect(found).not.toBeNull();
      return found!;
    });
    element.dispatchEvent(new CustomEvent("ready", { detail: { irgUserInteraction: client.ui } }));
    await waitFor(() => expect(onState).toHaveBeenCalledWith({ step: "open" }, "s1"));
    // The whole box, not a 16:9 band of it, with Display Control to follow it.
    expect(client.sizes).toEqual([{ width: 1840, height: 1012 }]);
    expect(client.extensions).toContainEqual({ extension: "display_control", on: true });

    vi.useFakeTimers();
    size = { width: 1601, height: 900 };
    resized!();
    // The picture fits at once; Windows is asked once the box keeps its size.
    expect(client.ui.setScale).toHaveBeenCalledWith(1);
    vi.advanceTimersByTime(RESIZE_DELAY_MS - 1);
    resized!();
    vi.advanceTimersByTime(RESIZE_DELAY_MS - 1);
    expect(client.ui.resize).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(client.ui.resize).toHaveBeenCalledWith(1600, 900);
    resized!();
    vi.advanceTimersByTime(RESIZE_DELAY_MS);
    expect(client.ui.resize).toHaveBeenCalledTimes(1);
    vi.useRealTimers();

    // A closing tab never unmounts: the close request outlives the page.
    window.dispatchEvent(new Event("pagehide"));
    expect(fetchMock).toHaveBeenCalledWith(
      "/api/remote-sessions/s1/close",
      expect.objectContaining({ method: "POST", keepalive: true }),
    );

    unmount();
    expect(client.ui.shutdown).toHaveBeenCalled();
    const calls = fetchMock.mock.calls.length;
    window.dispatchEvent(new Event("pagehide"));
    expect(fetchMock.mock.calls.length).toBe(calls);
  });
});
