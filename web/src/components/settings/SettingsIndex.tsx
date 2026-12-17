"use client";

import Link from "next/link";
import { useEffect, useId, useRef, useState } from "react";

import { type PlainKey, rich, t } from "@/i18n";
import type { Me } from "@/lib/api";
import { useMe } from "@/lib/me";
import { Button, ButtonLink } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { missingText } from "@/components/ui/Missing";
import { Page } from "@/components/ui/Page";
import { EmptyState, NoPermission, PageHeader } from "@/components/ui/PageState";

import { type SettingsEntry, type SettingsId, filterSettings, visibleSettings } from "./catalogue";
import styles from "./Settings.module.css";
import { type SettingsStatus, type SettingsStatuses, needsAttention, pressingFirst } from "./status";
import { useSettingsStatuses } from "./SettingsStatus";

/** The pages the top of Settings sums up in a tile, for those who see them. */
const TILES: { id: SettingsId; label: PlainKey }[] = [
  { id: "server-update", label: "settings.tile.version" },
  { id: "backups", label: "settings.backups.label" },
  { id: "certificate-authority", label: "settings.certificateAuthority.label" },
  { id: "ai", label: "settings.ai.label" },
];

/**
 * `/settings/`: what needs someone first, with the way to fix it; the
 * state of the server in four tiles; then every settings page `me` may
 * open, in groups on two columns, each with where it stands. A search
 * filters them, `/` reaching it from anywhere on the page.
 */
export function SettingsIndex() {
  const me = useMe();
  const { statuses, loaded, refresh } = useSettingsStatuses();
  const [query, setQuery] = useState("");
  const searchId = useId();
  const search = useRef<HTMLInputElement>(null);

  // Coming back here after a change shows where it stands now.
  useEffect(() => refresh(), [refresh]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "/" || e.ctrlKey || e.metaKey || e.altKey || e.defaultPrevented) return;
      const target = e.target as HTMLElement | null;
      if (target?.closest("input, textarea, select, [contenteditable]")) return;
      e.preventDefault();
      search.current?.focus();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);

  const groups = me ? visibleSettings(me) : [];
  if (!me || groups.length === 0) {
    return (
      <NoPermission title={t("settings.index.noPermission")}>
        {rich("settings.index.askAccess", { fleet: <Link href="/">{t("shell.nav.fleet")}</Link> })}
      </NoPermission>
    );
  }
  const entries = groups.flatMap((g) => g.entries);
  const pressing = pressingFirst(statuses, entries.map((e) => e.id));
  const searching = query.trim() !== "";
  const shown = filterSettings(groups, query, me);
  const columns = ([1, 2] as const).map((column) => shown.filter((g) => g.column === column)).filter((c) => c.length > 0);

  return (
    <Page>
      {/* The title, the search at its right; the search goes under it on a phone. */}
      <div className={styles.head}>
        <PageHeader title={t("shell.nav.settings")} />
        <div className={styles.search} role="search">
          <label htmlFor={searchId} className="visually-hidden">
            {t("shell.settings.search")}
          </label>
          <SearchIcon />
          <input
            ref={search}
            id={searchId}
            type="search"
            className={styles.searchField}
            placeholder={t("settings.index.searchPlaceholder")}
            aria-keyshortcuts="/"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape" && query) {
                e.preventDefault();
                setQuery("");
              }
            }}
            autoComplete="off"
            spellCheck={false}
          />
          <kbd className={styles.key} aria-hidden="true">
            /
          </kbd>
        </div>
      </div>
      {/* A search shows what it finds, right under the field. */}
      {!searching && pressing.length > 0 && (
        <AttentionBanner entry={entries.find((e) => e.id === pressing[0])!} status={statuses[pressing[0]!]!} others={pressing.length - 1} />
      )}
      {!searching && <SystemTiles entries={entries} statuses={statuses} loaded={loaded} />}
      {shown.length === 0 ? (
        <EmptyState actions={<Button onClick={() => setQuery("")}>{t("settings.index.clearSearch")}</Button>}>
          {t("settings.index.noMatch", { query: query.trim() })}
        </EmptyState>
      ) : (
        <div className={styles.columns}>
          {columns.map((column) => (
            <div key={column[0]!.heading} className={styles.column}>
              {column.map((group) => (
                <section key={group.heading} className={styles.panel} aria-labelledby={`${searchId}-${group.heading}`}>
                  <h2 id={`${searchId}-${group.heading}`} className={styles.panelTitle}>
                    {t(group.heading)}
                  </h2>
                  <ul className={styles.rows}>
                    {group.entries.map((entry) => (
                      <li key={entry.id}>
                        <SettingsRow entry={entry} me={me} status={statuses[entry.id]} />
                      </li>
                    ))}
                  </ul>
                </section>
              ))}
            </div>
          ))}
        </div>
      )}
    </Page>
  );
}

/** The most pressing page: what goes wrong, what to do, its button; and how many more need someone. */
function AttentionBanner({ entry, status, others }: { entry: SettingsEntry; status: SettingsStatus; others: number }) {
  const alert = status.alert;
  return (
    <section className={cx(styles.attention, status.tone === "bad" && styles.attentionBad)} aria-labelledby="settings-attention">
      <WarnIcon />
      <div className={styles.attentionText}>
        <strong id="settings-attention">{alert?.title ?? status.text}</strong>
        {alert?.detail && <p className={styles.attentionNote}>{alert.detail}</p>}
        {others > 0 && <p className={styles.attentionNote}>{t("settings.index.more", { count: others })}</p>}
      </div>
      <ButtonLink href={entry.href} variant="k">
        {alert?.action ?? t(entry.label)}
      </ButtonLink>
    </section>
  );
}

function WarnIcon() {
  return (
    <svg className={styles.attentionIcon} width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
      <path d="M12 9v4M12 17h.01M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z" />
    </svg>
  );
}

function SearchIcon() {
  return (
    <svg className={styles.searchIcon} width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
      <circle cx="11" cy="11" r="7" />
      <path d="m20 20-3.5-3.5" />
    </svg>
  );
}

/** Version, last backup, certificate authority and AI, each a link to its page. */
function SystemTiles({ entries, statuses, loaded }: { entries: SettingsEntry[]; statuses: SettingsStatuses; loaded: boolean }) {
  const tiles = TILES.flatMap(({ id, label }) => {
    const entry = entries.find((e) => e.id === id);
    return entry ? [{ entry, label, status: statuses[id] }] : [];
  });
  if (tiles.length === 0) return null;
  return (
    <section className={styles.tiles} aria-label={t("settings.index.system")}>
      {tiles.map(({ entry, label, status }) => (
        <Link key={entry.id} href={entry.href} className={styles.tile}>
          <span className={styles.tileLabel}>{t(label)}</span>
          {!loaded ? (
            <span className={styles.tileSkeleton} aria-hidden="true" />
          ) : (
            <span className={styles.tileValue}>
              <span className={cx(styles.dot, styles[`dot-${status?.tile ? status.tone : "neutral"}`])} aria-hidden="true" />
              <span className={styles.ellipsis}>{status?.tile ?? missingText("unknown")}</span>
            </span>
          )}
        </Link>
      ))}
    </section>
  );
}

function SettingsRow({ entry, me, status }: { entry: SettingsEntry; me: Me; status: SettingsStatus | undefined }) {
  const pressing = needsAttention(status);
  return (
    <Link href={entry.href} className={cx(styles.row, pressing && styles[`row-${status!.tone}`])}>
      <span className={styles.rowText}>
        <span className={styles.rowName}>{t(entry.label)}</span>
        {entry.description && <span className={styles.rowDescription}>{entry.description(me)}</span>}
      </span>
      {status && <StatusText status={status} />}
      <span className={styles.chevron} aria-hidden="true">
        ›
      </span>
    </Link>
  );
}

/** Where a page stands, in a few words; what needs someone also says how much to screen readers. */
function StatusText({ status }: { status: SettingsStatus }) {
  const tone = status.tone === "ok" || needsAttention(status) ? status.tone : null;
  return (
    <span className={cx(styles.rowStatus, tone && styles[tone])}>
      {needsAttention(status) && (
        <span className="visually-hidden">
          {status.tone === "bad" ? t("common.state.critical") : t("common.state.warning")},{" "}
        </span>
      )}
      {status.text}
    </span>
  );
}
