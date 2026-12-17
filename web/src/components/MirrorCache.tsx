"use client";

import { type FormEvent, useId, useState } from "react";

import { t } from "@/i18n";
import { activeLocale } from "@/i18n/locale";
import { type MirrorCache as Cache, api, describeError } from "@/lib/api";
import { formatBytes, formatPercent } from "@/lib/format";

import styles from "./Mirrors.module.css";
import { Button, fieldClass } from "./ui/Button";
import { Banner } from "./ui/PageState";

const GIB = 1024 ** 3;

/**
 * What on-demand mirrors keep against their cap, and the cap itself
 * (ADR-0142): how packages come and go at the left, the cap at the right.
 * The page reads `data` and shows nothing until the server answers.
 */
export function MirrorCache({ data, refresh }: { data: Cache; refresh: () => void }) {
  const capId = useId();
  const [draft, setDraft] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<{ tone: "ok" | "bad"; text: string } | null>(null);

  const save = async (capBytes: number | null) => {
    setBusy(true);
    setMessage(null);
    try {
      await api.setMirrorCache(capBytes);
      setDraft(null);
      setMessage({ tone: "ok", text: t("mirrors.cache.saved") });
      refresh();
    } catch (e) {
      setMessage({ tone: "bad", text: t("mirrors.cache.notSaved", { error: describeError(e) }) });
    } finally {
      setBusy(false);
    }
  };
  // "46,6" in French: the field reads either separator.
  const value =
    draft ??
    (Math.round((data.cap_bytes / GIB) * 10) / 10).toLocaleString(activeLocale(), { maximumFractionDigits: 1, useGrouping: false });
  const gib = Number(value.replace(",", "."));
  const valid = Number.isFinite(gib) && gib >= 1;
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (valid) void save(Math.round(gib * GIB));
  };

  return (
    <section className={`${styles.card} ${styles.cache}`} aria-labelledby={`${capId}-title`}>
      <div className={styles.cacheText}>
        <h2 id={`${capId}-title`} className={styles.cardTitle}>
          {t("mirrors.cache.heading")}
        </h2>
        <p className={styles.help}>{t("mirrors.cache.intro")}</p>
        <p className={styles.kept}>{t("mirrors.cache.alwaysKept")}</p>
        <ul className={styles.keptList}>
          <li>{t("mirrors.cache.keptCampaign")}</li>
          <li>{t("mirrors.cache.keptRecent")}</li>
        </ul>
        {data.over_cap && <Banner tone="warn">{t("mirrors.cache.over")}</Banner>}
      </div>
      <form className={styles.capForm} onSubmit={submit}>
        <label htmlFor={capId} className={styles.capLabel}>
          {t("mirrors.cache.capLabel")}
        </label>
        <div className={styles.capLine}>
          <input
            id={capId}
            className={fieldClass}
            inputMode="decimal"
            value={value}
            aria-invalid={!valid}
            aria-describedby={`${capId}-used`}
            onChange={(e) => setDraft(e.target.value)}
          />
          <span>{t("mirrors.cache.unit")}</span>
          <Button type="submit" className={styles.save} disabled={busy || !valid} aria-label={t("mirrors.cache.save")}>
            {t("mirrors.cache.saveShort")}
          </Button>
        </div>
        {!valid && <p className={styles.help}>{t("mirrors.cache.tooSmall")}</p>}
        <p id={`${capId}-used`} className={styles.help}>
          {t("mirrors.cache.usedNow", {
            used: formatBytes(data.used_bytes),
            percent: formatPercent(data.used_bytes / Math.max(1, data.cap_bytes)),
          })}{" "}
          {t("mirrors.cache.packages", { count: data.packages })}
        </p>
        {data.cap_set && (
          <Button size="small" className={styles.useDefault} disabled={busy} onClick={() => void save(null)}>
            {t("mirrors.cache.useDefault", { size: formatBytes(data.default_cap_bytes) })}
          </Button>
        )}
        {message && (
          <Banner tone={message.tone} role={message.tone === "ok" ? "status" : undefined}>
            {message.text}
          </Banner>
        )}
      </form>
    </section>
  );
}
