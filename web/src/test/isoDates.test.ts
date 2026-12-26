import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

import { describe, expect, it } from "vitest";

import { shownIsoDates } from "./isoDates";

describe("dates on screen", () => {
  it("are found in text, tooltips and names, but not in logs, code or the datetime of a <time>", () => {
    const root = document.createElement("div");
    root.innerHTML = `
      <p>removed on 2026-12-24 05:58</p>
      <i title="2026-12-25 10:00:00"></i>
      <time datetime="2026-12-26T10:00:00Z">26 Dec 2026</time>
      <pre>2026-12-27 kernel: up</pre>
      <a href="/">backup-2026-12-28.tar</a>`;
    expect(shownIsoDates(root)).toEqual(["removed on 2026-12-24 05:58", "2026-12-25 10:00:00"]);
  });

  // The check after each test sees only what a test renders; this one reads the rest.
  it("are written by components/ui/time.ts, not cut from an ISO string", () => {
    const src = join(__dirname, "..");
    const cut = /toISOString\(\)\s*\.(slice|substring|split|replace)|(_at|_on|_after)!?\.(slice|substring|split)\(|toLocale(Date|Time)?String\((undefined|\))/;
    const found = readdirSync(src, { recursive: true, encoding: "utf8" })
      .filter((path) => /\.tsx?$/.test(path) && !/\.test\.tsx?$/.test(path) && !path.startsWith("lib/demo/"))
      .filter((path) => cut.test(readFileSync(join(src, path), "utf8")));
    expect(found).toEqual([]);
  });
});
