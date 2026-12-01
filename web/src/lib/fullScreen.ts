import { useCallback, useEffect, useSyncExternalStore } from "react";

/** The Keyboard Lock API, in Chromium only. */
interface KeyboardLock {
  lock?: (keys?: string[]) => Promise<void>;
  unlock?: () => void;
}

const keyboard = (): KeyboardLock | undefined => (navigator as Navigator & { keyboard?: KeyboardLock }).keyboard;

function subscribe(listener: () => void): () => void {
  document.addEventListener("fullscreenchange", listener);
  return () => document.removeEventListener("fullscreenchange", listener);
}

const isOn = () => document.fullscreenElement != null;
const isSupported = () => document.fullscreenEnabled === true && typeof document.documentElement.requestFullscreen === "function";
const never = () => false;
const noSubscription = () => () => {};

/**
 * The page in full screen with the browser's Fullscreen API, and, where the browser has it
 * (Chromium), the keyboard locked while it is: the Windows key, Alt+Tab or Escape then reach the
 * page instead of the system or the browser, which leaves full screen when Escape is held down.
 * Without either, `supported` is false or the keys stay the browser's.
 */
export function useFullScreen(): { supported: boolean; on: boolean; toggle: () => void; exit: () => void } {
  const on = useSyncExternalStore(subscribe, isOn, never);
  const supported = useSyncExternalStore(noSubscription, isSupported, never);

  useEffect(() => {
    if (!on) return;
    void keyboard()
      ?.lock?.()
      ?.catch(() => undefined);
    return () => keyboard()?.unlock?.();
  }, [on]);

  const exit = useCallback(() => {
    if (document.fullscreenElement) void document.exitFullscreen().catch(() => undefined);
  }, []);
  const toggle = useCallback(() => {
    if (document.fullscreenElement) exit();
    else void document.documentElement.requestFullscreen().catch(() => undefined);
  }, [exit]);

  return { supported, on, toggle, exit };
}
