"use client";

import { useCallback, useState } from "react";

import { rich, t } from "@/i18n";
import { type WazuhLink, type WazuhServer, api, describeError } from "@/lib/api";
import { usePolledData } from "@/lib/usePolledData";
import { stateTone } from "@/lib/wazuh";

import own from "./Wazuh.module.css";
import fleet from "./fleetSettings/Fleet.module.css";
import { Button } from "./ui/Button";
import { Combobox } from "./ui/Combobox";
import { RelativeTime } from "./ui/RelativeTime";
import type { RowMenuItem } from "./ui/RowMenu";
import { Label } from "./ui/StatusLabel";

/** Whether Wazuh protects the server, and with which agent. */
export function AgentCell({ server, now }: { server: WazuhServer; now: Date }) {
  const { agent, candidate, state } = server;
  const named = agent && (agent.version ? t("wazuh.agent.named", { name: agent.name, version: agent.version }) : agent.name);
  return (
    <span className={own.agent}>
      <Label small tone={stateTone(state)}>
        {t(`wazuh.agent.${state}`)}
      </Label>
      {agent && (
        <span className={own.sub}>
          {named}
          {state === "disconnected" && agent.last_keep_alive && (
            <>
              {" · "}
              {rich("wazuh.agent.lastContact", { when: <RelativeTime value={agent.last_keep_alive} now={now} /> })}
            </>
          )}
        </span>
      )}
      {candidate && <span className={own.sub}>{t("wazuh.agent.probably", { name: candidate.name })}</span>}
      {state === "ambiguous" && <span className={own.sub}>{t("wazuh.agent.ambiguousNote")}</span>}
    </span>
  );
}

const LEVELS = [
  ["critical", "bad"],
  ["high", "warn"],
  ["medium", "neutral"],
  ["low", "neutral"],
] as const;

/** "2 critical", "5 high": the two worst levels there are, or that there is none, or that nobody knows. */
export function Counts({ counts, all }: { counts: Partial<Record<(typeof LEVELS)[number][0], number>> | null; all?: boolean }) {
  if (!counts) return <span className={own.muted}>{t("wazuh.count.unknown")}</span>;
  const some = LEVELS.filter(([level]) => (counts[level] ?? 0) > 0);
  if (some.length === 0) return <span className={own.muted}>{t("wazuh.count.none")}</span>;
  return (
    <span className={own.labels}>
      {some.slice(0, all ? undefined : 2).map(([level, tone]) => (
        <Label key={level} small tone={tone}>
          {t(`wazuh.count.${level}`, { count: counts[level] ?? 0 })}
        </Label>
      ))}
    </span>
  );
}

/** What a global administrator may decide of a server's agent, given its state. */
export function agentActions(server: WazuhServer, act: (link: WazuhLink | "automatic") => void, choose: () => void): RowMenuItem[] {
  const items: RowMenuItem[] = [];
  const { candidate } = server;
  if (candidate) {
    items.push(
      { label: t("wazuh.action.confirm"), onSelect: () => act({ state: "linked", agent_id: candidate.id }) },
      { label: t("wazuh.action.notIt"), onSelect: () => act({ state: "none" }) },
    );
  }
  items.push({ label: t("wazuh.action.choose"), onSelect: choose });
  if (server.state !== "excluded") items.push({ label: t("wazuh.action.exclude"), onSelect: () => act({ state: "excluded" }) });
  if (server.chosen) items.push({ label: t("wazuh.action.automatic"), onSelect: () => act("automatic") });
  return items;
}

/** Sends a decision about a server's agent. */
export async function decide(server: string, link: WazuhLink | "automatic"): Promise<void> {
  if (link === "automatic") await api.unlinkWazuhAgent(server);
  else await api.linkWazuhAgent(server, link);
}

/** Picks the agent of a server among all of Wazuh's: global administrators only. */
export function ChooseAgent({ server, onDone, onCancel }: { server: WazuhServer; onDone: () => void; onCancel: () => void }) {
  const fetcher = useCallback((signal: AbortSignal) => api.wazuhAgents(signal), []);
  const { data, error: failed } = usePolledData(fetcher, { intervalMs: 120_000 });
  const [agent, setAgent] = useState(server.agent?.id ?? server.candidate?.id ?? "");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const options = (data?.agents ?? []).map((a) => ({
    value: a.id,
    label: t("wazuh.choose.option", { name: a.name, id: a.id }),
    detail: a.server_id && a.server_id !== server.server_id ? t("wazuh.choose.taken", { server: a.server_name ?? "" }) : a.addresses[0],
    keywords: a.addresses.join(" "),
  }));

  async function save() {
    setSaving(true);
    setError(null);
    try {
      await decide(server.server_id, { state: "linked", agent_id: agent });
      onDone();
    } catch (e) {
      setError(describeError(e));
      setSaving(false);
    }
  }

  return (
    <>
      <div className={own.choose}>
        <Combobox
          label={t("wazuh.choose.label", { server: server.hostname })}
          groups={[{ key: "agents", label: t("wazuh.column.agent"), options }]}
          value={agent}
          onChange={setAgent}
          placeholder={t("wazuh.choose.placeholder")}
          note={data || failed ? undefined : t("wazuh.choose.loading")}
        />
        <Button variant="k" disabled={saving || agent === ""} onClick={() => void save()}>
          {t("wazuh.choose.save")}
        </Button>
        <Button variant="ghost" onClick={onCancel}>
          {t("wazuh.choose.cancel")}
        </Button>
      </div>
      {(error ?? (failed ? describeError(failed) : null)) && (
        <p className={fleet.error} role="alert">
          {error ?? describeError(failed)}
        </p>
      )}
    </>
  );
}
