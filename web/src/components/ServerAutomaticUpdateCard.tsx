"use client";

import { type FormEvent, useState } from "react";

import { t } from "@/i18n";
import { type ServerAutomaticUpdate, api, describeError } from "@/lib/api";
import { browserTimeZone, timeZones } from "@/lib/onCall";

import sys from "./settings/System.module.css";
import { Button, fieldClass } from "./ui/Button";
import { cx } from "./ui/cx";
import { Banner } from "./ui/PageState";
import { Switch } from "./ui/Switch";
import { formatShortDate } from "./ui/time";

/** Whether the server installs new releases by itself, and at what time (ADR-0246). */
export function ServerAutomaticUpdateCard({ automatic, onSaved }: { automatic: ServerAutomaticUpdate; onSaved: () => void }) {
  const [saved, setSaved] = useState(automatic);
  const [enabled, setEnabled] = useState(automatic.enabled);
  const [time, setTime] = useState(automatic.time);
  // While off, the stored zone is only the default: the reader's own is the better start.
  const [zone, setZone] = useState(automatic.enabled ? automatic.time_zone : browserTimeZone());
  const [saving, setSaving] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);

  const changed =
    enabled !== saved.enabled || (enabled && (time !== saved.time || zone !== saved.time_zone));

  async function save(event: FormEvent) {
    event.preventDefault();
    setSaving(true);
    setFailure(null);
    try {
      setSaved(await api.setServerAutomaticUpdate({ enabled, time, time_zone: zone }));
      onSaved();
    } catch (e) {
      setFailure(t("serverUpdate.automatic.failed", { error: describeError(e) }));
    } finally {
      setSaving(false);
    }
  }

  return (
    <form className={cx(sys.card, sys.rows)} aria-labelledby="automatic-title" onSubmit={(e) => void save(e)}>
      <div className={sys.head}>
        <h2 id="automatic-title" className={sys.title}>
          {t("serverUpdate.automatic.title")}
        </h2>
      </div>
      <div className={sys.row}>
        <div className={sys.rowText}>
          <div className={sys.rowLabel}>{t("serverUpdate.automatic.label")}</div>
          <div className={sys.rowNote}>{t("serverUpdate.automatic.note")}</div>
        </div>
        <Switch checked={enabled} onChange={setEnabled} aria-label={t("serverUpdate.automatic.label")} />
      </div>
      {enabled && (
        <>
          <div className={sys.row}>
            <div className={sys.rowText}>
              <label className={sys.rowLabel} htmlFor="automatic-time">
                {t("serverUpdate.automatic.time")}
              </label>
              <div className={sys.rowNote}>
                {!changed && saved.next_at
                  ? t("serverUpdate.automatic.next", { date: formatShortDate(new Date(saved.next_at)) })
                  : t("serverUpdate.automatic.timeNote")}
              </div>
            </div>
            <div className={cx(sys.control, sys.w260)}>
              <input
                id="automatic-time"
                type="time"
                className={fieldClass}
                required
                value={time}
                onChange={(e) => setTime(e.target.value)}
              />
            </div>
          </div>
          <div className={sys.row}>
            <label className={cx(sys.rowText, sys.rowLabel)} htmlFor="automatic-zone">
              {t("serverUpdate.automatic.zone")}
            </label>
            <div className={cx(sys.control, sys.w260)}>
              <select id="automatic-zone" className={fieldClass} value={zone} onChange={(e) => setZone(e.target.value)}>
                {timeZones(zone).map((z) => (
                  <option key={z} value={z}>
                    {z}
                  </option>
                ))}
              </select>
            </div>
          </div>
        </>
      )}
      {failure && (
        <div className={sys.inset}>
          <Banner tone="bad">{failure}</Banner>
        </div>
      )}
      {(changed || saving) && (
        <div className={sys.row}>
          <Button type="submit" variant="k" disabled={saving}>
            {saving ? t("serverUpdate.automatic.saving") : t("serverUpdate.automatic.save")}
          </Button>
        </div>
      )}
    </form>
  );
}
