import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { en } from "@/i18n/messages/serverReasons";

import { serverReason } from "./serverReasons";

const SERVER = join(__dirname, "../../../crates/server/src");
const AGENT = join(__dirname, "../../../crates/agent/src");

function rust(directory: string): string {
  return readdirSync(directory, { recursive: true, encoding: "utf8" })
    .filter((f) => f.endsWith(".rs"))
    .map((f) => readFileSync(join(directory, f), "utf8"))
    .join("\n")
    .replace(/\\\n\s*/g, "");
}

describe("serverReason", () => {
  afterEach(() => setActiveLocale("en"));

  it("says the reasons of a script run in French", () => {
    setActiveLocale("fr");
    expect(serverReason("library scripts are off on this server; run the installer there with MF_ALLOW_SCRIPTS=1")).toMatch(
      /^les scripts de la bibliothèque sont désactivés sur ce serveur/,
    );
    expect(serverReason("line 1: the command runs several commands (`;`, `&`, `&&`, `||` or a newline)")).toBe(
      "ligne 1\u00a0: la commande en lance plusieurs (`;`, `&`, `&&`, `||` ou un retour à la ligne)",
    );
    expect(serverReason("line 3: the command uses a subshell, a group or brace expansion (`(`, `)`, `{`, `}`)")).toContain("(`(`, `)`, `{`, `}`)");
    expect(serverReason("forbidden by the risk rules: line 2: recursively deletes / or a top-level system directory")).toBe(
      "interdit par les règles de risque\u00a0: ligne 2\u00a0: supprime récursivement / ou un répertoire système de premier niveau",
    );
    expect(serverReason("line 1: `df` only reports system state")).toBe("ligne 1\u00a0: df ne fait que lire l’état du système");
    expect(serverReason("the risk rules now rate it high_impact where it was approved as read_only; start it again")).toContain("Impact élevé");
  });

  it("keeps the server's words in English, and those it does not know in any language", () => {
    for (const sentence of [
      "line 2: `make` is not a known command; unknown commands are high impact",
      "this server runs debian; the script is for Windows (PowerShell)",
      "`systemctl stop` changes units or the service manager",
    ]) {
      expect(serverReason(sentence)).toBe(sentence);
    }
    setActiveLocale("fr");
    expect(serverReason("exit status 3")).toBe("exit status 3");
  });

  it("knows only sentences the server or its agent still writes", () => {
    const source = rust(SERVER) + rust(AGENT);
    const gone = Object.values(en).filter((sentence) => {
      // "the command " is put before what a refused construct says.
      const parts = sentence.replace(/^the command /, "").split(/`?\{\w+\}`?/);
      return !parts.filter((part) => part.trim().length > 3).every((part) => source.includes(part.trim()));
    });
    expect(gone).toEqual([]);
  });
});
