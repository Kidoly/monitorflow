# ADR-0193: The live remote desktop in a browser tab of its own

Date: 2026-12-02
Status: accepted; implemented. Amends ADR-0190's "In the browser" for desktops.

## Context

ADR-0190 put the live desktop inside the server's page, on its Remote desktop tab: the sign-in on one line, then the desktop "scaled to fit the page", under the sidebar, the server's header, the tabs and the status line, with a 16:9 size from 1024×576 to 2560×1440 chosen from the box's width only. On an 1840 px wide window the Windows screen came out at about 875×490 px, too small to work in. A desktop needs the whole window, and full screen.

## Decision

**A page of its own.** `/desktop/?id=<server>` (a query parameter, ADR-0020) shows the live desktop outside the signed-in layout, as `/display/` does (ADR-0099): no sidebar, no header. The browser tab's title is the server's hostname, then "Remote desktop". Before the session, the page shows the same sign-in, refusals and notes as the tab did (idle time, recording, clipboard, files), in the middle of the window. During it, one thin bar (the server, the status line, the files line and its buttons, Ctrl+Alt+Del, Full screen, Close the session) and the desktop in all the rest; nothing scrolls. The server's Remote desktop tab keeps the explanation, the refusals, the past sessions and their replays (ADR-0192), and opens the page in a new browser tab with "Open the desktop" (`rel="noopener"`). The words, refusals and lines both show come from one place in the web interface.

**The Windows password stays in the new tab.** It is typed there and handed once to the WebAssembly client, as before: never in the address, in the browser's storage, or passed between tabs (ADR-0190).

**The desktop is the size of the window.** The desktop's size is the box's width and height in CSS pixels, even numbers, from 1024×576 to 3840×2160, so the picture fills the box instead of a 16:9 band. The device pixel ratio is left out: a desktop of device pixels makes Windows' text tiny unless Windows scales its interface (IronRDP can ask it to), and sends up to four times the pixels through the agent's link, whose flow control allows a desktop 2 MiB a second (ADR-0190), and through the central server's recorder (ADR-0192). On a high-density screen the browser enlarges the picture, slightly softer than the screen's own text but at the size the person reads everything else.

**It follows the window.** IronRDP's web client opens Windows' Display Control channel (MS-RDPEDISP) when asked, and resizes a running session through it. The page asks for it and, half a second after the box last changed size, asks Windows for a desktop of the new size; meanwhile, and wherever Windows does not offer the channel, the picture is scaled to fit. The central server's proxy already carries dynamic channels, and its recorder starts a whole picture of the new size at each reactivation, which replays draw at their own size.

**Full screen** is the browser's Fullscreen API on the page. Where the browser has the Keyboard Lock API (Chromium), the page locks the keyboard while in full screen, so the Windows key, Alt+Tab or Escape go to the server; holding Escape leaves full screen. Elsewhere the rest works the same, the browser keeping those keys.

**Leaving ends the session.** Unmounting the page closes the session, as the tab did. A closing tab does not unmount, so `pagehide` also sends the close with `fetch`'s `keepalive`, which outlives the page. The server's idle time stays the backstop.

**Signed out**, the page's first request answers 401 and the browser goes to the login page. The login does not return to the page it came from, as for `/display/`: after signing in, the person opens the desktop again from the server's page.

## Consequences

- People get a desktop as large as their window, or their screen, and keys Windows needs in Chromium. The server's page stays light: the IronRDP client, a few MB, loads only on the desktop's page.
- Each change of the window's size makes Windows redraw the whole desktop at the new size once it settles; a recording keeps it as a new whole picture.
- No change to the API, the agent or the central server: the page uses the routes the tab used.
