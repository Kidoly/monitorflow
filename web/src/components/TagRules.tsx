"use client";

import { useState } from "react";

import { Button, fieldClass } from "@/components/ui/Button";
import { Field, FieldGroup, FieldRow } from "@/components/ui/Form";
import { t } from "@/i18n";
import { type Site, type TagRule, api, describeError } from "@/lib/api";

import styles from "./Tags.module.css";

/** Most rules a tag holds, as the server says. */
export const MAX_RULES = 20;
const SYSTEMS = ["linux", "debian", "rhel", "windows", "device"] as const;
const PATTERNS = ["version", "hostname", "software", "service"] as const;
/** Names of matching servers the preview lists before "And 12 more". */
const SHOWN = 20;

/** A rule as the form holds it: "" for a field left out. */
export interface RuleDraft {
  system: string;
  version: string;
  site: string;
  hostname: string;
  software: string;
  service: string;
}

export const EMPTY_RULE: RuleDraft = { system: "", version: "", site: "", hostname: "", software: "", service: "" };

export const draftOfRule = (rule: TagRule): RuleDraft => ({
  system: rule.system ?? "",
  version: rule.version ?? "",
  site: rule.site_id ?? "",
  hostname: rule.hostname ?? "",
  software: rule.software ?? "",
  service: rule.service ?? "",
});

/** The rules as the API takes them: the fields given, trimmed; a rule left empty is dropped. */
export function rulesOf(drafts: RuleDraft[]): TagRule[] {
  return drafts.flatMap((d) => {
    const rule: TagRule = {
      ...(d.system && { system: d.system }),
      ...(d.site && { site_id: d.site }),
      ...Object.fromEntries(PATTERNS.map((k) => [k, d[k].trim()]).filter(([, v]) => v)),
    };
    return Object.keys(rule).length > 0 ? [rule] : [];
  });
}

/**
 * The rules of a tag: a server gets it when it meets every field of one
 * of them, servers added later included. With the servers they match now,
 * among those the user reads.
 */
export function TagRulesEditor({
  rules,
  onChange,
  customerId,
  sites,
}: {
  rules: RuleDraft[];
  onChange: (rules: RuleDraft[]) => void;
  /** The tag's customer; `null` for a global tag, whose rules may name any site. */
  customerId: string | null;
  sites: Site[];
}) {
  const [preview, setPreview] = useState<{ total: number; names: string[] } | string | null>(null);
  const [busy, setBusy] = useState(false);
  const choices = sites.filter((s) => customerId === null || s.customer_id === customerId);
  const change = (next: RuleDraft[]) => {
    setPreview(null);
    onChange(next);
  };
  const set = (i: number, key: keyof RuleDraft, value: string) => change(rules.map((r, j) => (j === i ? { ...r, [key]: value } : r)));
  const show = async () => {
    setBusy(true);
    try {
      const found = await api.previewTag({ customer_id: customerId, rules: rulesOf(rules) });
      setPreview({ total: found.total, names: found.servers.map((s) => s.hostname) });
    } catch (e) {
      setPreview(describeError(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <FieldGroup label={t("tags.rules.title")} hint={t("tags.rules.hint")}>
      {rules.map((rule, i) => (
        <FieldGroup key={i} label={t("tags.rules.rule", { count: i + 1 })} className={styles.rule}>
          <FieldRow columns="repeat(3, minmax(0, 1fr))">
            <Field label={t("tags.rules.system")}>
              <select className={fieldClass} value={rule.system} onChange={(e) => set(i, "system", e.target.value)}>
                <option value="">{t("tags.rules.anySystem")}</option>
                {SYSTEMS.map((s) => (
                  <option key={s} value={s}>
                    {t(`tags.rules.system.${s}`)}
                  </option>
                ))}
              </select>
            </Field>
            <Field label={t("tags.rules.version")}>
              <input
                className={fieldClass}
                maxLength={256}
                value={rule.version}
                placeholder="Ubuntu 24.04*"
                onChange={(e) => set(i, "version", e.target.value)}
              />
            </Field>
            <Field label={t("tags.rules.site")}>
              <select className={fieldClass} value={rule.site} onChange={(e) => set(i, "site", e.target.value)}>
                <option value="">{t("tags.rules.anySite")}</option>
                {choices.map((s) => (
                  <option key={s.id} value={s.id}>
                    {customerId === null && new Set(sites.map((x) => x.customer_id)).size > 1 ? `${s.name} (${s.customer_name})` : s.name}
                  </option>
                ))}
              </select>
            </Field>
          </FieldRow>
          <FieldRow columns="repeat(3, minmax(0, 1fr))">
            <Field label={t("tags.rules.hostname")}>
              <input
                className={fieldClass}
                maxLength={256}
                value={rule.hostname}
                placeholder="web-*"
                onChange={(e) => set(i, "hostname", e.target.value)}
              />
            </Field>
            <Field label={t("tags.rules.software")}>
              <input
                className={fieldClass}
                maxLength={256}
                value={rule.software}
                placeholder="postgresql*"
                onChange={(e) => set(i, "software", e.target.value)}
              />
            </Field>
            <Field label={t("tags.rules.service")}>
              <input
                className={fieldClass}
                maxLength={256}
                value={rule.service}
                placeholder="nginx"
                onChange={(e) => set(i, "service", e.target.value)}
              />
            </Field>
          </FieldRow>
          <div>
            <Button size="small" onClick={() => change(rules.filter((_, j) => j !== i))}>
              {t("tags.rules.remove", { count: i + 1 })}
            </Button>
          </div>
        </FieldGroup>
      ))}
      <div className={styles.ruleActions}>
        {rules.length < MAX_RULES && <Button onClick={() => change([...rules, EMPTY_RULE])}>{t("tags.rules.add")}</Button>}
        {rulesOf(rules).length > 0 && (
          <Button onClick={() => void show()} disabled={busy}>
            {t("tags.rules.preview")}
          </Button>
        )}
      </div>
      {typeof preview === "string" ? (
        <p className={styles.problem} role="alert">
          {preview}
        </p>
      ) : (
        preview && (
          <p className={styles.preview} role="status">
            {preview.total === 0
              ? t("tags.rules.matchNone")
              : t("tags.rules.match", { count: preview.total, names: preview.names.slice(0, SHOWN).join(", ") })}
            {preview.total > SHOWN && ` ${t("tags.rules.more", { count: preview.total - SHOWN })}`}
          </p>
        )
      )}
    </FieldGroup>
  );
}
