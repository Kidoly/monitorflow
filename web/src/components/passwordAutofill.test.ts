import { readFileSync, readdirSync } from "node:fs";
import { join, relative } from "node:path";

import { describe, expect, it } from "vitest";

/** Every component source under `dir`, tests left out. */
function sources(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return sources(path);
    return path.endsWith(".tsx") && !path.endsWith(".test.tsx") ? [path] : [];
  });
}

/** `<input … />` elements that are, or can be, a password field. */
function passwordInputs(text: string): string[] {
  return [...text.matchAll(/<input\b[^]*?\/>/g)]
    .map((match) => match[0])
    .filter((input) => /type=(?:"password"|\{[^}]*"password"[^}]*\})/.test(input));
}

/**
 * The autocomplete a password field gets: its literal value, or for a value
 * chosen by a condition, the one taken when the condition picks "password".
 */
function autoComplete(input: string): string {
  const literal = input.match(/autoComplete="([^"]*)"/);
  if (literal) return literal[1]!;
  const type = input.match(/type=\{[^?}]*\?\s*"([^"]*)"\s*:\s*"([^"]*)"\s*\}/);
  const chosen = input.match(/autoComplete=\{[^?}]*\?\s*"([^"]*)"\s*:\s*"([^"]*)"\s*\}/);
  if (!type || !chosen) return "none";
  return type[1] === "password" ? chosen[1]! : chosen[2]!;
}

describe("password fields", () => {
  // Browsers ignore autocomplete="off" on a password field and fill in the
  // saved MonitorFlow sign-in: saved as a device's credentials, it would be
  // sent to that device. Only the sign-in itself may ask for the current one.
  it("never offer the saved sign-in, except where one signs in", () => {
    const root = __dirname;
    const found = sources(root).flatMap((path) =>
      passwordInputs(readFileSync(path, "utf8"))
        .map(autoComplete)
        .filter((value) => !/^(new|current)-password$/.test(value))
        .map((value) => `${relative(root, path)}: ${value}`),
    );
    expect(found).toEqual([]);
  });

  it("are all looked at", () => {
    const all = sources(__dirname).flatMap((path) => passwordInputs(readFileSync(path, "utf8")));
    expect(all.length).toBeGreaterThan(10);
  });

  it("include a field that is a password only sometimes", () => {
    const input = `<input type={chat ? "password" : "url"} autoComplete={chat ? "off" : "new-password"} />`;
    expect(passwordInputs(input)).toEqual([input]);
    // Whenever the field can be a password, its autocomplete must never be "off".
    expect(autoComplete(input)).toBe("off");
    expect(autoComplete(`<input type={a ? "password" : "url"} autoComplete={a ? "new-password" : "off"} />`)).toBe(
      "new-password",
    );
  });
});
