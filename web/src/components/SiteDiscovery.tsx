"use client";

import { useCallback, useState } from "react";

import { rich, t } from "@/i18n";
import { type Site, api, describeError } from "@/lib/api";
import { every } from "@/lib/intervals";
import { modifiesSite, useMe } from "@/lib/me";
import { usePolledData } from "@/lib/usePolledData";

import admin from "./AdminPages.module.css";
import { LoadState } from "./LoadState";
import styles from "./PackageSources.module.css";
import { fieldClass } from "./ui/Button";
import { Field } from "./ui/Form";
import own from "./SiteDiscovery.module.css";

/** What operators choose from, in seconds: 1 minute to 24 hours (ADR-0232). */
export const DISCOVERY_CHOICES = [60, 300, 900, 1_800, 3_600, 21_600, 86_400];

/**
 * How often the agents of a site look for software to check, which their
 * servers' recommended checks follow (ADR-0232). Its operators change it.
 */
export function SiteDiscovery({ site }: { site: Site }) {
  const me = useMe();
  const id = site.id;
  const fetcher = useCallback((signal: AbortSignal) => api.discoveryInterval(id, signal), [id]);
  const { data, error, refresh } = usePolledData(fetcher);
  const [saving, setSaving] = useState<number | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  if (!data) {
    return <LoadState what={t("fleet.siteDiscovery.what")} error={error} onRetry={refresh} label={t("fleet.siteDiscovery.loading")} />;
  }
  const current = saving ?? data.interval_s;
  const choices = DISCOVERY_CHOICES.includes(current) ? DISCOVERY_CHOICES : [...DISCOVERY_CHOICES, current].sort((a, b) => a - b);

  async function choose(seconds: number) {
    setSaving(seconds);
    setFailure(null);
    try {
      await api.setDiscoveryInterval(id, seconds);
      refresh();
    } catch (e) {
      setFailure(t("fleet.siteDiscovery.failed", { error: describeError(e) }));
    } finally {
      setSaving(null);
    }
  }

  // Operators get the field, its label above and the note under it;
  // other users read the interval in a sentence.
  const body = modifiesSite(me, site.customer_id, site.id) ? (
    <Field
      className={own.often}
      label={t("fleet.siteDiscovery.howOften")}
      hint={t("fleet.siteDiscovery.note")}
      error={failure ?? undefined}
    >
      <select
        className={fieldClass}
        value={String(current)}
        disabled={saving !== null}
        onChange={(e) => void choose(Number(e.target.value))}
      >
        {choices.map((seconds) => (
          <option key={seconds} value={String(seconds)}>
            {every(seconds * 1000)}
          </option>
        ))}
      </select>
    </Field>
  ) : (
    <>
      <p>{rich("fleet.siteDiscovery.run", { every: every(current * 1000) })}</p>
      <p className={styles.note}>{t("fleet.siteDiscovery.note")}</p>
    </>
  );
  return (
    <section className={admin.section} aria-labelledby="site-discovery-title">
      <div className={admin.sectionHead}>
        <h2 id="site-discovery-title" className={admin.sectionTitle}>
          {t("fleet.siteDiscovery.title")}
        </h2>
      </div>
      <div className={styles.body}>{body}</div>
    </section>
  );
}
