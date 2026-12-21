"use client";

import { type FormEvent, useCallback, useState } from "react";

import { t } from "@/i18n";
import {
  type ExclusionManager,
  type PackageExclusion,
  type ServerDetail,
  type Site,
  api,
  describeError,
} from "@/lib/api";
import { THIRD_PARTY_MANAGERS, managerFits } from "@/lib/campaigns";
import { administersCustomer, useMe } from "@/lib/me";
import { usePolledData } from "@/lib/usePolledData";

import styles from "./PackageSources.module.css";
import { Button, fieldClass } from "./ui/Button";
import { type Column, DataTable } from "./ui/DataTable";
import { Banner, ErrorState, LoadingBlock } from "./ui/PageState";
import { TableBox } from "./ui/TableBox";

/** Whose exclusions: a site's, or a server's with its site's under them. */
type Owner =
  | { kind: "site"; id: string; name: string; customerId: string }
  | { kind: "server"; id: string; name: string; customerId: string; osFamily: string };

interface Row {
  rule: PackageExclusion;
  fromSite: boolean;
}

const MANAGERS: ExclusionManager[] = ["os", ...THIRD_PARTY_MANAGERS];

/** The kinds a server's exclusions can reach: its OS's and its platform's managers. */
function managersOf(owner: Owner): ExclusionManager[] {
  if (owner.kind === "site") return MANAGERS;
  return MANAGERS.filter((m) => m === "os" || managerFits(m, owner.osFamily));
}

function placeholder(manager: ExclusionManager, owner: Owner): string {
  if (manager !== "os") return t(`exclusions.placeholder.${manager}`);
  if (owner.kind === "site") return t("exclusions.placeholder.os");
  return owner.osFamily === "windows" ? t("exclusions.placeholder.osWindows") : t("exclusions.placeholder.osLinux");
}

const same = (a: PackageExclusion, b: PackageExclusion) => a.manager === b.manager && a.pattern === b.pattern;

/** The Exclusions section of a site's page (ADR-0237). */
export function SiteUpdateExclusions({ site }: { site: Site }) {
  return <UpdateExclusions owner={{ kind: "site", id: site.id, name: site.name, customerId: site.customer_id }} />;
}

/** The Exclusions section of a server's Updates tab: its own, and its site's below them. */
export function ServerUpdateExclusions({ server }: { server: ServerDetail }) {
  return (
    <UpdateExclusions
      owner={{ kind: "server", id: server.id, name: server.hostname, customerId: server.customer_id, osFamily: server.os_family }}
    />
  );
}

/**
 * What updates leave alone, listed, and for administrators of the customer added and removed.
 * Each change replaces the whole list, which the API checks and audits.
 */
function UpdateExclusions({ owner }: { owner: Owner }) {
  const me = useMe();
  const canEdit = administersCustomer(me, owner.customerId);
  const { kind, id } = owner;
  const fetcher = useCallback(
    (signal: AbortSignal) =>
      kind === "site"
        ? api.siteUpdateExclusions(id, signal).then((r) => ({ exclusions: r.exclusions, site_exclusions: [] }))
        : api.serverUpdateExclusions(id, signal),
    [kind, id],
  );
  const { data, error, refresh } = usePolledData(fetcher);
  const kinds = managersOf(owner);
  const [manager, setManager] = useState<ExclusionManager>("os");
  const [pattern, setPattern] = useState("");
  const [saving, setSaving] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);

  if (!data) {
    return error ? (
      <ErrorState what={t("exclusions.what")} error={describeError(error)} onRetry={refresh} />
    ) : (
      <LoadingBlock label={t("exclusions.loading")} />
    );
  }

  const own = data.exclusions;
  const save = async (next: PackageExclusion[]) => {
    setSaving(true);
    setFailure(null);
    try {
      await (kind === "site" ? api.setSiteUpdateExclusions(id, next) : api.setServerUpdateExclusions(id, next));
      refresh();
      return true;
    } catch (e) {
      setFailure(t("exclusions.failed", { error: describeError(e) }));
      return false;
    } finally {
      setSaving(false);
    }
  };
  const add = async (event: FormEvent) => {
    event.preventDefault();
    const rule = { manager, pattern: pattern.trim() };
    if (rule.pattern === "") return;
    if (own.some((r) => same(r, rule))) {
      setPattern("");
      return;
    }
    if (await save([...own, rule])) setPattern("");
  };

  const rows: Row[] = [
    ...own.map((rule) => ({ rule, fromSite: false })),
    ...data.site_exclusions.map((rule) => ({ rule, fromSite: true })),
  ];
  const columns: Column<Row>[] = [
    {
      key: "manager",
      header: t("exclusions.column.manager"),
      cell: (r) => t(`exclusions.manager.${r.rule.manager}`),
    },
    {
      key: "pattern",
      header: t("exclusions.column.pattern"),
      cell: (r) => (r.fromSite ? `${r.rule.pattern} · ${t("exclusions.fromSite")}` : r.rule.pattern),
    },
  ];
  const note =
    kind === "site" ? t("exclusions.siteNote", { site: owner.name }) : t("exclusions.serverNote", { server: owner.name });

  return (
    <TableBox title={t("exclusions.title")}>
      <div className={styles.body}>
        <p className={styles.note}>{note}</p>
        {failure && (
          <Banner tone="bad" role="alert">
            {failure}
          </Banner>
        )}
        {rows.length === 0 ? (
          <p className={styles.dim}>{t("exclusions.none")}</p>
        ) : (
          <DataTable
            dense
            bare
            label={t("exclusions.title")}
            columns={columns}
            rows={rows}
            rowKey={(r) => `${r.fromSite ? "site" : "own"}:${r.rule.manager}:${r.rule.pattern}`}
            rowMuted={(r) => r.fromSite}
            rowActions={(r) =>
              canEdit && !r.fromSite ? (
                <Button
                  size="small"
                  disabled={saving}
                  aria-label={t("exclusions.removeLabel", { pattern: r.rule.pattern })}
                  onClick={() => void save(own.filter((o) => !same(o, r.rule)))}
                >
                  {t("exclusions.remove")}
                </Button>
              ) : null
            }
          />
        )}
        {canEdit && (
          <form className={styles.actions} onSubmit={add}>
            <select
              className={fieldClass}
              aria-label={t("exclusions.column.manager")}
              value={manager}
              onChange={(e) => setManager(e.target.value as ExclusionManager)}
            >
              {kinds.map((m) => (
                <option key={m} value={m}>
                  {t(`exclusions.manager.${m}`)}
                </option>
              ))}
            </select>
            <input
              className={fieldClass}
              aria-label={t("exclusions.column.pattern")}
              value={pattern}
              onChange={(e) => setPattern(e.target.value)}
              placeholder={placeholder(manager, owner)}
              spellCheck={false}
              autoComplete="off"
            />
            <Button type="submit" disabled={saving || pattern.trim() === ""}>
              {saving ? t("exclusions.saving") : t("exclusions.add")}
            </Button>
          </form>
        )}
        {canEdit && <p className={styles.note}>{t("exclusions.hint")}</p>}
      </div>
    </TableBox>
  );
}
