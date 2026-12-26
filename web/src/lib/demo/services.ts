// The Services tab in the demo (ADR-0241): web-01 and files-01, as for Files and Processes,
// with made-up services; every change is refused like other writes.

import type { ServiceEntry, ServiceList } from "../api";

type Spec = [name: string, description: string, state: ServiceEntry["state"], start: ServiceEntry["start"], detail: string | null];

const LINUX: Spec[] = [
  ["cron.service", "Regular background program processing daemon", "running", "automatic", "enabled"],
  ["monitorflow-agent.service", "MonitorFlow agent", "running", "automatic", "enabled"],
  ["nginx.service", "A high performance web server and a reverse proxy server", "running", "automatic", "enabled"],
  ["php8.2-fpm.service", "The PHP 8.2 FastCGI Process Manager", "running", "automatic", "enabled"],
  ["postgresql@16-main.service", "PostgreSQL Cluster 16-main", "running", "automatic", "enabled-runtime"],
  ["redis-server.service", "Advanced key-value store", "running", "automatic", "enabled"],
  ["backup-nightly.service", "Nightly backup to the file server", "failed", "static", "static"],
  ["certbot.service", "Certbot", "stopped", "static", "static"],
  ["dbus.service", "D-Bus System Message Bus", "running", "static", "static"],
  ["sshd.service", "OpenBSD Secure Shell server", "running", "static", "alias"],
  ["ssh.service", "OpenBSD Secure Shell server", "running", "automatic", "enabled"],
  ["apache2.service", "The Apache HTTP Server", "stopped", "disabled", "masked"],
  ["memcached.service", "memcached daemon", "stopped", "manual", "disabled"],
];

const WINDOWS: Spec[] = [
  ["DFSR", "DFS Replication", "running", "automatic", null],
  ["Dnscache", "DNS Client", "running", "automatic", null],
  ["LanmanServer", "Server", "running", "automatic", null],
  ["MonitorFlowAgent", "MonitorFlow Agent", "running", "automatic", null],
  ["MonitorFlowUpdate", "MonitorFlow Update", "running", "automatic", null],
  ["MSSQLSERVER", "SQL Server (MSSQLSERVER)", "running", "automatic", null],
  ["SQLSERVERAGENT", "SQL Server Agent (MSSQLSERVER)", "stopped", "manual", null],
  ["Spooler", "Print Spooler", "running", "automatic", null],
  ["W32Time", "Windows Time", "running", "delayed", null],
  ["WinDefend", "Microsoft Defender Antivirus Service", "running", "automatic", null],
  ["wuauserv", "Windows Update", "stopped", "manual", null],
  ["Fax", "Fax", "stopped", "disabled", null],
];

/** Protected in the demo as the agent protects them: itself, its update service, Defender and the firewall. */
const PROTECTED = new Set(["monitorflow-agent.service", "MonitorFlowAgent", "MonitorFlowUpdate", "WinDefend"]);

/** A server's services, by name. */
export function servicesList(hostname: string): ServiceList {
  const windows = hostname === "files-01";
  const services = (windows ? WINDOWS : LINUX)
    .map(
      ([name, description, state, start, detail]): ServiceEntry => ({
        name,
        description,
        state,
        detail: windows ? null : state === "running" ? "active (running)" : state === "failed" ? "failed (exit-code)" : "inactive (dead)",
        start,
        start_detail: detail,
        account: windows ? (name.startsWith("MSSQL") || name.startsWith("SQL") ? "NT Service\\MSSQLSERVER" : "LocalSystem") : null,
        pid: null,
        protected: PROTECTED.has(name),
      }),
    )
    .sort((a, b) => a.name.localeCompare(b.name));
  return {
    services,
    truncated: false,
    account: windows ? "NT SERVICE\\MonitorFlowAgent" : "monitorflow",
    can_change: true,
  };
}
