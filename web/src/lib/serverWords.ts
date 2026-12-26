import { activeLocale, t } from "@/i18n";

import type { CheckRecommendation } from "./api";
import { wazuhReason } from "./wazuh";

/** "95 seconds" of an English sentence, in the page's language. */
function span(count: string, unit: string): string {
  return t(`sensors.span.${unit as "second" | "minute" | "hour" | "day"}`, { count: Number(count) });
}

const SPAN = "(\\d+) (second|minute|hour|day)s?";
const SENTENCES = [
  { pattern: new RegExp(`^No data for ${SPAN}$`), key: "sensors.reason.noDataFor" },
  { pattern: new RegExp(`^No data for over ${SPAN}$`), key: "sensors.reason.noDataOver" },
  { pattern: new RegExp(`^Was silent for ${SPAN}$`), key: "sensors.reason.wasSilent" },
] as const;

/**
 * The server says why a sensor is not OK in English (`alerting/reason.rs`).
 * Its sentences about missing data and Wazuh are few and fixed, so they are
 * worded again in the page's language; another one comes back as it is.
 */
export function reasonText(sentence: string): string {
  if (sentence === "No data yet") return t("sensors.reason.noDataYet");
  for (const { pattern, key } of SENTENCES) {
    const found = pattern.exec(sentence);
    if (found) return t(key, { span: span(found[1]!, found[2]!) });
  }
  return wazuhReason(sentence);
}

/** "PostgreSQL is running" in the page's language, from the server's English title and the rule's name. */
export function recommendationTitle({ title, name }: Pick<CheckRecommendation, "title" | "name">): string {
  const share = /^(.+) is a share on (.+)$/.exec(title);
  if (share) return t("checks.rec.saw.share", { path: share[1]!, host: share[2]! });
  const found = /^(.+) is (running|installed|listening)$/.exec(title);
  if (!found) return title;
  const shown = (activeLocale() === "fr" ? name?.fr : name?.en) ?? found[1]!;
  return t(`checks.rec.saw.${found[2] as "running" | "installed" | "listening"}`, { name: shown });
}

const EVIDENCE = [
  { pattern: /^port (\d+) is listening$/, key: "checks.rec.saw.port" },
  { pattern: /^(.+) is running$/, key: "checks.rec.saw.running" },
  { pattern: /^(.+) exists but the agent may not use it$/, key: "checks.rec.saw.unusable" },
  { pattern: /^(.+) exists$/, key: "checks.rec.saw.exists" },
  { pattern: /^(.+) succeeded$/, key: "checks.rec.saw.succeeded" },
] as const;

/** "nginx.service is running", what the agent saw, in the page's language; an unknown sentence as it is. */
export function evidenceText(sentence: string): string {
  const mount = /^(.+) is mounted from (.+) \((.+)\)$/.exec(sentence);
  if (mount) return t("checks.rec.saw.mount", { path: mount[1]!, host: mount[2]!, type: mount[3]! });
  for (const { pattern, key } of EVIDENCE) {
    const found = pattern.exec(sentence);
    if (found) return t(key, { name: found[1]! });
  }
  return sentence;
}
