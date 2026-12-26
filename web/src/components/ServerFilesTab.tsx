"use client";

import { type DragEvent, type FormEvent, useCallback, useEffect, useRef, useState } from "react";

import { t } from "@/i18n";
import {
  ApiError,
  DEMO_REFUSAL,
  type FileEntry,
  type FileListing,
  type FilePreview,
  type FilesRoots,
  type ServerDetail,
  api,
  describeError,
} from "@/lib/api";
import { useBulkRunner, useSelection } from "@/lib/bulk";
import {
  type PathSystem,
  cleanPath,
  crumbs,
  downloadUrl,
  errorCode,
  foldersFirst,
  isFile,
  isFolder,
  joinPath,
  parentOf,
  uploadFile,
  validName,
} from "@/lib/files";
import { formatBytes } from "@/lib/format";
import { pushParams, useUrlParams } from "@/lib/urlState";
import { BulkBar } from "@/components/ui/BulkBar";
import { Button, fieldClass } from "@/components/ui/Button";
import { type Column, DataTable } from "@/components/ui/DataTable";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { Missing } from "@/components/ui/Missing";
import { Banner, EmptyState, ErrorState, SkeletonLines } from "@/components/ui/PageState";
import { RelativeTime } from "@/components/ui/RelativeTime";
import { RowMenu } from "@/components/ui/RowMenu";

import styles from "./ServerFilesTab.module.css";
import pageStyles from "./ServerPage.module.css";

/** Why a request failed, in the reader's words; the agent's own sentence otherwise. */
function explain(error: unknown, account: string): string {
  switch (errorCode(error)) {
    case "agent_busy":
      return t("files.busy");
    // The account on the server lacks the right, not the person's role in MonitorFlow (`forbidden`).
    case "permission_denied":
      return t("files.error.denied", { account });
    case "not_found":
      return t("files.error.notFound");
    case "exists":
      return t("files.error.exists");
    case "not_a_folder":
      return t("files.error.notFolder");
    case "not_a_file":
      return t("files.error.notFile");
    case "not_empty":
      return t("files.error.notEmpty");
    case "cross_device":
      return t("files.error.crossDevice");
    default:
      return describeError(error);
  }
}

/** `explain` for the account the tab reads as. */
type Explain = (error: unknown) => string;

/** An action chosen on rows: in place, one at a time. */
type Action = { kind: "rename"; entry: FileEntry } | { kind: "delete"; entries: FileEntry[] } | { kind: "move"; entries: FileEntry[] };

/** A file being sent, or sent. */
interface Sending {
  id: number;
  file: File;
  path: string;
  sent: number;
  state: "sending" | "done" | "failed" | "exists";
  error?: string;
}

/** Starts the browser's own download of a file, which streams to disk (ADR-0198). */
function startDownload(serverId: string, entry: FileEntry) {
  if (process.env.NEXT_PUBLIC_MONITORFLOW_DEMO === "1") throw new ApiError(405, DEMO_REFUSAL);
  const link = document.createElement("a");
  link.href = downloadUrl(serverId, entry.path!);
  link.download = entry.name;
  document.body.append(link);
  link.click();
  link.remove();
}

/** The Files tab (ADR-0198): a server's folders, as the account its terminals run as. */
export function ServerFilesTab({ server }: { server: ServerDetail }) {
  // What came back for each try and each folder, so a new one shows as loading without resetting state.
  const [rooted, setRooted] = useState<{ attempt: number; roots?: FilesRoots; error?: unknown } | null>(null);
  // The folder is in the address, so a reload keeps it and the browser's Back button goes back to it.
  const [params] = useUrlParams();
  const [listed, setListed] = useState<{ path: string; listing?: FileListing; error?: unknown } | null>(null);
  const [preview, setPreview] = useState<{ entry: FileEntry; data?: FilePreview; error?: unknown } | null>(null);
  const [action, setAction] = useState<Action | null>(null);
  const [sending, setSending] = useState<Sending[]>([]);
  const [dragging, setDragging] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const selection = useSelection();
  const fileInput = useRef<HTMLInputElement>(null);
  const nextId = useRef(0);

  const system: PathSystem = rooted?.roots?.system ?? (server.os_family === "windows" ? "windows" : "linux");

  useEffect(() => {
    const abort = new AbortController();
    api.filesRoots(server.id, abort.signal).then(
      (found) => {
        setRooted({ attempt, roots: found });
      },
      (error) => !abort.signal.aborted && setRooted({ attempt, error }),
    );
    return () => abort.abort();
  }, [server.id, attempt]);

  const path = rooted?.roots ? (cleanPath(params.get("path") ?? "", system) ?? rooted.roots.roots[0]?.path ?? "/") : null;

  // Another folder, by a click or by Back: what was chosen in the last one no longer applies.
  const [shownPath, setShownPath] = useState(path);
  if (path !== shownPath) {
    setShownPath(path);
    selection.clear();
    setAction(null);
    setPreview(null);
  }

  const load = useCallback(
    (at: string, signal?: AbortSignal) =>
      api.files(server.id, at, signal).then(
        (listing) => setListed({ path: at, listing }),
        (error) => !signal?.aborted && setListed({ path: at, error }),
      ),
    [server.id],
  );

  useEffect(() => {
    if (!path) return;
    const abort = new AbortController();
    void load(path, abort.signal);
    return () => abort.abort();
  }, [path, load]);

  const refresh = useCallback(() => {
    if (path) void load(path);
  }, [path, load]);
  const bulk = useBulkRunner<FileEntry>(selection, (e) => e.path ?? e.name, (e) => e.name, refresh);

  const roots = rooted?.attempt === attempt ? rooted.roots : undefined;
  if (rooted?.attempt === attempt && rooted.error) {
    return <ErrorState what={t("files.what")} error={explain(rooted.error, t("files.account"))} automatic={false} onRetry={() => setAttempt((n) => n + 1)} />;
  }
  if (!roots || !path) return <SkeletonLines />;
  const why = (error: unknown) => explain(error, roots.account);
  const listing = listed?.path === path ? listed.listing : undefined;
  const listError = listed?.path === path ? listed.error : undefined;

  /** Opens another folder, as a step the browser's Back button undoes. */
  function navigate(to: string) {
    if (to !== path) pushParams({ path: to });
  }

  const entries = listing?.entries ?? [];
  const chosen = entries.filter((e) => e.path && selection.selected.has(e.path));

  function open(entry: FileEntry) {
    if (!entry.path) return;
    if (isFolder(entry)) {
      navigate(entry.path);
      return;
    }
    if (!isFile(entry)) return;
    setPreview({ entry });
    api.filePreview(server.id, entry.path).then(
      (data) => setPreview((p) => (p?.entry === entry ? { entry, data } : p)),
      (error) => setPreview((p) => (p?.entry === entry ? { entry, error } : p)),
    );
  }

  function download(entry: FileEntry) {
    try {
      startDownload(server.id, entry);
    } catch (e) {
      setNotice(describeError(e));
    }
  }

  function send(files: File[]) {
    if (!path) return;
    const added = files.map((file) => ({
      id: nextId.current++,
      file,
      path: joinPath(path, file.name, system),
      sent: 0,
      state: "sending" as const,
    }));
    setSending((list) => [...added, ...list]);
    for (const item of added) void transfer(item, false);
  }

  async function transfer(item: Sending, overwrite: boolean) {
    const update = (change: Partial<Sending>) =>
      setSending((list) => list.map((s) => (s.id === item.id ? { ...s, ...change } : s)));
    if (item.file.size > roots!.max_bytes) {
      update({ state: "failed", error: t("files.upload.tooLarge", { name: item.file.name, max: formatBytes(roots!.max_bytes) }) });
      return;
    }
    update({ state: "sending", sent: 0, error: undefined });
    try {
      await uploadFile(server.id, item.path, item.file, overwrite, (sent) => update({ sent }));
      update({ state: "done", sent: item.file.size });
      refresh();
    } catch (e) {
      if (errorCode(e) === "exists") update({ state: "exists" });
      else update({ state: "failed", error: t("files.upload.failed", { name: item.file.name, error: why(e) }) });
    }
  }

  function dropped(event: DragEvent) {
    event.preventDefault();
    setDragging(false);
    const items = [...event.dataTransfer.items];
    // A dropped folder has no file of its own to send (ADR-0198: files only, for now).
    const folders = items.some((i) => i.webkitGetAsEntry?.()?.isDirectory);
    if (folders) setNotice(t("files.noFolders"));
    const files = items
      .filter((i) => i.kind === "file" && !i.webkitGetAsEntry?.()?.isDirectory)
      .map((i) => i.getAsFile())
      .filter((f): f is File => f !== null);
    if (files.length > 0) send(files);
  }

  const here = crumbs(path, system).at(-1)!.label;
  const columns: Column<FileEntry>[] = [
    {
      key: "name",
      header: t("files.col.name"),
      sortValue: (e) => e.name.toLowerCase(),
      cell: (e) =>
        action?.kind === "rename" && action.entry === e ? (
          <RenameField
            entry={e}
            system={system}
            explain={why}
            onCancel={() => setAction(null)}
            onRename={async (name) => {
              await api.moveFile(server.id, e.path!, joinPath(path, name, system));
              setAction(null);
              refresh();
            }}
          />
        ) : (
          <span className={styles.name}>
            {e.path && (isFolder(e) || isFile(e)) ? (
              <button type="button" className={styles.open} onClick={() => open(e)}>
                {e.name}
                {isFolder(e) && "/"}
              </button>
            ) : (
              <span title={e.path ? undefined : t("files.unreadable")}>{e.name}</span>
            )}
            {e.link_target && <span className={styles.sub}>{t("files.linkTo", { target: e.link_target })}</span>}
          </span>
        ),
    },
    {
      key: "size",
      header: t("files.col.size"),
      sortValue: (e) => (isFolder(e) ? -1 : e.size),
      cell: (e) => (e.kind === "file" ? formatBytes(e.size) : <Missing word="none" className={styles.muted} />),
    },
    {
      key: "modified",
      header: t("files.col.modified"),
      sortValue: (e) => e.modified_ms ?? 0,
      cell: (e) =>
        e.modified_ms ? (
          <RelativeTime value={new Date(e.modified_ms).toISOString()} now={new Date()} />
        ) : (
          <Missing word="unknown" className={styles.muted} />
        ),
    },
    {
      key: "rights",
      header: t("files.col.rights"),
      cell: (e) => (
        <span className={styles.rights}>
          {e.rights}
          {e.owner && ` ${e.owner}`}
          {e.group && ` ${e.group}`}
        </span>
      ),
    },
  ];

  return (
    <div className={pageStyles.tab}>
      <p className={styles.intro}>{t("files.intro", { account: roots.account, max: formatBytes(roots.max_bytes) })}</p>
      <PathBar
        path={path}
        system={system}
        roots={roots}
        explain={why}
        onOpen={navigate}
        onRefresh={refresh}
        onSend={() => fileInput.current?.click()}
        onCreate={async (name) => {
          await api.createFolder(server.id, joinPath(path, name, system));
          refresh();
        }}
      />
      <input
        ref={fileInput}
        type="file"
        multiple
        hidden
        aria-label={t("files.send")}
        onChange={(e) => {
          send([...(e.target.files ?? [])]);
          e.target.value = "";
        }}
      />
      {notice && (
        <Banner tone="info">
          {notice}{" "}
          <Button size="small" variant="ghost" onClick={() => setNotice(null)}>
            {t("files.preview.close")}
          </Button>
        </Banner>
      )}
      {sending.length > 0 && <SendingList list={sending} onRetry={(s, overwrite) => void transfer(s, overwrite)} onClear={() => setSending((l) => l.filter((s) => s.state === "sending"))} onKeep={(s) => setSending((l) => l.filter((x) => x.id !== s.id))} />}
      {action?.kind === "move" && (
        <MoveChooser
          serverId={server.id}
          system={system}
          explain={why}
          from={path}
          entries={action.entries}
          onCancel={() => setAction(null)}
          onMove={async (to) => {
            const moving = action.entries;
            setAction(null);
            await bulk.run(moving, {
              done: (count) => t("files.bulk.moved", { count }),
              act: async (e) => {
                await api.moveFile(server.id, e.path!, joinPath(to, e.name, system));
                return "done";
              },
            });
          }}
        />
      )}
      {action?.kind === "delete" && (
        <InlineConfirm
          title={
            action.entries.length === 1
              ? t("files.delete.title", { name: action.entries[0]!.name })
              : t("files.bulk.deleteTitle", { count: action.entries.length })
          }
          trigger={t("files.delete")}
          consequence={action.entries.some(isFolder) ? t("files.delete.folder") : t("files.delete.file")}
          confirmLabel={
            action.entries.length > 1
              ? t("files.bulk.deleteConfirm", { count: action.entries.length })
              : isFolder(action.entries[0]!)
                ? t("files.delete.confirmFolder", { name: action.entries[0]!.name })
                : t("files.delete.confirm", { name: action.entries[0]!.name })
          }
          describeError={why}
          onClose={() => setAction(null)}
          onConfirm={async () => {
            const removing = action.entries;
            if (removing.length === 1) {
              await api.deleteFile(server.id, removing[0]!.path!, isFolder(removing[0]!));
              refresh();
              return;
            }
            await bulk.run(removing, {
              done: (count) => t("files.bulk.deleted", { count }),
              act: async (e) => {
                await api.deleteFile(server.id, e.path!, isFolder(e));
                return "done";
              },
            });
          }}
        />
      )}
      {preview && <PreviewPanel preview={preview} explain={why} onClose={() => setPreview(null)} onDownload={() => download(preview.entry)} />}
      {listError ? (
        <ErrorState what={t("files.what")} error={why(listError)} automatic={false} onRetry={refresh} />
      ) : !listing ? (
        <DataTable label={t("files.table.label", { folder: here })} columns={columns} rows={[]} rowKey={(e) => e.name} loading />
      ) : (
        <div
          className={dragging ? styles.dropping : styles.drop}
          onDragOver={(e) => {
            e.preventDefault();
            setDragging(true);
          }}
          onDragLeave={() => setDragging(false)}
          onDrop={dropped}
        >
          {dragging && <p className={styles.dropHint}>{t("files.drop", { folder: path })}</p>}
          {listing.truncated && (
            <Banner tone="info">{t("files.truncated", { shown: listing.entries.length, total: listing.total })}</Banner>
          )}
          <BulkBar count={chosen.length} onClear={selection.clear} summary={bulk.summary} onDismiss={bulk.dismiss}>
            <Button
              size="small"
              disabled={bulk.busy || !chosen.some(isFile)}
              onClick={() => {
                const files = chosen.filter(isFile);
                // One after another: browsers drop downloads started at the same instant.
                files.forEach((e, i) => setTimeout(() => download(e), i * 400));
                bulk.say(t("files.bulk.downloaded", { count: files.length }));
              }}
            >
              {t("files.download")}
            </Button>
            <Button size="small" disabled={bulk.busy} onClick={() => setAction({ kind: "move", entries: chosen })}>
              {t("files.moveTo")}
            </Button>
            <Button size="small" variant="danger" disabled={bulk.busy} onClick={() => setAction({ kind: "delete", entries: chosen })}>
              {t("files.delete")}
            </Button>
          </BulkBar>
          {entries.length === 0 ? (
            <EmptyState title={t("files.empty")}>{t("files.emptyNote")}</EmptyState>
          ) : (
            <DataTable
              label={t("files.table.label", { folder: here })}
              columns={columns}
              rows={entries}
              rowKey={(e) => e.path ?? e.name}
              defaultOrder={foldersFirst}
              pageSize={entries.length}
              selection={{
                selected: selection.selected,
                onChange: (keys, on) => selection.change(keys.filter((k) => entries.some((e) => e.path === k)), on),
                rowLabel: (e) => e.name,
              }}
              rowActions={(e) =>
                e.path && (
                  <RowMenu
                    label={t("files.menu", { name: e.name })}
                    items={[
                      ...(isFile(e) ? [{ label: t("files.read"), onSelect: () => open(e) }, { label: t("files.download"), onSelect: () => download(e) }] : []),
                      { label: t("files.rename"), onSelect: () => setAction({ kind: "rename", entry: e }) },
                      { label: t("files.moveTo"), onSelect: () => setAction({ kind: "move", entries: [e] }) },
                      { label: t("files.delete"), danger: true, onSelect: () => setAction({ kind: "delete", entries: [e] }) },
                    ]}
                  />
                )
              }
            />
          )}
        </div>
      )}
    </div>
  );
}

/** The path as clickable folders, the shortcuts, and the folder's own actions on one line. */
function PathBar({
  path,
  system,
  roots,
  explain,
  onOpen,
  onRefresh,
  onSend,
  onCreate,
}: {
  path: string;
  system: PathSystem;
  roots: FilesRoots;
  explain: Explain;
  onOpen: (path: string) => void;
  onRefresh: () => void;
  onSend: () => void;
  onCreate: (name: string) => Promise<void>;
}) {
  const [typing, setTyping] = useState<string | null>(null);
  const [naming, setNaming] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const parent = parentOf(path, system);
  const example = system === "windows" ? "C:\\Windows" : "/etc/nginx";

  function go(event: FormEvent) {
    event.preventDefault();
    const clean = cleanPath(typing ?? "", system);
    if (!clean) {
      setError(t("files.path.invalid", { example }));
      return;
    }
    setTyping(null);
    setError(null);
    onOpen(clean);
  }

  async function create(event: FormEvent) {
    event.preventDefault();
    const name = (naming ?? "").trim();
    if (!validName(name, system)) {
      setError(t("files.rename.invalid"));
      return;
    }
    try {
      await onCreate(name);
      setNaming(null);
      setError(null);
    } catch (e) {
      setError(explain(e));
    }
  }

  return (
    <div className={styles.bar}>
      <div className={styles.line}>
        {typing === null ? (
          <div className={styles.where}>
            <nav aria-label={t("files.path.label")} className={styles.crumbs}>
              {crumbs(path, system).map((c, i, all) => (
                <span key={c.path} className={styles.crumb}>
                  {/* The root "/" is its own separator. */}
                  {i > (system === "windows" ? 0 : 1) && <span aria-hidden>{system === "windows" ? "\\" : "/"}</span>}
                  {i === all.length - 1 ? (
                    <strong aria-current="page">{c.label}</strong>
                  ) : (
                    <button type="button" className={styles.open} onClick={() => onOpen(c.path)}>
                      {c.label}
                    </button>
                  )}
                </span>
              ))}
            </nav>
            <Button size="small" variant="ghost" onClick={() => setTyping(path)}>
              {t("files.path.type")}
            </Button>
          </div>
        ) : (
          <form className={styles.typed} onSubmit={go}>
            <input
              className={fieldClass}
              aria-label={t("files.path.field")}
              value={typing}
              spellCheck={false}
              autoCapitalize="none"
              autoFocus
              onChange={(e) => setTyping(e.target.value)}
              onKeyDown={(e) => e.key === "Escape" && setTyping(null)}
            />
            <Button size="small" variant="k" type="submit">
              {t("files.path.go")}
            </Button>
            <Button size="small" variant="ghost" onClick={() => (setTyping(null), setError(null))}>
              {t("files.path.cancel")}
            </Button>
          </form>
        )}
        <div className={styles.actions}>
          <Button size="small" disabled={!parent} onClick={() => parent && onOpen(parent)}>
            {t("files.up")}
          </Button>
          <Button size="small" onClick={onRefresh}>
            {t("files.refresh")}
          </Button>
          <Button size="small" onClick={() => setNaming("")}>
            {t("files.newFolder")}
          </Button>
          <Button size="small" variant="k" onClick={onSend}>
            {t("files.send")}
          </Button>
        </div>
      </div>
      <div className={styles.shortcuts} role="group" aria-label={t("files.shortcuts")}>
        {roots.roots.map((r) => (
          <Button key={r.path} size="small" variant="ghost" active={r.path === path} onClick={() => onOpen(r.path)}>
            {r.label === "Home" ? t("files.shortcuts.home") : r.label}
          </Button>
        ))}
      </div>
      {naming !== null && (
        <form className={styles.typed} onSubmit={(e) => void create(e)}>
          <input
            className={fieldClass}
            aria-label={t("files.newFolder.name")}
            value={naming}
            autoFocus
            onChange={(e) => setNaming(e.target.value)}
            onKeyDown={(e) => e.key === "Escape" && setNaming(null)}
          />
          <Button size="small" variant="k" type="submit">
            {t("files.newFolder.create")}
          </Button>
          <Button size="small" variant="ghost" onClick={() => (setNaming(null), setError(null))}>
            {t("files.newFolder.cancel")}
          </Button>
        </form>
      )}
      {error && (
        <p className={styles.error} role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

/** A row's name as a field, Enter renames. */
function RenameField({
  entry,
  system,
  explain,
  onRename,
  onCancel,
}: {
  entry: FileEntry;
  system: PathSystem;
  explain: Explain;
  onRename: (name: string) => Promise<void>;
  onCancel: () => void;
}) {
  const [name, setName] = useState(entry.name);
  const [error, setError] = useState<string | null>(null);
  async function submit(event: FormEvent) {
    event.preventDefault();
    const clean = name.trim();
    if (!validName(clean, system)) return setError(t("files.rename.invalid"));
    if (clean === entry.name) return onCancel();
    try {
      await onRename(clean);
    } catch (e) {
      setError(explain(e));
    }
  }
  return (
    <form className={styles.typed} onSubmit={(e) => void submit(e)}>
      <input
        className={fieldClass}
        aria-label={t("files.rename.field", { name: entry.name })}
        value={name}
        autoFocus
        onChange={(e) => setName(e.target.value)}
        onKeyDown={(e) => e.key === "Escape" && onCancel()}
      />
      <Button size="small" variant="k" type="submit">
        {t("files.rename.save")}
      </Button>
      <Button size="small" variant="ghost" onClick={onCancel}>
        {t("files.rename.cancel")}
      </Button>
      {error && (
        <span className={styles.error} role="alert">
          {error}
        </span>
      )}
    </form>
  );
}

/** "Move to…": browse the folders, then Move here. */
function MoveChooser({
  serverId,
  system,
  explain,
  from,
  entries,
  onMove,
  onCancel,
}: {
  serverId: string;
  system: PathSystem;
  explain: Explain;
  from: string;
  entries: FileEntry[];
  onMove: (to: string) => Promise<void>;
  onCancel: () => void;
}) {
  const [at, setAt] = useState(from);
  const [found, setFound] = useState<{ at: string; folders?: FileEntry[]; error?: unknown } | null>(null);
  useEffect(() => {
    const abort = new AbortController();
    api.files(serverId, at, abort.signal).then(
      (listing) =>
        setFound({
          at,
          folders: listing.entries.filter((e) => isFolder(e) && e.path && !entries.some((m) => m.path === e.path)),
        }),
      (error) => !abort.signal.aborted && setFound({ at, error }),
    );
    return () => abort.abort();
  }, [serverId, at, entries]);
  const folders = found?.at === at ? found.folders : undefined;
  const error = found?.at === at ? found.error : undefined;
  const what = entries.length === 1 ? entries[0]!.name : t("files.bulk.what", { count: entries.length });
  return (
    <section className={styles.panel} aria-label={t("files.move.title", { what })}>
      <div className={styles.line}>
        <strong>{t("files.move.title", { what })}</strong>
        <div className={styles.actions}>
          <Button size="small" variant="k" disabled={at === from} onClick={() => void onMove(at)}>
            {t("files.move.here")}
          </Button>
          <Button size="small" variant="ghost" onClick={onCancel}>
            {t("files.move.cancel")}
          </Button>
        </div>
      </div>
      <nav className={styles.crumbs} aria-label={t("files.path.label")}>
        {crumbs(at, system).map((c, i) => (
          <span key={c.path} className={styles.crumb}>
            {i > (system === "windows" ? 0 : 1) && <span aria-hidden>{system === "windows" ? "\\" : "/"}</span>}
            <button type="button" className={styles.open} onClick={() => setAt(c.path)}>
              {c.label}
            </button>
          </span>
        ))}
      </nav>
      {at === from && <p className={styles.muted}>{t("files.move.same")}</p>}
      {error ? (
        <p className={styles.error}>{explain(error)}</p>
      ) : !folders ? (
        <SkeletonLines lines={2} />
      ) : folders.length === 0 ? (
        <p className={styles.muted}>{t("files.move.noFolders")}</p>
      ) : (
        <ul className={styles.folders} aria-label={t("files.move.folders", { folder: at })}>
          {folders.map((f) => (
            <li key={f.path}>
              <button type="button" className={styles.open} onClick={() => setAt(f.path!)}>
                {f.name}/
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/** A text file, read only, the whole of what was read: the page scrolls, not the panel. */
function PreviewPanel({
  preview,
  explain,
  onClose,
  onDownload,
}: {
  preview: { entry: FileEntry; data?: FilePreview; error?: unknown };
  explain: Explain;
  onClose: () => void;
  onDownload: () => void;
}) {
  const notText = errorCode(preview.error) === "not_text";
  return (
    <section className={styles.panel} aria-label={t("files.preview.title", { name: preview.entry.name })}>
      <div className={styles.line}>
        <strong>{t("files.preview.title", { name: preview.entry.name })}</strong>
        <div className={styles.actions}>
          <Button size="small" onClick={onDownload}>
            {t("files.download")}
          </Button>
          <Button size="small" variant="ghost" onClick={onClose}>
            {t("files.preview.close")}
          </Button>
        </div>
      </div>
      {preview.error ? (
        <p className={notText ? styles.muted : styles.error}>{notText ? t("files.preview.notText") : explain(preview.error)}</p>
      ) : !preview.data ? (
        <SkeletonLines label={t("files.preview.loading")} lines={4} />
      ) : (
        <>
          <pre className={styles.text}>{preview.data.text}</pre>
          {preview.data.truncated && <p className={styles.muted}>{t("files.preview.truncated")}</p>}
        </>
      )}
    </section>
  );
}

/** Files sent from this page: progress, refusals, and Replace when the name was taken. */
function SendingList({
  list,
  onRetry,
  onKeep,
  onClear,
}: {
  list: Sending[];
  onRetry: (item: Sending, overwrite: boolean) => void;
  onKeep: (item: Sending) => void;
  onClear: () => void;
}) {
  return (
    <section className={styles.panel} aria-label={t("files.upload.label")}>
      <ul className={styles.sending}>
        {list.map((s) => (
          <li key={s.id} className={styles.line}>
            <span role={s.state === "failed" ? "alert" : undefined} className={s.state === "failed" ? styles.error : undefined}>
              {s.state === "sending" &&
                t("files.upload.progress", { name: s.file.name, sent: formatBytes(s.sent), size: formatBytes(s.file.size) })}
              {s.state === "done" && t("files.upload.done", { name: s.file.name })}
              {s.state === "failed" && s.error}
              {s.state === "exists" && t("files.upload.exists", { name: s.file.name })}
            </span>
            {s.state === "sending" && <progress max={s.file.size || 1} value={s.sent} className={styles.progress} />}
            {s.state === "exists" && (
              <span className={styles.actions}>
                <Button size="small" variant="danger" onClick={() => onRetry(s, true)}>
                  {t("files.upload.replace", { name: s.file.name })}
                </Button>
                <Button size="small" variant="ghost" onClick={() => onKeep(s)}>
                  {t("files.upload.keep")}
                </Button>
              </span>
            )}
          </li>
        ))}
      </ul>
      {list.some((s) => s.state !== "sending") && (
        <Button size="small" variant="ghost" onClick={onClear}>
          {t("files.upload.clear")}
        </Button>
      )}
    </section>
  );
}
