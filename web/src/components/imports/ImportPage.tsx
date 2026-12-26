"use client";

import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useState } from "react";

import { rich, t } from "@/i18n";
import {
  ApiError,
  type ImportRun,
  type ImportSource,
  type Site,
  api,
  describeError,
} from "@/lib/api";
import {
  LISTS,
  countsText,
  createdAnything,
  itemTitles,
  leftOut,
  toCreate,
} from "@/lib/imports";
import { formatBytes, formatDateTime, formatNumber } from "@/lib/format";
import { fileBody } from "@/lib/importFile";
import { isAdministrator, multiSite, useMe } from "@/lib/me";
import { browserTimeZone, timeZones } from "@/lib/onCall";
import { TOKENS_PATH } from "@/lib/routes";
import { useUrlParams } from "@/lib/urlState";
import { SegmentedControl } from "@/components/ui/SegmentedControl";

import { Button, fieldClass } from "../ui/Button";
import { cx } from "../ui/cx";
import { InlineConfirm } from "../ui/InlineConfirm";
import {
  Banner,
  ErrorState,
  LoadingBlock,
  NoPermission,
  PageHeader,
} from "../ui/PageState";
import { Label } from "../ui/StatusLabel";
import type { Tone } from "../ui/tone";
import o from "../Onboarding.module.css";
import { ItemLists, LINES, LIST_TONES } from "./ItemLists";
import styles from "./Imports.module.css";

/** `/settings/import/`: moving from another monitoring tool (ADR-0146). Administrators only. */
export function ImportPage() {
  const me = useMe();
  if (!isAdministrator(me)) {
    return (
      <NoPermission title={t("imports.noPermission")}>
        {t("imports.noPermissionNote")}
      </NoPermission>
    );
  }
  return <Imports />;
}

function Imports() {
  const [params, setParams] = useUrlParams();
  const id = params.get("id");
  // The preview just read: its page opens without asking for it again.
  const [read, setRead] = useState<ImportRun | null>(null);
  return (
    <div className={o.column}>
      <div className={o.head}>
        <PageHeader title={t("imports.title")} />
        <p className={o.lead}>{t("imports.intro")}</p>
      </div>
      {id ? (
        <RunView
          key={id}
          id={id}
          read={read?.id === id ? read : null}
          onClose={() => {
            setRead(null);
            setParams({ id: null });
          }}
        />
      ) : (
        <>
          <StartForm
            onPreview={(run) => {
              setRead(run);
              setParams({ id: run.id });
            }}
          />
          <History onOpen={(run) => setParams({ id: run.id })} />
        </>
      )}
    </div>
  );
}

/** The label of a connection field, from the catalog, or its key. */
function fieldLabel(key: string): string {
  const text = (t as (key: string) => string)(`imports.field.${key}`);
  return text === `imports.field.${key}` ? key : text;
}

function StartForm({ onPreview }: { onPreview: (run: ImportRun) => void }) {
  const me = useMe();
  const formId = useId();
  const [sources, setSources] = useState<ImportSource[] | null>(null);
  const [sites, setSites] = useState<Site[]>([]);
  const [loadError, setLoadError] = useState<unknown>(null);
  const [sourceId, setSourceId] = useState("");
  const [siteId, setSiteId] = useState("");
  const [zone, setZone] = useState(browserTimeZone);
  const [mode, setMode] = useState<"files" | "connect">("files");
  const [editing, setEditing] = useState(false);
  const [files, setFiles] = useState<File[]>([]);
  const [fields, setFields] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const controller = new AbortController();
    Promise.all([
      api.importSources(controller.signal),
      api.sites(controller.signal),
    ])
      .then(([s, list]) => {
        setSources(s.sources);
        setSites(list.sites);
        const first = s.sources[0];
        if (first) setSourceId((current) => current || first.id);
        const firstSite = list.sites[0];
        if (firstSite) setSiteId((current) => current || firstSite.id);
      })
      .catch((e: unknown) => {
        if (!controller.signal.aborted) setLoadError(e);
      });
    return () => controller.abort();
  }, []);

  const source = sources?.find((s) => s.id === sourceId) ?? null;
  // A source that reads no files only connects, and the other way round.
  const shownMode =
    source && source.extensions.length === 0
      ? "connect"
      : source && source.connect.length === 0
        ? "files"
        : mode;

  if (loadError)
    return (
      <ErrorState
        what={t("imports.what.sources")}
        error={describeError(loadError)}
      />
    );
  if (!sources) return <LoadingBlock />;
  if (sources.length === 0)
    return <Banner tone="plain">{t("imports.noSources")}</Banner>;

  async function read() {
    if (!source) return;
    const size = files.reduce((sum, file) => sum + file.size, 0);
    if (shownMode === "files" && size > source.max_bytes) {
      setError(
        t("imports.start.tooLarge", {
          size: formatBytes(size),
          max: formatBytes(source.max_bytes),
        }),
      );
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const body =
        shownMode === "files"
          ? { files: await Promise.all(files.map(fileBody)) }
          : {
              connection: Object.fromEntries(
                Object.entries(fields).filter(([, v]) => v.trim() !== ""),
              ),
            };
      const run = await api.previewImport({
        source: source.id,
        ...(multiSite(me) && siteId ? { site_id: siteId } : {}),
        time_zone: zone,
        ...body,
      });
      // The token is not kept once read.
      setFields((current) =>
        Object.fromEntries(
          Object.entries(current).filter(
            ([k]) => !source.connect.find((f) => f.key === k)?.secret,
          ),
        ),
      );
      onPreview(run);
    } catch (e) {
      setError(
        e instanceof ApiError && e.status < 500 ? e.message : describeError(e),
      );
    } finally {
      setBusy(false);
    }
  }

  const ready =
    shownMode === "files"
      ? files.length > 0
      : source?.connect.every(
          (f) => f.optional || (fields[f.key] ?? "").trim() !== "",
        );
  const siteName = (sites.find((site) => site.id === siteId) ?? sites[0])?.name;
  const extensions = source?.extensions.map((e) => `.${e}`) ?? [];

  return (
    <>
      <section className={o.card} aria-labelledby={`${formId}-title`}>
        <h2 id={`${formId}-title`} className={o.cardTitle}>
          {t("imports.start.which")}
        </h2>
        <div className={o.tiles} role="radiogroup" aria-labelledby={`${formId}-title`}>
          {sources.map((s) => (
            <label key={s.id} className={cx(o.tile, s.id === sourceId && o.tileOn)}>
              <input
                type="radio"
                name={`${formId}-source`}
                value={s.id}
                checked={s.id === sourceId}
                onChange={() => setSourceId(s.id)}
              />
              {s.name}
            </label>
          ))}
        </div>
        <div className={cx(o.row, o.divider)}>
          <h3 id={`${formId}-config`} className={o.cardTitle}>
            {t("imports.start.yours")}
          </h3>
          {source && source.extensions.length > 0 && source.connect.length > 0 && (
            <SegmentedControl
              label={t("imports.start.how")}
              options={[
                { value: "files", label: t("imports.start.filesShort") },
                { value: "connect", label: t("imports.start.apiShort") },
              ]}
              value={mode}
              onChange={setMode}
            />
          )}
        </div>
        {source && shownMode === "files" && (
          <DropZone
            label={t("imports.start.chooseFiles")}
            hint={[
              t("imports.start.dropHint"),
              extensions.join(", "),
              ...(source.many_files ? [t("imports.start.many")] : []),
            ].join(" · ")}
            accept={extensions.join(",")}
            multiple={source.many_files}
            files={files}
            onFiles={setFiles}
          />
        )}
        {source && shownMode === "connect" && (
          <>
            {source.connect.map((field) => (
              <label key={field.key} className={o.field}>
                <span className={o.label}>
                  {fieldLabel(field.key)}{" "}
                  {field.optional && (
                    <span className={o.count}>
                      {t("imports.start.optional")}
                    </span>
                  )}
                </span>
                <input
                  className={cx(fieldClass, o.input)}
                  type={field.secret ? "password" : "text"}
                  autoComplete={field.secret ? "new-password" : "off"}
                  spellCheck={false}
                  placeholder={field.placeholder}
                  value={fields[field.key] ?? ""}
                  onChange={(e) =>
                    setFields((current) => ({
                      ...current,
                      [field.key]: e.target.value,
                    }))
                  }
                />
              </label>
            ))}
            <p className={o.hint}>{t("imports.start.readOnly")}</p>
          </>
        )}
        <div className={o.row}>
          <span className={o.muted}>
            {siteName
              ? rich("imports.start.where", {
                  site: <strong className={o.strong}>{siteName}</strong>,
                  zone: <strong className={o.strong}>{zone.replaceAll("_", " ")}</strong>,
                })
              : rich("imports.start.whereZone", {
                  zone: <strong className={o.strong}>{zone.replaceAll("_", " ")}</strong>,
                })}
          </span>
          <Button
            size="small"
            aria-expanded={editing}
            aria-controls={`${formId}-where`}
            onClick={() => setEditing(!editing)}
          >
            {t("imports.start.change")}
          </Button>
        </div>
        {editing && (
          <div id={`${formId}-where`} className={o.options}>
            <div className={multiSite(me) ? o.grid : undefined}>
              {multiSite(me) && (
                <label className={o.field}>
                  <span className={o.label}>{t("imports.start.site")}</span>
                  <select
                    className={cx(fieldClass, o.input)}
                    value={siteId}
                    onChange={(e) => setSiteId(e.target.value)}
                  >
                    {sites.map((site) => (
                      <option key={site.id} value={site.id}>
                        {site.name}
                      </option>
                    ))}
                  </select>
                </label>
              )}
              <label className={o.field}>
                <span className={o.label}>{t("imports.start.zone")}</span>
                <select
                  className={cx(fieldClass, o.input)}
                  value={zone}
                  onChange={(e) => setZone(e.target.value)}
                >
                  {timeZones(zone).map((z) => (
                    <option key={z} value={z}>
                      {z.replaceAll("_", " ")}
                    </option>
                  ))}
                </select>
              </label>
            </div>
            <p className={o.hint}>{t("imports.start.zoneNote")}</p>
          </div>
        )}
        {error && (
          <p className={o.error} role="alert">
            {error}
          </p>
        )}
      </section>
      <div className={cx(o.actions, o.end)}>
        <Button
          variant="k"
          disabled={!ready || busy}
          onClick={() => void read()}
        >
          {busy ? t("imports.start.reading") : t("imports.start.read")}
        </Button>
      </div>
    </>
  );
}

/**
 * The export files, dropped or chosen: a dashed zone that is the file
 * input's label, then the names of those chosen.
 */
function DropZone({
  label,
  hint,
  accept,
  multiple,
  files,
  onFiles,
}: {
  label: string;
  hint: string;
  accept: string;
  multiple: boolean;
  files: File[];
  onFiles: (files: File[]) => void;
}) {
  const [over, setOver] = useState(false);
  return (
    <div className={o.field}>
    <label
      className={cx(o.drop, over && o.dropOver)}
      onDragOver={(e) => {
        e.preventDefault();
        setOver(true);
      }}
      onDragLeave={() => setOver(false)}
      onDrop={(e) => {
        e.preventDefault();
        setOver(false);
        const dropped = Array.from(e.dataTransfer.files);
        if (dropped.length > 0) onFiles(multiple ? dropped : dropped.slice(0, 1));
      }}
    >
      <svg
        className={o.dropIcon}
        width="28"
        height="28"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
        aria-hidden="true"
      >
        <path d="M12 16V4M7 9l5-5 5 5M4 16v3a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-3" />
      </svg>
      <span className={o.dropTitle}>{t("imports.start.drop")}</span>
      <span className={o.muted}>{hint}</span>
      <input
        type="file"
        aria-label={label}
        multiple={multiple}
        accept={accept}
        onChange={(e) => onFiles(Array.from(e.target.files ?? []))}
      />
    </label>
    {files.length > 0 && (
      <ul className={o.files} aria-label={t("imports.start.chosen", { count: files.length })}>
        {files.map((file) => (
          <li key={`${file.name}-${file.size}`} className={cx(o.tag, o.tagNeutral)}>
            {file.name}
          </li>
        ))}
      </ul>
    )}
    </div>
  );
}

function History({ onOpen }: { onOpen: (run: ImportRun) => void }) {
  const [runs, setRuns] = useState<ImportRun[] | null>(null);
  const [error, setError] = useState<unknown>(null);
  useEffect(() => {
    const controller = new AbortController();
    api
      .imports(controller.signal)
      .then((list) => setRuns(list.imports))
      .catch((e: unknown) => {
        if (!controller.signal.aborted) setError(e);
      });
    return () => controller.abort();
  }, []);
  if (error)
    return (
      <ErrorState
        what={t("imports.what.history")}
        error={describeError(error)}
      />
    );
  if (!runs || runs.length === 0) return null;
  return (
    <section className={styles.box} aria-labelledby="imports-history">
      <h2 id="imports-history" className={styles.title}>
        {t("imports.history.title")}
      </h2>
      <ul className={styles.history}>
        {runs.map((run) => (
          <li key={run.id} className={styles.historyRow}>
            <span>
              <strong>{run.source_name}</strong> · {run.input} ·{" "}
              {formatDateTime(run.created_at)}
              {run.created_by ? ` · ${run.created_by}` : ""}
            </span>
            <StateLabel run={run} />
            <Button size="small" onClick={() => onOpen(run)}>
              {t("imports.history.open")}
            </Button>
          </li>
        ))}
      </ul>
    </section>
  );
}

function StateLabel({ run }: { run: ImportRun }) {
  const tone: Tone =
    run.state === "confirmed"
      ? "ok"
      : run.state === "undone"
        ? "neutral"
        : "info";
  return (
    <Label tone={tone} small>
      {t(`imports.state.${run.state}`)}
    </Label>
  );
}

function RunView({
  id,
  read,
  onClose,
}: {
  id: string;
  /** The run, when the page has it already. */
  read: ImportRun | null;
  onClose: () => void;
}) {
  const [run, setRun] = useState<ImportRun | null>(read);
  const [error, setError] = useState<unknown>(null);
  const load = useCallback(
    (signal?: AbortSignal) =>
      api
        .importRun(id, signal)
        .then(setRun)
        .catch((e: unknown) => {
          if (!signal?.aborted) setError(e);
        }),
    [id],
  );
  useEffect(() => {
    if (read) return;
    const controller = new AbortController();
    void load(controller.signal);
    return () => controller.abort();
  }, [load, read]);

  if (error) {
    return (
      <>
        <ErrorState what={t("imports.what.run")} error={describeError(error)} />
        <div className={styles.buttons}>
          <Button onClick={onClose}>{t("imports.back")}</Button>
        </div>
      </>
    );
  }
  if (!run) return <LoadingBlock />;
  return run.state === "preview" ? (
    <Preview run={run} onDone={setRun} onClose={onClose} />
  ) : (
    <Done run={run} onChanged={setRun} onClose={onClose} />
  );
}

function Preview({
  run,
  onDone,
  onClose,
}: {
  run: ImportRun;
  onDone: (run: ImportRun) => void;
  onClose: () => void;
}) {
  const me = useMe();
  const items = useMemo(() => run.items ?? [], [run.items]);
  const [unticked, setUnticked] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const out = useMemo(() => leftOut(items, unticked), [items, unticked]);
  const count = useMemo(() => toCreate(items, out), [items, out]);

  const tick = useCallback((ids: readonly string[], on: boolean) => {
    setUnticked((current) => {
      const next = new Set(current);
      for (const id of ids)
        if (on) next.delete(id);
        else next.add(id);
      return next;
    });
  }, []);

  async function confirm() {
    setBusy(true);
    setError(null);
    try {
      onDone(await api.confirmImport(run.id, [...unticked]));
    } catch (e) {
      setError(
        e instanceof ApiError && e.status < 500 ? e.message : describeError(e),
      );
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <section className={styles.box} aria-labelledby="import-preview">
        <div className={styles.boxHeader}>
          <h2 id="import-preview" className={styles.title}>
            {t("imports.preview.title", {
              source: run.source_name,
              input: run.input,
            })}
          </h2>
          <StateLabel run={run} />
        </div>
        <p className={styles.note}>
          {multiSite(me) &&
            `${t("imports.preview.where", { site: run.site_name })} `}
          {run.expires_at &&
            t("imports.preview.until", {
              when: formatDateTime(run.expires_at),
            })}
        </p>
        <ul className={styles.counts}>
          {LISTS.map((list) => (
            <li key={list}>
              <Label tone={LIST_TONES[list]} small>
                {t(`imports.list.${list}`)}
              </Label>{" "}
              {formatNumber(run.counts[list])}
            </li>
          ))}
          <li>{t("imports.preview.present", { count: run.counts.present })}</li>
        </ul>
        {error && (
          <p className={styles.error} role="alert">
            {error}
          </p>
        )}
        <div className={styles.buttons}>
          <Button
            variant="k"
            disabled={busy || count === 0}
            onClick={() => void confirm()}
          >
            {busy
              ? t("imports.preview.creating")
              : t("imports.preview.create", { count })}
          </Button>
          <Button onClick={onClose}>{t("imports.preview.cancel")}</Button>
        </div>
        <p className={styles.note}>{t("imports.preview.nothingYet")}</p>
      </section>
      <ItemLists items={items} out={out} unticked={unticked} onTick={tick} />
    </>
  );
}

function Done({
  run,
  onChanged,
  onClose,
}: {
  run: ImportRun;
  onChanged: (run: ImportRun) => void;
  onClose: () => void;
}) {
  const result = run.result;
  const items = useMemo(() => run.items ?? [], [run.items]);
  const failed = result?.failed;
  const failures = useMemo(() => {
    if (!failed?.length) return [];
    const byId = new Map(items.map((item) => [item.id, item]));
    const titleOf = itemTitles(items);
    return failed.map((f) => {
      const item = byId.get(f.item);
      return { id: f.item, title: item ? titleOf(item) : f.item, error: f.error };
    });
  }, [failed, items]);
  const [failuresShown, setFailuresShown] = useState(LINES);
  const servers = result?.created.server ?? 0;
  return (
    <>
      <section
        className={styles.box}
        aria-labelledby="import-done"
        aria-live="polite"
      >
        <div className={styles.boxHeader}>
          <h2 id="import-done" className={styles.title}>
            {t("imports.preview.title", {
              source: run.source_name,
              input: run.input,
            })}
          </h2>
          <StateLabel run={run} />
        </div>
        {result && (
          <>
            <p className={styles.note}>
              {createdAnything(result)
                ? t("imports.done.created", {
                    what: countsText(result.created),
                  })
                : t("imports.done.nothing")}{" "}
              {result.present > 0 &&
                t("imports.done.present", { count: result.present })}{" "}
              {result.skipped > 0 &&
                t("imports.done.skipped", { count: result.skipped })}
            </p>
            {result.failed.length > 0 && (
              <Banner tone="warn">
                {t("imports.done.failed", { count: result.failed.length })}
                <ul className={styles.failed}>
                  {failures.slice(0, failuresShown).map((f) => (
                    <li key={f.id}>
                      {f.title}: {f.error}
                    </li>
                  ))}
                </ul>
                {failures.length > failuresShown && (
                  <Button
                    size="small"
                    onClick={() => setFailuresShown(failuresShown + LINES)}
                  >
                    {t("imports.more", {
                      count: Math.min(failures.length - failuresShown, LINES),
                    })}
                  </Button>
                )}
              </Banner>
            )}
            {run.state === "confirmed" && servers > 0 && (
              <Banner tone="info">
                {t("imports.done.agents", { count: servers })}{" "}
                <Link href={TOKENS_PATH}>{t("imports.done.addServers")}</Link>
              </Banner>
            )}
            {run.state === "undone" && (
              <p className={styles.note}>
                {t("imports.done.removed", {
                  what: countsText(result.removed),
                })}{" "}
                {result.kept_servers.length > 0 &&
                  t("imports.done.kept", {
                    names: result.kept_servers.join(", "),
                  })}
              </p>
            )}
          </>
        )}
        <div className={styles.buttons}>
          {run.state === "confirmed" && (
            <InlineConfirm
              trigger={t("imports.undo.trigger")}
              title={t("imports.undo.title")}
              consequence={t("imports.undo.consequence")}
              confirmLabel={t("imports.undo.confirm")}
              onConfirm={async () => onChanged(await api.undoImport(run.id))}
              describeError={(e) =>
                e instanceof ApiError && e.status < 500
                  ? e.message
                  : describeError(e)
              }
            />
          )}
          <Button onClick={onClose}>{t("imports.back")}</Button>
        </div>
      </section>
      <ItemLists items={items} />
    </>
  );
}
