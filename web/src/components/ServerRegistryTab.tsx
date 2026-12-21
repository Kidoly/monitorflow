"use client";

import { type FormEvent, type ReactNode, useCallback, useState } from "react";

import { t } from "@/i18n";
import {
  type RegistrySubkey,
  type RegistryType,
  type RegistryValue,
  type ServerDetail,
  api,
  describeError,
} from "@/lib/api";
import { errorCode } from "@/lib/files";
import { formatNumber } from "@/lib/format";
import { WRITABLE, childPath, crumbs, dataProblem, matchesName } from "@/lib/registry";
import { usePolledData } from "@/lib/usePolledData";
import { Button, fieldClass } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { type Column, DataTable } from "@/components/ui/DataTable";
import { Field, FieldRow, FormActions, FormCard } from "@/components/ui/Form";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { Banner, EmptyState, ErrorState, SkeletonLines, StaleBanner } from "@/components/ui/PageState";
import { RowMenu } from "@/components/ui/RowMenu";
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

/** What the value form edits: a new value, or one of the key's. */
type Editing = { value: RegistryValue | null };

/** The Registry tab (ADR-0241): a Windows server's keys and values, and changing them. */
export function ServerRegistryTab({ server }: { server: ServerDetail }) {
  const [path, setPath] = useState("");
  const [filter, setFilter] = useState("");
  const [editing, setEditing] = useState<Editing | null>(null);
  const [creating, setCreating] = useState(false);
  const [deleting, setDeleting] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const fetcher = useCallback((signal: AbortSignal) => api.registry(server.id, path, signal), [server.id, path]);
  // Paused while a form or a question is open, so nothing moves under the pointer.
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(fetcher, {
    enabled: editing === null && !creating && deleting === null,
  });

  function open(next: string) {
    setPath(next);
    setFilter("");
    setEditing(null);
    setCreating(false);
    setDeleting(null);
  }

  function done(message: string) {
    setNotice(message);
    setEditing(null);
    setCreating(false);
    setDeleting(null);
    refresh();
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
  const changes = key.can_change && !key.protected && path !== "";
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
      <p className={styles.intro}>
        {t("registry.intro", { account: key.account })}{" "}
        {key.can_change ? t("registry.intro.canChange") : t("registry.intro.cannotChange")}
      </p>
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
            {changes && (
              <>
                <Button size="small" onClick={() => (setCreating(true), setEditing(null))}>
                  {t("registry.newKey")}
                </Button>
                <Button size="small" onClick={() => (setEditing({ value: null }), setCreating(false))}>
                  {t("registry.newValue")}
                </Button>
              </>
            )}
          </>
        }
      />
      {stale && updatedAt && <StaleBanner error={explain(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
      {key.can_change && key.protected && path !== "" && <Banner tone="info">{t("registry.protected")}</Banner>}
      {key.truncated && <Banner tone="info">{t("registry.truncated")}</Banner>}
      {notice && (
        <Banner tone="ok" role="status">
          {notice}
        </Banner>
      )}
      {creating && (
        <NewKey
          parent={path}
          onCancel={() => setCreating(false)}
          onCreate={async (name) => {
            const made = await api.createRegistryKey(server.id, childPath(path, name));
            done(made.message);
          }}
        />
      )}
      {editing && (
        <ValueForm
          path={path}
          value={editing.value}
          onCancel={() => setEditing(null)}
          onSave={async (name, type, data) => {
            const set = await api.setRegistryValue(server.id, { key: path, name, type, data });
            done(set.message);
          }}
        />
      )}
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
          rowActions={(k) =>
            changes &&
            !k.protected && (
              <RowMenu
                label={t("registry.keyMenu", { name: k.name })}
                items={[{ label: t("registry.deleteKey"), danger: true, onSelect: () => setDeleting(k.path) }]}
              />
            )
          }
          rowDetail={(k) =>
            deleting === k.path && (
              <InlineConfirm
                title={t("registry.deleteKey.title", { name: k.name })}
                trigger={t("registry.deleteKey")}
                consequence={t("registry.deleteKey.consequence")}
                confirmLabel={t("registry.deleteKey.confirm", { name: k.name })}
                describeError={explain}
                onClose={() => setDeleting(null)}
                onConfirm={async () => {
                  const gone = await api.deleteRegistryKey(server.id, k.path, true);
                  done(gone.message);
                }}
              />
            )
          }
        />
      )}
      {path !== "" && values.length > 0 && (
        <DataTable
          label={t("registry.values.label", { key: path })}
          columns={valueColumns}
          rows={values}
          rowKey={(v) => `value:${v.name}`}
          summary={(shown, total) => t("registry.values.summary", { shown: formatNumber(shown), total: formatNumber(total) })}
          rowActions={(v) =>
            changes && (
              <RowMenu
                label={t("registry.valueMenu", { name: shownName(v.name) })}
                items={[
                  ...(v.cut || !WRITABLE.includes(v.type as RegistryType)
                    ? []
                    : [{ label: t("registry.change"), onSelect: () => (setEditing({ value: v }), setCreating(false)) }]),
                  { label: t("registry.deleteValue"), danger: true, onSelect: () => setDeleting(`value:${v.name}`) },
                ]}
              />
            )
          }
          rowDetail={(v) =>
            deleting === `value:${v.name}` && (
              <InlineConfirm
                title={t("registry.deleteValue.title", { name: shownName(v.name) })}
                trigger={t("registry.deleteValue")}
                consequence={t("registry.deleteValue.consequence")}
                confirmLabel={t("registry.deleteValue.confirm", { name: shownName(v.name) })}
                describeError={explain}
                onClose={() => setDeleting(null)}
                onConfirm={async () => {
                  const gone = await api.deleteRegistryValue(server.id, path, v.name);
                  done(gone.message);
                }}
              />
            )
          }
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

/** New key: its name under the key shown. */
function NewKey({ parent, onCreate, onCancel }: { parent: string; onCreate: (name: string) => Promise<void>; onCancel: () => void }) {
  const [name, setName] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function submit(event: FormEvent) {
    event.preventDefault();
    const clean = name.trim();
    if (!clean || clean.includes("\\") || clean.length > 255) return setError(t("registry.newKey.invalid"));
    setBusy(true);
    try {
      await onCreate(clean);
    } catch (e) {
      setError(explain(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <FormCard title={t("registry.newKey.title")} description={t("registry.newKey.under", { key: parent })} onSubmit={(e) => void submit(e)}>
      <Field label={t("registry.newKey.name")} error={error ?? undefined}>
        <input className={fieldClass} value={name} autoFocus spellCheck={false} onChange={(e) => setName(e.target.value)} />
      </Field>
      <FormActions>
        <Button variant="k" type="submit" disabled={busy}>
          {t("registry.newKey.create")}
        </Button>
        <Button variant="ghost" onClick={onCancel}>
          {t("registry.cancel")}
        </Button>
      </FormActions>
    </FormCard>
  );
}

/** New value, or a value's Change: its name (new only), type and data. */
function ValueForm({
  path,
  value,
  onSave,
  onCancel,
}: {
  path: string;
  value: RegistryValue | null;
  onSave: (name: string, type: RegistryType, data: string) => Promise<void>;
  onCancel: () => void;
}) {
  const [name, setName] = useState(value?.name ?? "");
  const [type, setType] = useState<RegistryType>((value?.type as RegistryType | undefined) ?? "REG_SZ");
  const [data, setData] = useState(value?.data ?? "");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const problem = dataProblem(type, data);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (problem) return;
    setBusy(true);
    try {
      await onSave(name, type, data);
    } catch (e) {
      setError(explain(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <FormCard
      title={value ? t("registry.change.title", { name: shownName(value.name) }) : t("registry.newValue.title")}
      description={t("registry.newValue.in", { key: path })}
      onSubmit={(e) => void submit(e)}
    >
      <FieldRow columns="minmax(0, 1fr) 200px">
        <Field label={t("registry.newValue.name")} hint={value ? undefined : t("registry.newValue.nameHint")}>
          <input className={fieldClass} value={name} disabled={value !== null} spellCheck={false} onChange={(e) => setName(e.target.value)} />
        </Field>
        <Field label={t("registry.newValue.type")}>
          <select className={fieldClass} value={type} onChange={(e) => setType(e.target.value as RegistryType)}>
            {WRITABLE.map((w) => (
              <option key={w} value={w}>
                {w}
              </option>
            ))}
          </select>
        </Field>
      </FieldRow>
      <Field label={t("registry.newValue.data")} hint={t(`registry.hint.${type}`)} error={problem ? t(`registry.problem.${problem}`) : (error ?? undefined)}>
        {type === "REG_MULTI_SZ" ? (
          <textarea className={cx(fieldClass, styles.mono)} rows={4} value={data} spellCheck={false} onChange={(e) => setData(e.target.value)} />
        ) : (
          <input className={cx(fieldClass, styles.mono)} value={data} spellCheck={false} onChange={(e) => setData(e.target.value)} />
        )}
      </Field>
      <FormActions>
        <Button variant="k" type="submit" disabled={busy || problem !== null}>
          {value ? t("registry.change.save") : t("registry.newValue.create")}
        </Button>
        <Button variant="ghost" onClick={onCancel}>
          {t("registry.cancel")}
        </Button>
      </FormActions>
    </FormCard>
  );
}
