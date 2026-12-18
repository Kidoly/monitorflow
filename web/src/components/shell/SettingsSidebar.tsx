"use client";

import Link from "next/link";
import { Fragment } from "react";

import { t } from "@/i18n";
import type { Me } from "@/lib/api";
import { SETTINGS_PATH } from "@/lib/routes";
import { scopedHref, useScope } from "@/lib/scope";
import { cx } from "@/components/ui/cx";
import { Dot } from "@/components/ui/Pill";
import { currentSettingsEntry, visibleSettings } from "@/components/settings/catalogue";
import { needsAttention } from "@/components/settings/status";
import { useSettingsStatuses } from "@/components/settings/SettingsStatus";

import { Icon } from "./icons";
import styles from "./Shell.module.css";

/**
 * The sidebar inside a settings page (ADR-0203): "← Settings" back to the
 * Settings page, then every settings page the person may open, in the
 * groups and order of the Settings page, under the same small headings as
 * the app sidebar. The page one is on is marked current; a page that needs
 * someone carries a dot in its tone, the word kept for screen readers and
 * the tooltip, so the names stay whole in a narrow sidebar.
 */
export function SettingsSidebar({ me, pathname }: { me: Me; pathname: string }) {
  const { statuses } = useSettingsStatuses();
  // Kept in every link, as in the app sidebar, so the app finds it again.
  const scope = useScope();
  const current = currentSettingsEntry(pathname);

  return (
    <>
      <Link href={scopedHref(SETTINGS_PATH, scope)} className={styles.item} aria-label={t("shell.settings.backTo")}>
        <Icon name="back" />
        <span className={styles.text}>{t("shell.nav.settings")}</span>
      </Link>
      {visibleSettings(me).map((group) => (
        <Fragment key={group.heading}>
          <div className={styles.heading}>{t(group.heading)}</div>
          {group.entries.map((entry) => {
            const status = statuses[entry.id];
            return (
              <Link
                key={entry.id}
                href={scopedHref(entry.href, scope)}
                className={styles.item}
                aria-current={entry === current ? "page" : undefined}
              >
                <Icon name={entry.icon} />
                <span className={cx(styles.text, styles.ellipsis)}>{t(entry.label)}</span>
                {needsAttention(status) && (
                  <span className={styles.flag} title={stateWord(status!.tone)}>
                    <Dot tone={status!.tone} />
                    <span className="visually-hidden">{stateWord(status!.tone)}</span>
                  </span>
                )}
              </Link>
            );
          })}
        </Fragment>
      ))}
    </>
  );
}

function stateWord(tone: string): string {
  return tone === "bad" ? t("common.state.critical") : t("common.state.warning");
}
