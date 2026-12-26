"use client";

import { useEffect } from "react";

import { translatedTitle } from "@/lib/pageTitle";

/**
 * Keeps the browser tab's title in the person's language. Next writes the
 * title of a page's `metadata`, English in a static export, on load and
 * again on each navigation, at a moment of its own; so this follows the
 * title itself. One a page set from its data ("web-1 · MonitorFlow") stays.
 */
export function DocumentTitle() {
  useEffect(() => {
    const translate = () => {
      const title = translatedTitle(document.title);
      if (title !== document.title) document.title = title;
    };
    translate();
    const observer = new MutationObserver(translate);
    observer.observe(document.head, { childList: true, characterData: true, subtree: true });
    return () => observer.disconnect();
  }, []);
  return null;
}
