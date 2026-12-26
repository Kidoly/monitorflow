import { type MessageKey, t } from "@/i18n";
import { en } from "@/i18n/messages/serverReasons";

type Key = keyof typeof en;

/** The key, a pattern of its English sentence, and the names of what varies in it. */
const SENTENCES = (Object.entries(en) as [Key, string][]).map(([key, sentence]) => {
  const names: string[] = [];
  const pattern = sentence
    .split(/(\{\w+\})/)
    .map((part) => {
      const name = /^\{(\w+)\}$/.exec(part)?.[1];
      if (!name) return part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
      names.push(name);
      return "(.+?)";
    })
    .join("");
  return { key, names, pattern: new RegExp(`^${pattern}$`, "s") };
});

/** The risk tiers as the server writes them in a sentence. */
const TIERS = ["read_only", "low_impact", "high_impact", "forbidden"] as const;

/**
 * A reason the server wrote in English and stored, in the page's language:
 * why the risk rules gave a tier, why a script did not run on a server. One
 * it does not know, an administrator's or an agent's, comes back as it is.
 */
export function serverReason(sentence: string): string {
  const reports = /^`([^`]+)` only reports system state$/.exec(sentence);
  if (reports) return t("remediation.rule.reportsState", { program: reports[1]! });
  for (const { key, names, pattern } of SENTENCES) {
    const found = pattern.exec(sentence);
    if (!found) continue;
    const values = Object.fromEntries(
      names.map((name, i) => {
        const value = found[i + 1]!;
        // A reason holds another one: "line 2: `find` is not a known command…".
        if (name === "reason") return [name, serverReason(value)];
        const tier = TIERS.find((known) => known === value);
        return [name, tier ? t(`remediation.tier.${tier}`) : value];
      }),
    );
    return (t as (key: MessageKey, values?: Record<string, string>) => string)(`serverReasons.${key}`, values);
  }
  return sentence;
}
