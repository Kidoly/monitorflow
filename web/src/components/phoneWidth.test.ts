import { readFileSync } from "node:fs";
import { join } from "node:path";

import { describe, expect, it } from "vitest";

/** The declarations of `selector` in a stylesheet of `components/`. */
function rule(file: string, selector: string): string {
  const css = readFileSync(join(__dirname, file), "utf8");
  const start = css.indexOf(`\n${selector} {`);
  expect(start, `${file}: ${selector}`).toBeGreaterThanOrEqual(0);
  return css.slice(start, css.indexOf("}", start));
}

// jsdom lays nothing out, so this holds the rules that keep long words
// inside a 390 px screen: the page must never scroll sideways.
describe("on a phone", () => {
  it("the API reference breaks its paths, types and commands", () => {
    expect(readFileSync(join(__dirname, "ApiDocs.tsx"), "utf8")).toContain("cx(s.page, s.reference)");
    expect(rule("settings/Access.module.css", ".reference")).toContain("overflow-wrap: anywhere");
    expect(rule("settings/Access.module.css", ".reference p code")).toContain("white-space: normal");
  });

  it("a confirmation's buttons wrap, whatever the name they carry", () => {
    expect(rule("ui/InlineConfirm.module.css", ".buttons")).toContain("flex-wrap: wrap");
    expect(rule("ui/InlineConfirm.module.css", ".buttons > button")).toContain("white-space: normal");
  });

  it("the follow-up steps of On call break a long address", () => {
    expect(rule("OnCall.module.css", ".chainItem")).toMatch(/min-width: 0;\s+overflow-wrap: anywhere/);
    expect(rule("OnCall.module.css", ".link")).toContain("min-width: 0");
  });
});
