// The Files tab in the demo (ADR-0198): web-01 and files-01 allow files,
// with made-up folders; reading is answered, every change is refused.

import type { FileEntry, FileListing, FilePreview, FilesRoots } from "../api";
import { ApiError } from "../api";

/** The servers whose agent accepts files, and terminals, in the demo. */
export const FILES_HOSTS = new Set(["web-01", "files-01"]);

const DAY = 86_400_000;

type Spec = [name: string, kind: FileEntry["kind"], size: number, daysAgo: number, rights?: string, owner?: string];

const LINUX: Record<string, Spec[]> = {
  "/": [
    ["bin", "link", 0, 200], ["boot", "folder", 0, 40], ["etc", "folder", 0, 1], ["home", "folder", 0, 90],
    ["opt", "folder", 0, 120], ["root", "folder", 0, 30, "rwx------"], ["srv", "folder", 0, 30], ["tmp", "folder", 0, 0], ["usr", "folder", 0, 40],
    ["var", "folder", 0, 2],
  ],
  "/etc": [
    ["nginx", "folder", 0, 3], ["php", "folder", 0, 40], ["ssh", "folder", 0, 90], ["systemd", "folder", 0, 40],
    ["hostname", "file", 7, 180], ["hosts", "file", 221, 180], ["fstab", "file", 664, 180],
    ["os-release", "link", 0, 120], ["resolv.conf", "file", 98, 6],
  ],
  "/etc/nginx": [
    ["conf.d", "folder", 0, 3], ["sites-available", "folder", 0, 3], ["sites-enabled", "folder", 0, 3],
    ["mime.types", "file", 5_349, 120], ["nginx.conf", "file", 1_482, 3],
  ],
  "/var": [["backups", "folder", 0, 1], ["cache", "folder", 0, 0], ["lib", "folder", 0, 2], ["log", "folder", 0, 0], ["www", "folder", 0, 12]],
  "/var/log": [
    ["nginx", "folder", 0, 0, "rwxr-x---", "www-data"], ["apt", "folder", 0, 4], ["journal", "folder", 0, 0],
    ["auth.log", "file", 48_211, 0, "rw-r-----", "syslog"], ["dpkg.log", "file", 120_440, 4],
    ["syslog", "file", 2_310_554, 0, "rw-r-----", "syslog"], ["syslog.1", "file", 9_871_002, 1, "rw-r-----", "syslog"],
  ],
  "/var/lib/monitorflow": [["helper", "folder", 0, 6], ["identity", "folder", 0, 120], ["journal", "folder", 0, 0]],
};

const WINDOWS: Record<string, Spec[]> = {
  "C:\\": [
    ["inetpub", "folder", 0, 300], ["PerfLogs", "folder", 0, 400], ["Program Files", "folder", 0, 3],
    ["ProgramData", "folder", 0, 1], ["Users", "folder", 0, 60], ["Windows", "folder", 0, 2],
  ],
  "D:\\": [["Shares", "folder", 0, 1], ["Scans", "folder", 0, 0], ["Archive 2025", "folder", 0, 340]],
  "D:\\Shares": [
    ["Accounting", "folder", 0, 1], ["Marketing", "folder", 0, 4], ["Common", "folder", 0, 0],
    ["README.txt", "file", 412, 200, "R--"],
  ],
};

const TEXT: Record<string, string> = {
  "/etc/hostname": "web-01\n",
  "/etc/hosts": "127.0.0.1\tlocalhost\n192.0.2.10\tweb-01.example.com web-01\n\n::1\tlocalhost ip6-localhost ip6-loopback\n",
  "/etc/nginx/nginx.conf": [
    "user www-data;",
    "worker_processes auto;",
    "pid /run/nginx.pid;",
    "",
    "events {",
    "\tworker_connections 768;",
    "}",
    "",
    "http {",
    "\tsendfile on;",
    "\ttcp_nopush on;",
    "\ttypes_hash_max_size 2048;",
    "\tinclude /etc/nginx/mime.types;",
    "\tdefault_type application/octet-stream;",
    "\taccess_log /var/log/nginx/access.log;",
    "\terror_log /var/log/nginx/error.log;",
    "\tgzip on;",
    "\tinclude /etc/nginx/conf.d/*.conf;",
    "\tinclude /etc/nginx/sites-enabled/*;",
    "}",
    "",
  ].join("\n"),
  "D:\\Shares\\README.txt": "Shared folders of the Paris office.\r\nAsk the IT desk for access to Accounting.\r\n",
};

const windows = (hostname: string) => hostname === "files-01";

export function filesRoots(hostname: string): FilesRoots {
  return windows(hostname)
    ? { roots: [{ label: "C:", path: "C:\\" }, { label: "D:", path: "D:\\" }], account: "NT SERVICE\\MonitorFlowAgent", system: "windows", max_bytes: 1 << 30 }
    : {
        roots: [
          { label: "/", path: "/" },
          { label: "Home", path: "/var/lib/monitorflow" },
          { label: "/etc", path: "/etc" },
          { label: "/var/log", path: "/var/log" },
        ],
        account: "monitorflow",
        system: "linux",
        max_bytes: 1 << 30,
      };
}

export function filesListing(hostname: string, path: string): FileListing {
  // Root's own folder, which the agent's account may not read, as on a real server.
  if (path === "/root") throw new ApiError(403, "/root: Permission denied (os error 13)", { code: "permission_denied" });
  const win = windows(hostname);
  const tree = win ? WINDOWS : LINUX;
  const sep = win ? "\\" : "/";
  const specs = tree[path] ?? [];
  const entries = specs.map(([name, kind, size, daysAgo, rights, owner]): FileEntry => ({
    name,
    path: path.endsWith(sep) ? `${path}${name}` : `${path}${sep}${name}`,
    kind,
    size,
    modified_ms: Date.now() - daysAgo * DAY - 3_600_000,
    rights: rights ?? (win ? "---" : kind === "folder" ? "rwxr-xr-x" : kind === "link" ? "rwxrwxrwx" : "rw-r--r--"),
    owner: win ? null : (owner ?? "root"),
    group: win ? null : (owner === "syslog" ? "adm" : "root"),
    link_target: kind === "link" ? (name === "bin" ? "usr/bin" : "../usr/lib/os-release") : null,
    target_kind: kind === "link" ? (name === "bin" ? "folder" : "file") : null,
  }));
  const root = win ? `${path.slice(0, 2)}\\` : "/";
  const cut = path.lastIndexOf(sep);
  const parent = path === root ? null : cut < root.length ? root : path.slice(0, cut);
  return { path, parent, entries, truncated: false, total: entries.length };
}

export function filesPreview(path: string): FilePreview {
  const text = TEXT[path];
  if (text === undefined) throw new ApiError(422, "this file is not text", { code: "not_text" });
  return { path, text, size: text.length, truncated: false };
}
