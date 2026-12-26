import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

import { describe, expect, it } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { en, fr } from "@/i18n/messages";

import { type PageName, pageMetadata, translatedTitle } from "./pageTitle";

const app = join(__dirname, "../app");
const pages = readdirSync(app, { recursive: true, encoding: "utf8" }).filter((path) => /(^|\/)page\.tsx$/.test(path));

describe("page titles", () => {
  it("come from the catalog on every page", () => {
    expect(pages.length).toBeGreaterThan(60);
    const without = pages.filter((path) => {
      // The installed app's pages are all called "MonitorFlow" (app/mobile/layout.tsx).
      if (path.startsWith("mobile/")) return false;
      const source = readFileSync(join(app, path), "utf8");
      // An old address only sends the browser to the new one.
      return !source.includes("<MovedPage ") && !/^export const metadata = pageMetadata\("\w+"\);$/m.test(source);
    });
    expect(without).toEqual([]);
  });

  it("name one page each, whatever the language", () => {
    const names = new Map<string, string>();
    for (const [name, title] of [...Object.entries(en.pages), ...Object.entries(fr.pages)]) {
      expect(names.get(String(title)) ?? name, String(title)).toBe(name);
      names.set(String(title), name);
    }
  });

  it("translate from any language to the active one", () => {
    const fleet = pageMetadata("fleet" satisfies PageName).title as string;
    expect(fleet).toBe("Fleet · MonitorFlow");
    setActiveLocale("fr");
    expect(translatedTitle(fleet)).toBe("Parc · MonitorFlow");
    setActiveLocale("en");
    expect(translatedTitle("Parc · MonitorFlow")).toBe(fleet);
    expect(translatedTitle("web-1 · MonitorFlow")).toBe("web-1 · MonitorFlow");
  });
});
