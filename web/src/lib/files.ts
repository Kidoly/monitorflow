import { ApiError, CSRF_HEADER, DEMO_REFUSAL, type FileEntry, type FilesDone, type ServerDetail } from "./api";
import { acceptance, type Acceptance } from "./commandKinds";

/** How a server writes paths (ADR-0198). */
export type PathSystem = "linux" | "windows";

/** What the agent does with files, as it last reported. */
export const filesAcceptance = (server: Pick<ServerDetail, "command_kinds">): Acceptance =>
  acceptance(server.command_kinds?.remote_files);

/**
 * Whether the server's page has a Files tab: only where the agent accepts files and the person's role
 * may use them, as for terminals; never for devices or removed servers.
 */
export const hasFilesTab = (
  server: Pick<ServerDetail, "kind" | "remote_terminal" | "revoked_at" | "command_kinds">,
): boolean =>
  server.kind !== "device" &&
  !server.revoked_at &&
  !!server.remote_terminal?.can_open &&
  filesAcceptance(server) === "accepted";

const separator = (system: PathSystem) => (system === "windows" ? "\\" : "/");

/** `/`, or `C:\` for a path of the drive C. */
function rootOf(path: string, system: PathSystem): string {
  return system === "windows" ? `${path.slice(0, 2)}\\` : "/";
}

/** The folders from the root to `path`, each clickable: `/`, `etc`, `nginx`; `C:`, `Windows`. */
export function crumbs(path: string, system: PathSystem): { label: string; path: string }[] {
  const root = rootOf(path, system);
  const parts = path.slice(root.length).split(separator(system)).filter(Boolean);
  const out = [{ label: system === "windows" ? root.slice(0, 2) : "/", path: root }];
  let at = root;
  for (const part of parts) {
    at = joinPath(at, part, system);
    out.push({ label: part, path: at });
  }
  return out;
}

/** `name` inside the folder `dir`. */
export function joinPath(dir: string, name: string, system: PathSystem): string {
  const sep = separator(system);
  return dir.endsWith(sep) ? `${dir}${name}` : `${dir}${sep}${name}`;
}

/** The folder holding `path`; null for a root. */
export function parentOf(path: string, system: PathSystem): string | null {
  const root = rootOf(path, system);
  if (path.length <= root.length) return null;
  const cut = path.lastIndexOf(separator(system));
  return cut < root.length ? root : path.slice(0, cut);
}

/**
 * A typed path written the one way both sides accept, or null: absolute, no `.` or `..` part, no
 * trailing separator; on Windows a drive letter path with `\`. Repeated or trailing separators are
 * dropped, and `/` becomes `\` on Windows, so a pasted path works.
 */
export function cleanPath(typed: string, system: PathSystem): string | null {
  let text = typed.trim();
  if (system === "windows") {
    text = text.replaceAll("/", "\\");
    if (/^[A-Za-z]:$/.test(text)) text += "\\";
    if (!/^[A-Za-z]:\\/.test(text)) return null;
    if (/[:<>"|?*]/.test(text.slice(2))) return null;
  } else if (!text.startsWith("/")) {
    return null;
  }
  if (/[\u0000-\u001f\u007f]/.test(text)) return null;
  const sep = separator(system);
  const root = rootOf(text, system);
  const parts = text.slice(root.length).split(sep).filter(Boolean);
  if (parts.some((p) => p === "." || p === "..")) return null;
  return parts.length === 0 ? root : `${root}${parts.join(sep)}`;
}

/** Whether `name` is one part a file can be called: no separator, not `.` or `..`. */
export function validName(name: string, system: PathSystem): boolean {
  if (!name || name === "." || name === ".." || name.includes("/")) return false;
  if (system === "windows" && /[\\:<>"|?*]/.test(name)) return false;
  return !/[\u0000-\u001f\u007f]/.test(name);
}

/** A folder, or a link to one: opening it lists it. */
export const isFolder = (entry: Pick<FileEntry, "kind" | "target_kind">): boolean =>
  entry.kind === "folder" || (entry.kind === "link" && entry.target_kind === "folder");

/** A file, or a link to one: it can be downloaded or read. */
export const isFile = (entry: Pick<FileEntry, "kind" | "target_kind">): boolean =>
  entry.kind === "file" || (entry.kind === "link" && entry.target_kind === "file");

/** Folders first, then by name, as the agent lists them. */
export function foldersFirst(a: FileEntry, b: FileEntry): number {
  const folder = Number(isFolder(b)) - Number(isFolder(a));
  return folder || a.name.localeCompare(b.name, undefined, { sensitivity: "base" });
}

/** Where the browser downloads a file from: the API itself, so it streams to disk. */
export const downloadUrl = (serverId: string, path: string): string =>
  `/api/servers/${encodeURIComponent(serverId)}/files/content?path=${encodeURIComponent(path)}`;

/**
 * Sends `file` to `path` on the server, reporting the bytes sent; rejects with an `ApiError` whose
 * `code` is the API's (`exists` when the name is taken and `overwrite` is false).
 */
export function uploadFile(
  serverId: string,
  path: string,
  file: Blob,
  overwrite: boolean,
  onProgress: (sent: number) => void,
  signal?: AbortSignal,
): Promise<FilesDone> {
  if (process.env.NEXT_PUBLIC_MONITORFLOW_DEMO === "1") {
    return Promise.reject(new ApiError(405, DEMO_REFUSAL));
  }
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    const query = new URLSearchParams({ path, overwrite: String(overwrite) });
    xhr.open("PUT", `/api/servers/${encodeURIComponent(serverId)}/files/content?${query}`);
    xhr.setRequestHeader(CSRF_HEADER, "1");
    xhr.setRequestHeader("Content-Type", "application/octet-stream");
    xhr.upload.onprogress = (event) => onProgress(event.loaded);
    xhr.onload = () => {
      let body: unknown = null;
      try {
        body = JSON.parse(xhr.responseText);
      } catch {
        body = null;
      }
      if (xhr.status >= 200 && xhr.status < 300) {
        resolve(body as FilesDone);
        return;
      }
      const said = (body ?? {}) as { error?: unknown; code?: unknown };
      const error = typeof said.error === "string" ? said.error : `HTTP ${xhr.status}`;
      const code = typeof said.code === "string" ? said.code : undefined;
      reject(new ApiError(xhr.status, error, { code }));
    };
    xhr.onerror = () => reject(new ApiError(0, "network error"));
    xhr.onabort = () => reject(new DOMException("The upload was cancelled.", "AbortError"));
    signal?.addEventListener("abort", () => xhr.abort(), { once: true });
    xhr.send(file);
  });
}

/** The API's `code` of a failed request, when it said one. */
export function errorCode(error: unknown): string | undefined {
  return error instanceof ApiError ? error.code : undefined;
}
