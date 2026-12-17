"use client";

import Link from "next/link";
import { useEffect, useRef, useState } from "react";

import { type PlainKey, rich, t } from "@/i18n";
import type { Me } from "@/lib/api";
import { useMe } from "@/lib/me";
import { AttentionBanner, AttentionNote } from "@/components/ui/AttentionBanner";
import { Button } from "@/components/ui/Button";
import { Card, ListRow, RowList } from "@/components/ui/Card";
import { cx } from "@/components/ui/cx";
import { missingText } from "@/components/ui/Missing";
import { Page } from "@/components/ui/Page";
import { EmptyState, NoPermission, PageHeader } from "@/components/ui/PageState";
import { SearchField } from "@/components/ui/SearchField";
import { SummaryTiles } from "@/components/ui/SummaryTiles";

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
          <SearchField
            ref={search}
            label={t("shell.settings.search")}
            width={420}
            shortcut="/"
            placeholder={t("settings.index.searchPlaceholder")}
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
        </div>
      </div>
      {/* A search shows what it finds, right under the field. */}
      {!searching && pressing.length > 0 && (
        <SettingsAttention entry={entries.find((e) => e.id === pressing[0])!} status={statuses[pressing[0]!]!} others={pressing.length - 1} />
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
                <Card key={group.heading} title={t(group.heading)} caps flush>
                  <RowList>
                    {group.entries.map((entry) => (
                      <SettingsRow key={entry.id} entry={entry} me={me} status={statuses[entry.id]} />
                    ))}
                  </RowList>
                </Card>
              ))}
            </div>
          ))}
        </div>
      )}
    </Page>
  );
}

/** The most pressing page: what goes wrong, what to do, its button; and how many more need someone. */
function SettingsAttention({ entry, status, others }: { entry: SettingsEntry; status: SettingsStatus; others: number }) {
  const alert = status.alert;
  return (
    <AttentionBanner
      tone={status.tone === "bad" ? "bad" : "warn"}
      title={alert?.title ?? status.text}
      action={{ href: entry.href, label: alert?.action ?? t(entry.label) }}
    >
      {alert?.detail && <AttentionNote>{alert.detail}</AttentionNote>}
      {others > 0 && <AttentionNote>{t("settings.index.more", { count: others })}</AttentionNote>}
    </AttentionBanner>
  );
}

/** Version, last backup, certificate authority and AI, each a link to its page. */
function SystemTiles({ entries, statuses, loaded }: { entries: SettingsEntry[]; statuses: SettingsStatuses; loaded: boolean }) {
  const tiles = TILES.flatMap(({ id, label }) => {
    const entry = entries.find((e) => e.id === id);
    if (!entry) return [];
    const status = statuses[id];
    return [
      {
        key: id,
        label: t(label),
        value: status?.tile ?? missingText("unknown"),
        tone: status?.tile ? status.tone : ("neutral" as const),
        href: entry.href,
      },
    ];
  });
  if (tiles.length === 0) return null;
  return <SummaryTiles label={t("settings.index.system")} tiles={tiles} loading={!loaded} />;
}

function SettingsRow({ entry, me, status }: { entry: SettingsEntry; me: Me; status: SettingsStatus | undefined }) {
  const tone = needsAttention(status) && (status!.tone === "warn" || status!.tone === "bad") ? status!.tone : undefined;
  return (
    <ListRow
      href={entry.href}
      title={t(entry.label)}
      description={entry.description?.(me)}
      status={status && <StatusText status={status} />}
      tone={tone}
    />
  );
}

/** Where a page stands, in a few words; what needs someone also says how much to screen readers. */
function StatusText({ status }: { status: SettingsStatus }) {
  const tone = status.tone === "ok" || needsAttention(status) ? status.tone : null;
  return (
    <span className={cx(tone && styles[tone])}>
      {needsAttention(status) && (
        <span className="visually-hidden">
          {status.tone === "bad" ? t("common.state.critical") : t("common.state.warning")},{" "}
        </span>
      )}
      {status.text}
    </span>
  );
}
