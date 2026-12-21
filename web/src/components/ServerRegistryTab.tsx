"use client";

import { type FormEvent, type ReactNode, useCallback, useState } from "react";

import { t } from "@/i18n";
import { type RegistrySubkey, type RegistryValue, type ServerDetail, api, describeError } from "@/lib/api";
import { errorCode } from "@/lib/files";
import { formatNumber } from "@/lib/format";
import { crumbs, matchesName } from "@/lib/registry";
import { usePolledData } from "@/lib/usePolledData";
import { Button, fieldClass } from "@/components/ui/Button";
import { type Column, DataTable } from "@/components/ui/DataTable";
import { Banner, EmptyState, ErrorState, SkeletonLines, StaleBanner } from "@/components/ui/PageState";
import { SearchField } from "@/components/ui/SearchField";

import styles from "./ServerRegistryTab.module.css";
import pageStyles from "./ServerPage.module.css";

/** Why a request failed, in the reader's words; the server's own sentence otherwise. */
function explain(error: unknown): string {
  switch (errorCode(error)) {
    case "agent_busy":
      return t("registry.busy");
    case "tool_failed":
    case "invalid":
    case "not_found":
    case "protected":
      return (error as Error).message;
    default:
      return describeError(error);
  }
}

/** How the tab names a value: "(Default)" for the empty name. */
const shownName = (name: string) => name || t("registry.default");

/** The Registry tab (ADR-0241): a Windows server's keys and values. */
export function ServerRegistryTab({ server }: { server: ServerDetail }) {
  const [path, setPath] = useState("");
  const [filter, setFilter] = useState("");
  const fetcher = useCallback((signal: AbortSignal) => api.registry(server.id, path, signal), [server.id, path]);
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(fetcher);

  function open(next: string) {
    setPath(next);
    setFilter("");
  }

  // The key read is the one shown: an older answer stays only while the new one comes.
  const key = data && data.path === path ? data : undefined;
  if (!key) {
    // The same React key as below, so a path being typed stays while the key loads.
    return (
      <div className={pageStyles.tab}>
        <PathBar key="path" path={path} onOpen={open} />
        {error ? <ErrorState what={t("registry.what")} error={explain(error)} onRetry={refresh} /> : <SkeletonLines />}
      </div>
    );
  }
  const subkeys = key.subkeys.filter((k) => matchesName(k.name, filter));
  const values = key.values.filter((v) => matchesName(v.name, filter, shownName(v.name)));

  const keyColumns: Column<RegistrySubkey>[] = [
    {
      key: "name",
      header: t("registry.col.key"),
      sortValue: (k) => k.name.toLowerCase(),
      cell: (k) => (
        <button type="button" className={styles.open} onClick={() => open(k.path)}>
          {k.name}
        </button>
      ),
    },
  ];
  const valueColumns: Column<RegistryValue>[] = [
    {
      key: "name",
      header: t("registry.col.name"),
      sortValue: (v) => v.name.toLowerCase(),
      cell: (v) => <span className={v.name ? styles.name : styles.muted}>{shownName(v.name)}</span>,
    },
    { key: "type", header: t("registry.col.type"), sortValue: (v) => v.type, cell: (v) => <span className={styles.type}>{v.type}</span> },
    {
      key: "data",
      header: t("registry.col.data"),
      cell: (v) => (
        <span className={styles.stack}>
          <span className={styles.data} title={v.data}>
            {v.data || <span className={styles.muted}>{t("registry.empty")}</span>}
          </span>
          {v.cut && <span className={styles.muted}>{t("registry.cut", { size: formatNumber(v.size) })}</span>}
        </span>
      ),
    },
  ];

  return (
    <div className={pageStyles.tab}>
      <p className={styles.intro}>{t("registry.intro", { account: key.account })}</p>
      <PathBar
        key="path"
        path={path}
        onOpen={open}
        actions={
          <>
            <Button size="small" disabled={key.parent === null} onClick={() => key.parent !== null && open(key.parent)}>
              {t("registry.up")}
            </Button>
            <Button size="small" onClick={refresh}>
              {t("registry.refresh")}
            </Button>
          </>
        }
      />
      {stale && updatedAt && <StaleBanner error={explain(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
      {key.truncated && <Banner tone="info">{t("registry.truncated")}</Banner>}
      {(key.subkeys.length > 8 || key.values.length > 8) && (
        <SearchField
          label={t("registry.filter")}
          placeholder={t("registry.filter.placeholder")}
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
        />
      )}
      {subkeys.length > 0 && (
        <DataTable
          label={t("registry.keys.label", { key: path || t("registry.roots") })}
          columns={keyColumns}
          rows={subkeys}
          rowKey={(k) => k.path}
          summary={(shown, total) => t("registry.keys.summary", { shown: formatNumber(shown), total: formatNumber(total) })}
        />
      )}
      {path !== "" && values.length > 0 && (
        <DataTable
          label={t("registry.values.label", { key: path })}
          columns={valueColumns}
          rows={values}
          rowKey={(v) => `value:${v.name}`}
          summary={(shown, total) => t("registry.values.summary", { shown: formatNumber(shown), total: formatNumber(total) })}
        />
      )}
      {subkeys.length === 0 && (path === "" || values.length === 0) && (
        <EmptyState title={filter.trim() ? t("registry.noMatch") : t("registry.emptyKey")} />
      )}
    </div>
  );
}

/** The key's path as clickable parts, a field to type one, and the key's actions on one line. */
function PathBar({ path, onOpen, actions }: { path: string; onOpen: (path: string) => void; actions?: ReactNode }) {
  const [typing, setTyping] = useState<string | null>(null);

  function go(event: FormEvent) {
    event.preventDefault();
    // The server reads every spelling and says what it refuses.
    onOpen((typing ?? "").trim().replace(/\\+$/, ""));
    setTyping(null);
  }

  return (
    <div className={styles.line}>
      {typing === null ? (
        <div className={styles.where}>
          <nav aria-label={t("registry.path.label")} className={styles.crumbs}>
            {crumbs(path).map((c, i, all) => (
              <span key={c.path} className={styles.crumb}>
                {i > 1 && <span aria-hidden>\</span>}
                {i === all.length - 1 ? (
                  <strong aria-current="page">{c.label || t("registry.roots")}</strong>
                ) : (
                  <button type="button" className={styles.open} onClick={() => onOpen(c.path)}>
                    {c.label || t("registry.roots")}
                  </button>
                )}
                {i === 0 && all.length > 1 && <span aria-hidden>›</span>}
              </span>
            ))}
          </nav>
          <Button size="small" variant="ghost" onClick={() => setTyping(path)}>
            {t("registry.path.type")}
          </Button>
        </div>
      ) : (
        <form className={styles.typed} onSubmit={go}>
          <input
            className={fieldClass}
            aria-label={t("registry.path.field")}
            placeholder="HKLM\SOFTWARE"
            value={typing}
            spellCheck={false}
            autoCapitalize="none"
            autoFocus
            onChange={(e) => setTyping(e.target.value)}
            onKeyDown={(e) => e.key === "Escape" && setTyping(null)}
          />
          <Button size="small" variant="k" type="submit">
            {t("registry.path.go")}
          </Button>
          <Button size="small" variant="ghost" onClick={() => setTyping(null)}>
            {t("registry.cancel")}
          </Button>
        </form>
      )}
      {actions && <div className={styles.actions}>{actions}</div>}
    </div>
  );
}
