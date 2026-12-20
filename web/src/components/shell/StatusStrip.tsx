"use client";

import Link from "next/link";
import { usePathname, useSearchParams } from "next/navigation";
import { useCallback } from "react";

import { cx } from "@/components/ui/cx";
import { t } from "@/i18n";
import { activeLocale } from "@/i18n/locale";
import { api } from "@/lib/api";
import { incidentsHref, SILENCES_PATH } from "@/lib/routes";
import { scopedHref, useScope } from "@/lib/scope";
import { SERVER_STATES, STATE_TONES, stateHref } from "@/lib/serverState";
import { usePolledData } from "@/lib/usePolledData";

import styles from "./StatusStrip.module.css";

/**
 * The servers of the scope by state, at the top of every page (ADR-0130).
 * Critical and Warning open the open incidents of that severity, where the
 * problems are (ADR-0224); Silenced opens the Silences page (it has no
 * sidebar item); the others open the fleet filtered to that state. A count
 * above zero is tinted in its state's colour, OK in green, and a zero stays
 * plain. The count of the page shown is marked, and clicked again it drops
 * the filter. Nothing shows until it loads, nor for a fleet without servers.
 */
export function StatusStrip() {
  const scope = useScope();
  const pathname = usePathname();
  const params = useSearchParams();
  const fleet = pathname === "/" ? params.get("state") : null;
  const severity = pathname.replace(/\/$/, "") === "/incidents" ? params.get("severity") : null;
  const fetcher = useCallback(
    (signal: AbortSignal) => api.serverSummary(scope, signal),
    // The scope is compared by value; a new object each render must not refetch.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [scope.customerId, scope.siteId],
  );
  const data = usePolledData(fetcher).data;
  if (!data || data.total === 0) return null;

  return (
    <nav aria-label={t("shell.status.label")} className={styles.strip}>
      <ul className={styles.list}>
        {SERVER_STATES.map((state) => {
          const count = data[state] ?? 0;
          // Only an import makes servers that wait for their agent (ADR-0146),
          // and only a parent that is down makes them unreachable (ADR-0152).
          if ((state === "waiting" || state === "unreachable") && count === 0) return null;
          const tone = STATE_TONES[state];
          const silences = state === "silenced";
          const incidents = state === "critical" || state === "warning";
          const active = silences ? pathname.startsWith(SILENCES_PATH) : incidents ? severity === state : fleet === state;
          const href = silences
            ? SILENCES_PATH
            : incidents
              ? incidentsHref(active ? {} : { severity: state })
              : active
                ? "/"
                : stateHref(state);
          const tinted = count > 0;
          return (
            <li key={state}>
              <Link
                href={scopedHref(href, scope)}
                className={cx(styles.item, tinted && styles[tone], tinted && styles.tinted, active && styles.active)}
                aria-current={active ? "page" : undefined}
              >
                <span className={styles.count}>{count.toLocaleString(activeLocale())}</span> {t(`common.state.${state}`)}
              </Link>
            </li>
          );
        })}
      </ul>
    </nav>
  );
}
