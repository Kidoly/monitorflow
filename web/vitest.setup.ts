import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach, vi } from "vitest";

import { forgetFragmentSecrets } from "@/components/fragmentSecret";
import { setActiveLocale } from "@/i18n/locale";

// jsdom 31.3 answers every media query, always with the same result. The
// tests stub the queries they need and expect none otherwise, as a browser
// without matchMedia would leave it.
Object.defineProperty(window, "matchMedia", { value: undefined, writable: true, configurable: true });

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  // Render tests read English unless they pick a language.
  setActiveLocale("en");
  // A one-time link's secret lasts the page load; each test is a new one.
  forgetFragmentSecrets();
});
