import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { type Me, type ServerDetail, setUnauthorizedHandler } from "@/lib/api";
import { me, siteAdmin } from "@/test/admin";
import { WEB1, server } from "@/test/campaigns";
import { stubFetch } from "@/test/fetch";

import { DesktopPage } from "./DesktopPage";

vi.mock("next/navigation", () => import("@/test/navigation"));
const ctrlAltDel = vi.fn();
const sendFiles = vi.fn(async () => {});
const downloadFiles = vi.fn(async () => {});
// IronRDP's client needs a real browser: the live desktop is a stand-in here. The account "files"
// gets a session that copies files, the account "refused" one that Windows refuses.
vi.mock("next/dynamic", async () => {
  const { useEffect, useState } = await import("react");
  return {
    default: () =>
      function Stub({
        serverId,
        takeAccount,
        onState,
        onControls,
        onFiles,
      }: {
        serverId: string;
        takeAccount: () => { username: string; password: string };
        onState: (state: unknown, sessionId: string | null) => void;
        onControls: (c: unknown) => void;
        onFiles: (e: unknown) => void;
      }) {
        // Taken once when the session starts, as RemoteDesktop does.
        const [account] = useState(() => takeAccount());
        useEffect(() => {
          if (account.username === "refused") {
            onState({ step: "closed", reason: "Windows refused this account or password" }, "s1");
            return;
          }
          onState({ step: "open" }, "s1");
          const files = account.username === "files";
          onControls({ ctrlAltDel, ...(files && { sendFiles, downloadFiles }) });
          if (files) onFiles({ kind: "offered", names: ["report.pdf", "notes.txt"] });
        }, [account, onState, onControls, onFiles]);
        return (
          // What the page would hand over again: nothing, once the session took the account.
          <div data-testid="desktop" data-again={takeAccount().password}>
            {serverId} {account.username} {account.password}
          </div>
        );
      },
  };
});

function detail(overrides: Partial<ServerDetail> = {}): ServerDetail {
  return {
    ...server({ os_family: "windows", command_kinds: { remote_session: "off", remote_desktop: "accepted" } }),
    certificate: null,
    remote_terminal: { can_open: true, can_review: true, recorded: true, idle_timeout_minutes: 15, desktop_clipboard: true, desktop_files: false },
    ...overrides,
  };
}

function open(s: ServerDetail = detail(), user: Me = siteAdmin, id = WEB1) {
  window.history.replaceState(null, "", `/desktop/?id=${id}`);
  const fetchMock = stubFetch({
    "GET /api/auth/me": { status: 200, body: user },
    [`GET /api/servers/${id}`]: { status: 200, body: s },
    "POST /api/remote-sessions/s1/close": { status: 204 },
  });
  render(<DesktopPage />);
  return fetchMock;
}

async function signIn(username: string, password = "s3cret") {
  await userEvent.type(await screen.findByLabelText("Account"), username);
  await userEvent.type(screen.getByLabelText("Password"), password);
  await userEvent.click(screen.getByRole("button", { name: "Connect" }));
}

/** The browser's Fullscreen and Keyboard Lock APIs, as Chromium has them. */
function stubFullScreen() {
  let element: Element | null = null;
  const change = (next: Element | null) => {
    element = next;
    document.dispatchEvent(new Event("fullscreenchange"));
  };
  const lock = vi.fn(async () => {});
  const unlock = vi.fn();
  // jsdom has neither.
  Object.defineProperty(document, "fullscreenEnabled", { get: () => true, configurable: true });
  Object.defineProperty(document, "fullscreenElement", { get: () => element, configurable: true });
  const request = vi.fn(async () => change(document.documentElement));
  document.documentElement.requestFullscreen = request;
  document.exitFullscreen = vi.fn(async () => change(null));
  Object.defineProperty(navigator, "keyboard", { value: { lock, unlock }, configurable: true });
  return { request, lock, unlock };
}

beforeEach(() => {
  setActiveLocale("en");
  vi.unstubAllGlobals();
  ctrlAltDel.mockClear();
});

afterEach(() => {
  vi.restoreAllMocks();
  delete (document.documentElement as Partial<HTMLElement>).requestFullscreen;
  delete (document as Partial<Document>).exitFullscreen;
  // Defined on the document itself by stubFullScreen; jsdom has neither.
  const stubbed = document as { fullscreenEnabled?: boolean; fullscreenElement?: Element | null };
  delete stubbed.fullscreenEnabled;
  delete stubbed.fullscreenElement;
  delete (navigator as Navigator & { keyboard?: unknown }).keyboard;
});

describe("DesktopPage", () => {
  it("signs in in the middle of the page, then gives the desktop the window under one bar", async () => {
    const fetchMock = open();
    expect(await screen.findByRole("heading", { name: "web-1" })).toBeInTheDocument();
    // The title follows the server once its effect has run, after the heading.
    await waitFor(() => expect(document.title).toBe("web-1 · Remote desktop"));
    expect(screen.getByText(/closes after 15 minutes without input\. What it shows is recorded\. The clipboard is shared/)).toBeInTheDocument();

    await signIn("Administrator");
    expect(screen.getByTestId("desktop")).toHaveTextContent(`${WEB1} Administrator s3cret`);
    // The session has the password; the page no longer holds it, nor the address.
    expect(screen.getByTestId("desktop")).toHaveAttribute("data-again", "");
    expect(window.location.href).not.toContain("s3cret");
    expect(screen.queryByLabelText("Password")).not.toBeInTheDocument();
    expect(screen.getByRole("banner")).toHaveTextContent("web-1");
    expect(screen.getByText("Connected. People logged in on the server are told who opened it.")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Send Ctrl+Alt+Del" }));
    expect(ctrlAltDel).toHaveBeenCalled();

    await userEvent.click(screen.getByRole("button", { name: "Close the session" }));
    expect(fetchMock).toHaveBeenCalledWith("/api/remote-sessions/s1/close", expect.objectContaining({ method: "POST" }));
    expect(screen.queryByTestId("desktop")).not.toBeInTheDocument();
    expect(screen.getByLabelText("Password")).toHaveValue("");
  });

  it("copies files where the session may", async () => {
    open(
      detail({
        remote_terminal: { can_open: true, can_review: false, recorded: false, idle_timeout_minutes: 15, desktop_clipboard: false, desktop_files: true },
      }),
    );
    expect(await screen.findByText(/The clipboard is not shared\. Files can be copied both ways\./)).toBeInTheDocument();
    await signIn("files");
    await userEvent.click(await screen.findByRole("button", { name: "Send files" }));
    expect(sendFiles).toHaveBeenCalled();
    expect(screen.getByText("Files copied on the server: report.pdf, notes.txt")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Download the files" }));
    expect(downloadFiles).toHaveBeenCalled();
  });

  it("says why a session ended, and signs in again", async () => {
    open();
    await signIn("refused");
    expect(await screen.findByText("Session closed: Windows refused this account or password")).toBeInTheDocument();
    expect(screen.queryByTestId("desktop")).not.toBeInTheDocument();
    expect(screen.getByLabelText("Account")).toHaveValue("refused");
    expect(screen.getByLabelText("Password")).toHaveValue("");
  });

  it("goes full screen with the keyboard locked, and back", async () => {
    const { request, lock, unlock } = stubFullScreen();
    open();
    await signIn("Administrator");
    await userEvent.click(screen.getByRole("button", { name: "Full screen" }));
    expect(request).toHaveBeenCalled();
    await waitFor(() => expect(lock).toHaveBeenCalled());
    await userEvent.click(screen.getByRole("button", { name: "Exit full screen" }));
    expect(document.exitFullscreen).toHaveBeenCalled();
    expect(unlock).toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Full screen" })).toBeInTheDocument();
  });

  it("leaves full screen when the session ends", async () => {
    stubFullScreen();
    open();
    await signIn("Administrator");
    await userEvent.click(screen.getByRole("button", { name: "Full screen" }));
    await userEvent.click(screen.getByRole("button", { name: "Close the session" }));
    expect(document.exitFullscreen).toHaveBeenCalled();
  });

  it("works on without the Fullscreen API", async () => {
    open();
    await signIn("Administrator");
    expect(screen.getByRole("button", { name: "Close the session" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Full screen" })).not.toBeInTheDocument();
  });

  it.each([
    ["the lines that allow it, to its administrators", detail({ command_kinds: { remote_desktop: "off" } }), siteAdmin, /Run these lines on the server/],
    ["that its administrator allows it, to others", detail({ command_kinds: { remote_desktop: "off" } }), me({ role: "operator", customer_id: null, site_id: "site-1" }), /administrator can allow them on the server itself/],
    ["that an old agent updates", detail({ command_kinds: {} }), siteAdmin, /cannot open remote desktops yet/],
    ["that the system cannot", detail({ command_kinds: { remote_desktop: "unsupported" } }), siteAdmin, /system cannot open remote desktops/],
    ["that the server was removed", detail({ revoked_at: "2026-11-30T10:00:00Z" }), siteAdmin, /was removed: it no longer connects/],
    [
      "that the role may not",
      detail({ remote_terminal: { can_open: false, can_review: true, recorded: true, idle_timeout_minutes: 15, desktop_clipboard: true, desktop_files: false } }),
      siteAdmin,
      /Your role may not open remote desktops/,
    ],
  ])("says when no desktop opens: %s", async (_, s, user, text) => {
    open(s, user);
    expect(await screen.findByText(text)).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "web-1" })).toBeInTheDocument();
    expect(screen.queryByLabelText("Password")).not.toBeInTheDocument();
    const lines = screen.queryByLabelText("Lines that allow remote desktops");
    if (user === siteAdmin && s.command_kinds?.remote_desktop === "off") expect(lines).toHaveTextContent("remote-access desktop on");
    else expect(lines).not.toBeInTheDocument();
  });

  it("says when the server does not exist", async () => {
    window.history.replaceState(null, "", "/desktop/?id=not-an-id");
    stubFetch({});
    render(<DesktopPage />);
    expect(screen.getByText("Server not found")).toBeInTheDocument();
  });

  it("sends a signed-out person to the login page", async () => {
    const toLogin = vi.fn();
    const restore = setUnauthorizedHandler(toLogin);
    window.history.replaceState(null, "", `/desktop/?id=${WEB1}`);
    stubFetch({
      "GET /api/auth/me": { status: 401, body: { error: "unauthorized" } },
      [`GET /api/servers/${WEB1}`]: { status: 401, body: { error: "unauthorized" } },
    });
    render(<DesktopPage />);
    await waitFor(() => expect(toLogin).toHaveBeenCalled());
    expect(screen.getByRole("status", { name: "Loading server" })).toBeInTheDocument();
    restore();
  });
});
