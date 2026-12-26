// The demo's script library, its runs and automation rules (ADR-0189), so
// the Scripts, Automation and run pages show something, and one run waits
// on the approval queue next to the AI's commands.

import type {
  AutomationFiring,
  AutomationRule,
  AutomationRuleDetail,
  LibraryScript,
  ScriptDetail,
  ScriptParameter,
  ScriptRun,
  ScriptRunDetail,
  ScriptRunServer,
} from "../api";

import { CUSTOMER, DATACENTER, USERS, demoId, serverByName } from "./fleet";
import { DAY, HOUR, ago, later } from "./time";

const userId = (name: string) => USERS.find((u) => u.username === name)!.id;

const DAYS: ScriptParameter = { name: "days", label: "Older than (days)", type: "integer", required: false, default: "7", choices: [] };

interface ScriptSpec {
  name: string;
  description: string;
  interpreter: LibraryScript["interpreter"];
  ai: boolean;
  version: number;
  parameters: ScriptParameter[];
  body: string;
  createdDays: number;
}

const SCRIPT_SPECS: ScriptSpec[] = [
  {
    name: "clear-app-cache",
    description: "Empties the application cache older than a few days and restarts the worker.",
    interpreter: "sh",
    ai: true,
    version: 3,
    parameters: [DAYS],
    body: 'find /var/cache/app -type f -mtime +"$MF_PARAM_DAYS" -delete\nsystemctl restart app-worker.service\n',
    createdDays: 40,
  },
  {
    name: "collect-diagnostics",
    description: "Gathers disk, memory and failed services into one report.",
    interpreter: "sh",
    ai: true,
    version: 1,
    parameters: [],
    body: "df -h\nfree -m\nsystemctl --failed --no-pager\n",
    createdDays: 21,
  },
  {
    name: "restart-print-spooler",
    description: "Clears stuck print jobs and restarts the Spooler service.",
    interpreter: "powershell",
    ai: false,
    version: 2,
    parameters: [],
    body: "Stop-Service -Name Spooler\nRemove-Item C:\\Windows\\System32\\spool\\PRINTERS\\* -Force\nStart-Service -Name Spooler\n",
    createdDays: 60,
  },
  {
    name: "rotate-nginx-logs",
    description: "Compresses nginx logs older than a day and reloads nginx.",
    interpreter: "sh",
    ai: false,
    version: 1,
    parameters: [],
    body: "for f in /var/log/nginx/*.log.1; do gzip -f \"$f\"; done\nsystemctl reload nginx\n",
    createdDays: 9,
  },
];

export const SCRIPT_DETAILS: ScriptDetail[] = SCRIPT_SPECS.map((spec, i) => {
  const script: LibraryScript = {
    id: demoId(25, i + 1),
    customer_id: null,
    name: spec.name,
    description: spec.description,
    interpreter: spec.interpreter,
    run_role: "operator",
    ai_allowed: spec.ai,
    timeout_s: 300,
    version: spec.version,
    parameters: spec.parameters,
    created_at: ago(spec.createdDays * DAY),
    updated_at: ago((spec.createdDays - (spec.version - 1) * 3) * DAY),
    deleted_at: null,
    can_manage: true,
  };
  const versions = Array.from({ length: spec.version }, (_, v) => ({
    version: spec.version - v,
    body: spec.body,
    parameters: spec.parameters,
    note: v === 0 && spec.version > 1 ? "Keeps files of the last days" : "",
    created_by: userId("alex"),
    created_by_name: "alex",
    created_at: ago((spec.createdDays - (spec.version - v - 1) * 3) * DAY),
  }));
  return { script, body: spec.body, versions };
});

export const SCRIPTS: LibraryScript[] = SCRIPT_DETAILS.map((d) => d.script);

const scriptNamed = (name: string) => SCRIPT_DETAILS.find((d) => d.script.name === name)!;

interface RuleSpec {
  name: string;
  script: string;
  event: AutomationRule["event"];
  metric: string | null;
  enabled: boolean;
  cooldown: number;
}

const RULE_SPECS: RuleSpec[] = [
  { name: "Spooler stopped", script: "restart-print-spooler", event: "check_failed", metric: "monitorflow_services_active", enabled: true, cooldown: 60 },
  { name: "App servers filling up", script: "clear-app-cache", event: "incident_opened", metric: "monitorflow_disk_used_ratio", enabled: true, cooldown: 120 },
  { name: "Diagnostics of new servers", script: "collect-diagnostics", event: "server_joined", metric: null, enabled: false, cooldown: 60 },
];

interface RunSpec {
  script: string;
  hosts: string[];
  by?: string;
  rule?: number;
  state: ScriptRun["state"];
  tier: ScriptRun["tier"];
  minutes: number;
  failed?: string[];
  reason: string;
}

const RUN_SPECS: RunSpec[] = [
  { script: "rotate-nginx-logs", hosts: ["web-01", "web-02", "web-03", "web-04"], by: "sam", state: "awaiting_approval", tier: "high_impact", minutes: 18, reason: "line 1: the command runs several commands (`;`, `&`, `&&`, `||` or a newline)" },
  { script: "clear-app-cache", hosts: ["app-01", "app-02", "app-03"], by: "alex", state: "dispatched", tier: "low_impact", minutes: 2 * HOUR + 10, reason: "line 1: clears the configured cache directory /var/cache/app" },
  { script: "collect-diagnostics", hosts: ["db-02"], by: "robin", state: "dispatched", tier: "read_only", minutes: 3 * HOUR, reason: "every line of the script is read-only" },
  { script: "restart-print-spooler", hosts: ["print-01"], rule: 1, state: "dispatched", tier: "low_impact", minutes: DAY + 4 * HOUR, reason: "line 1: `restart-service` starts or restarts the named services" },
  { script: "clear-app-cache", hosts: ["app-01", "app-02", "app-04"], by: "alex", state: "dispatched", tier: "low_impact", minutes: 4 * DAY, failed: ["app-04"], reason: "line 1: clears the configured cache directory /var/cache/app" },
];

const OUTPUT: Record<string, string> = {
  "clear-app-cache": "Removed 1 284 files (2.1 GB) from /var/cache/app.\n",
  "collect-diagnostics":
    "Filesystem      Size  Used Avail Use% Mounted on\n/dev/sda1        40G   12G   26G  32% /\n/dev/sdb1       500G  480G   20G  96% /var/lib/postgresql\n\n               total        used        free\nMem:           32000       21400        1900\n\n0 loaded units listed.\n",
  "restart-print-spooler": "",
};

export const RUN_DETAILS: ScriptRunDetail[] = RUN_SPECS.map((spec, i) => {
  const detail = scriptNamed(spec.script);
  const script = detail.script;
  const waiting = spec.state === "awaiting_approval";
  const at = ago(spec.minutes);
  const done = ago(spec.minutes - 1);
  const servers: ScriptRunServer[] = spec.hosts.map((host) => {
    const server = serverByName(host);
    const failed = spec.failed?.includes(host) ?? false;
    return {
      server_id: server.id,
      hostname: server.hostname,
      site_id: server.site_id,
      status: waiting ? "waiting" : failed ? "failed" : "succeeded",
      command_id: null,
      exit_code: waiting ? null : failed ? null : 0,
      stdout: waiting || failed ? null : (OUTPUT[spec.script] ?? null),
      stderr: null,
      error: failed ? "The agent did not answer before the command expired." : null,
      started_at: waiting ? null : at,
      finished_at: waiting ? null : done,
    };
  });
  const failed = spec.failed?.length ?? 0;
  const run: ScriptRun = {
    id: demoId(26, i + 1),
    script_id: script.id,
    script_name: script.name,
    version: script.version,
    interpreter: script.interpreter,
    customer_id: CUSTOMER.id,
    parameters: script.parameters.length ? { days: "7" } : {},
    target: { kind: "servers", server_ids: servers.map((s) => s.server_id) },
    requested_by: spec.by ? userId(spec.by) : null,
    requested_by_name: spec.by ?? null,
    rule_id: spec.rule ? demoId(27, spec.rule) : null,
    rule_name: spec.rule ? RULE_SPECS[spec.rule - 1]!.name : null,
    trigger: spec.rule ? { event: "check_failed", metric: "monitorflow_services_active", incident_id: null } : null,
    state: spec.state,
    tier: spec.tier,
    rule: { source: "builtin", id: "script.default" },
    reason: spec.reason,
    scheduled_at: at,
    created_at: at,
    expires_at: waiting ? later(DAY - spec.minutes) : null,
    decided_by: null,
    decided_by_name: null,
    decided_at: null,
    decision_reason: null,
    dispatched_at: waiting ? null : at,
    counts: { servers: servers.length, pending: waiting ? servers.length : 0, succeeded: servers.length - failed - (waiting ? servers.length : 0), failed },
    can_approve: waiting,
    can_reject: waiting,
    can_cancel: waiting,
  };
  return { run, body: detail.body, servers };
});

export const RUNS: ScriptRun[] = RUN_DETAILS.map((d) => d.run);

export const RULE_DETAILS: AutomationRuleDetail[] = RULE_SPECS.map((spec, i) => {
  const script = scriptNamed(spec.script).script;
  const rule: AutomationRule = {
    id: demoId(27, i + 1),
    name: spec.name,
    customer_id: i === 0 ? null : CUSTOMER.id,
    site_id: i === 0 ? DATACENTER.id : null,
    event: spec.event,
    metric: spec.metric,
    script_id: script.id,
    script_name: script.name,
    parameters: script.parameters.length ? { days: "3" } : {},
    enabled: spec.enabled,
    cooldown_minutes: spec.cooldown,
    created_at: ago((30 - i * 5) * DAY),
    updated_at: ago((20 - i * 5) * DAY),
    can_manage: true,
  };
  const firings: AutomationFiring[] = RUN_DETAILS.filter((d) => d.run.rule_id === rule.id).map((d, n) => ({
    event_id: demoId(28, i * 10 + n + 1),
    server_id: d.servers[0]?.server_id ?? null,
    hostname: d.servers[0]?.hostname ?? null,
    run_id: d.run.id,
    skipped: null,
    created_at: d.run.created_at,
  }));
  return { rule, firings };
});

export const RULES: AutomationRule[] = RULE_DETAILS.map((d) => d.rule);
