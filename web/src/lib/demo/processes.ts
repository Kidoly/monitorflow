// The Processes tab in the demo (ADR-0241): web-01 and files-01, as for Files, with made-up
// processes whose processor use moves a little at each refresh; ending one is refused like
// every change.

import type { ProcessEntry, ProcessList } from "../api";

type Spec = [pid: number, parent: number, name: string, user: string | null, cpu: number, mib: number, command: string | null];

const LINUX: Spec[] = [
  [1, 0, "systemd", "root", 0.1, 12, "/sbin/init"],
  [402, 1, "systemd-journald", "root", 0.3, 48, "/lib/systemd/systemd-journald"],
  [611, 1, "sshd", "root", 0, 9, "sshd: /usr/sbin/sshd -D [listener] 0 of 10-100 startups"],
  [690, 1, "cron", "root", 0, 3, "/usr/sbin/cron -f"],
  [702, 1, "monitorflow-agent", "monitorflow", 0.6, 38, "/usr/bin/monitorflow-agent run"],
  [812, 1, "nginx", "root", 0.2, 14, "nginx: master process /usr/sbin/nginx -g daemon on; master_process on;"],
  [813, 812, "nginx", "www-data", 3.1, 22, "nginx: worker process"],
  [814, 812, "nginx", "www-data", 2.7, 21, "nginx: worker process"],
  [920, 1, "php-fpm8.2", "root", 0.1, 31, "php-fpm: master process (/etc/php/8.2/fpm/php-fpm.conf)"],
  [921, 920, "php-fpm8.2", "www-data", 11.4, 96, "php-fpm: pool www"],
  [922, 920, "php-fpm8.2", "www-data", 9.8, 92, "php-fpm: pool www"],
  [1022, 1, "postgres", "postgres", 1.2, 210, "/usr/lib/postgresql/16/bin/postgres -D /var/lib/postgresql/16/main"],
  [1031, 1022, "postgres", "postgres", 4.6, 64, "postgres: 16/main: checkpointer"],
  [1388, 1, "redis-server", "redis", 0.8, 27, "/usr/bin/redis-server 127.0.0.1:6379"],
  [2210, 611, "sshd", "root", 0, 11, null],
  [2214, 2210, "bash", "deploy", 0, 5, "-bash"],
];

const WINDOWS: Spec[] = [
  // The agent's account opens only its own processes: the others show no user and no command line.
  [4, 0, "System", null, 0.4, 0, null],
  [656, 4, "smss.exe", null, 0, 1, null],
  [788, 656, "csrss.exe", null, 0.1, 5, null],
  [912, 656, "services.exe", null, 0.2, 9, null],
  [1104, 912, "svchost.exe", null, 0.6, 28, null],
  [1520, 912, "MsMpEng.exe", null, 1.9, 182, null],
  [2048, 912, "spoolsv.exe", null, 0, 14, null],
  [2380, 912, "monitorflow-agent.exe", "NT SERVICE\\MonitorFlowAgent", 0.5, 41, "\"C:\\Program Files\\MonitorFlow\\monitorflow-agent.exe\" run"],
  [2976, 912, "DFSRs.exe", null, 3.4, 120, null],
  [3312, 912, "svchost.exe", null, 0.7, 18, null],
  [4410, 912, "sqlservr.exe", null, 6.2, 1_480, null],
  [5120, 1104, "explorer.exe", null, 0.3, 88, null],
];

const STARTED = Date.UTC(2026, 11, 14, 6, 12);

/** A server's processes, the processor use moving a little each time, as a refresh shows. */
export function processesList(hostname: string): ProcessList {
  const windows = hostname === "files-01";
  const processes = (windows ? WINDOWS : LINUX).map(([pid, parent_pid, name, user, cpu, mib, command_line]): ProcessEntry => ({
    pid,
    parent_pid,
    name,
    user,
    // Up to 30% off its usual use, changing every few seconds.
    cpu_percent: Math.round(cpu * (1 + 0.3 * Math.sin(Date.now() / 5_000 + pid)) * 10) / 10,
    memory_bytes: mib * 1024 * 1024,
    command_line,
    started_at_ms: STARTED + pid * 1_000,
  }));
  return {
    processes,
    truncated: false,
    processors: windows ? 8 : 4,
    memory_total_bytes: (windows ? 32 : 8) * 1024 ** 3,
    hidden: false,
    account: windows ? "NT SERVICE\\MonitorFlowAgent" : "monitorflow",
    can_end: true,
  };
}
