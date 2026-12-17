"use client";

import Link from "next/link";

import { t } from "@/i18n";
import { SETTINGS_PATH } from "@/lib/routes";
import { scopedHref, useScope } from "@/lib/scope";
import { cx } from "@/components/ui/cx";
import { Label } from "@/components/ui/StatusLabel";
import { currentSettingsEntry } from "@/components/settings/catalogue";
import { needsAttention } from "@/components/settings/status";
import { useSettingsStatuses } from "@/components/settings/SettingsStatus";

import { Icon } from "./icons";
import styles from "./Shell.module.css";

/**
 * The sidebar inside a settings page (ADR-0203): "← Settings" back to the
 * Settings page, then the page one is on, marked current, with a word when
 * it needs someone. The Settings page lists and searches the others.
 */
export function SettingsSidebar({ pathname }: { pathname: string }) {
  const { statuses } = useSettingsStatuses();
  // Kept in every link, as in the app sidebar, so the app finds it again.
  const scope = useScope();
  const current = currentSettingsEntry(pathname);
  const status = current && statuses[current.id];

  return (
    <>
      <Link href={scopedHref(SETTINGS_PATH, scope)} className={styles.item} aria-label={t("shell.settings.backTo")}>
        <Icon name="back" />
        <span className={styles.text}>{t("shell.nav.settings")}</span>
      </Link>
      {current && (
        <Link href={scopedHref(current.href, scope)} className={styles.item} aria-current="page">
          <Icon name={current.icon} />
          <span className={cx(styles.text, styles.ellipsis)}>{t(current.label)}</span>
          {needsAttention(status) && (
            <span className={styles.flag}>
              <Label tone={status!.tone} small>
                {status!.tone === "bad" ? t("common.state.critical") : t("common.state.warning")}
              </Label>
            </span>
          )}
        </Link>
      )}
    </>
  );
}
