import { describe, expect, it } from "vitest";

import { externalHref } from "./externalHref";

describe("externalHref", () => {
  it("keeps http and https addresses", () => {
    expect(externalHref("https://github.com/Kidoly/monitorflow/releases/tag/v0.2.0")).toBe(
      "https://github.com/Kidoly/monitorflow/releases/tag/v0.2.0",
    );
    expect(externalHref(" http://files.example/releases/ ")).toBe("http://files.example/releases/");
  });

  it("refuses other schemes, relative links and nothing", () => {
    for (const url of ["javascript:alert(1)", "JaVaScRiPt:alert(1)", "data:text/html,<b>x</b>", "//evil.example/", "/settings/", "", null, undefined]) {
      expect(externalHref(url)).toBeNull();
    }
  });
});
