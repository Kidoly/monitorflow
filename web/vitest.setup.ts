import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach, expect, vi } from "vitest";

import { forgetFragmentSecrets } from "@/components/fragmentSecret";
import { setActiveLocale } from "@/i18n/locale";
import { shownIsoDates } from "@/test/isoDates";

// jsdom 31.3 answers every media query, always with the same result. The
// tests stub the queries they need and expect none otherwise, as a browser
// without matchMedia would leave it.
Object.defineProperty(window, "matchMedia", { value: undefined, writable: true, configurable: true });

afterEach(({ task }) => {
  const iso = shownIsoDates(document.body);
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  // Render tests read English unless they pick a language.
  setActiveLocale("en");
  // A one-time link's secret lasts the page load; each test is a new one.
  forgetFragmentSecrets();
  // Last, so a failure here leaves nothing behind for the next test.
  if (task.result?.state !== "fail") expect(iso, "dates shown as 2026-12-24: use components/ui/time.ts").toEqual([]);
});
