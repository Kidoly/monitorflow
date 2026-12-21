"use client";

import { useCallback, useEffect, useRef, useState } from "react";

import { type DiscoveryState, api, describeError } from "@/lib/api";
import { t } from "@/i18n";
import { every } from "@/lib/intervals";
import { type Polled, usePolledData } from "@/lib/usePolledData";
import { Button } from "@/components/ui/Button";

import admin from "./AdminPages.module.css";
import styles from "./ScanNow.module.css";

/** How often an agent that does not follow its site looks (ADR-0232). */
const OLD_AGENT_EVERY_S = 300;
/** How often to ask whether a scan was answered, while one waits. */
export const WAITING_POLL_MS = 2_000;
const IDLE_POLL_MS = 60_000;

/**
 * Whether the agent of `serverId` follows its site's interval and takes
 * Scan now, polled every 2 seconds while a scan waits. `onAnswered`
 * runs when the agent answers one, so the recommendations follow.
 */
export function useDiscovery(serverId: string, onAnswered: () => void): Polled<DiscoveryState> {
  const fetcher = useCallback((signal: AbortSignal) => api.serverDiscovery(serverId, signal), [serverId]);
  const [waiting, setWaiting] = useState(false);
  const discovery = usePolledData(fetcher, { intervalMs: waiting ? WAITING_POLL_MS : IDLE_POLL_MS });
  const nowWaiting = discovery.data?.scan?.waiting ?? false;
  if (nowWaiting !== waiting) setWaiting(nowWaiting);

  const answeredAt = discovery.data?.scan?.answered_at ?? null;
  const loaded = discovery.data !== undefined;
  const seen = useRef<string | null | undefined>(undefined);
  useEffect(() => {
    if (!loaded) return;
    if (seen.current !== undefined && answeredAt !== null && answeredAt !== seen.current) onAnswered();
    seen.current = answeredAt;
  }, [loaded, answeredAt, onAnswered]);
  return discovery;
}

/** "every 5 min": how often the agent looks, its site's interval once it follows it. */
export function looksEvery(state: DiscoveryState | undefined): string {
  const seconds = state?.takes_settings ? state.interval_s : OLD_AGENT_EVERY_S;
  return every(seconds * 1000);
}

/**
 * Scan now: asks the agent to look at once (ADR-0232). An agent too old
 * to take it says so instead; Windows agents, which report nothing yet,
 * show nothing.
 */
export function ScanNow({
  serverId,
  osFamily,
  discovery,
}: {
  serverId: string;
  osFamily: string;
  discovery: Polled<DiscoveryState>;
}) {
  const [busy, setBusy] = useState(false);
  const [asked, setAsked] = useState<string | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const state = discovery.data;
  if (!state) return null;
  if (!state.takes_settings) {
    if (osFamily === "windows") return null;
    return <span className={admin.dim}>{t("checks.rec.scanUpdate")}</span>;
  }

  // Until the poll has seen the scan just asked for, it still waits.
  if (asked !== null && state.scan?.requested_at === asked) setAsked(null);
  const scanning = busy || asked !== null || (state.scan?.waiting ?? false);

  async function scan() {
    setBusy(true);
    setFailure(null);
    try {
      const after = await api.scanNow(serverId);
      setAsked(after.scan?.requested_at ?? null);
      discovery.refresh();
    } catch (e) {
      setFailure(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <span className={styles.scan}>
      {failure && (
        <span role="alert" className={admin.hintError}>
          {failure}
        </span>
      )}
      <Button size="small" disabled={scanning} onClick={() => void scan()}>
        {scanning ? t("checks.rec.scanning") : t("checks.rec.scan")}
      </Button>
    </span>
  );
}
