"use client";

import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { useCallback, useEffect, useRef, useState } from "react";

import { rich, t } from "@/i18n";
import { ApiError, type IncidentDetail, type RemediationRunStatus, api, describeError, isUnauthorized } from "@/lib/api";
import { incidentTitle, isOffline, onSensorPage } from "@/lib/incidents";
import { incidentPageHref, incidentPeerHref, incidentsHref } from "@/lib/routes";
import { scopedHref, useScope } from "@/lib/scope";
import { REFRESH_MS, usePolledData } from "@/lib/usePolledData";
import { UUID } from "@/lib/uuid";
import { ButtonLink } from "@/components/ui/Button";
import { BackLink } from "@/components/ui/Form";
import { Page } from "@/components/ui/Page";
import { ErrorState, LoadingBlock, NotFound, RefreshLine, StaleBanner } from "@/components/ui/PageState";

import own from "./IncidentPage.module.css";
import { type Attempt, CHAT_REFRESH_MS, IncidentLayout, awaitsAnswer, loadAttempts } from "./IncidentLayout";

export { CHAT_REFRESH_MS };

/** The incident page for the `id` query parameter. */
export function IncidentView() {
  const id = useSearchParams().get("id");
  return <IncidentPage key={id} id={id} />;
}

interface Loaded {
  incident: IncidentDetail;
  attempts: Attempt[];
  run: RemediationRunStatus | null;
}

/**
 * The page of an incident without a sensor: a server or a relay offline.
 * A sensor's incident is on the sensor's page (ADR-0227), where this one
 * sends it: links in notifications, tickets and integrations stay valid.
 */
export function IncidentPage({ id }: { id: string | null }) {
  const valid = id !== null && UUID.test(id);
  const scope = useScope();
  const router = useRouter();
  // A resolved incident no longer changes: refreshes reuse it, unless the AI answers a message.
  const last = useRef<Loaded | null>(null);
  const [answering, setAnswering] = useState(false);
  const fetcher = useCallback(
    async (signal: AbortSignal) => {
      const previous = last.current;
      if (previous?.incident.state === "resolved" && !awaitsAnswer(previous.attempts[0])) return previous;
      const [incident, { attempts, run }] = await Promise.all([api.incident(id ?? "", signal), loadAttempts(id ?? "", signal)]);
      last.current = { incident, attempts, run };
      setAnswering(awaitsAnswer(attempts[0]));
      return last.current;
    },
    [id],
  );
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(fetcher, {
    enabled: valid,
    intervalMs: answering ? CHAT_REFRESH_MS : REFRESH_MS,
  });
  const onMessage = useCallback(() => {
    last.current = null;
    refresh();
  }, [refresh]);

  const incident = data?.incident;
  const elsewhere = incident && onSensorPage(incident) ? scopedHref(incidentPageHref(incident), scope) : null;
  useEffect(() => {
    if (elsewhere) router.replace(elsewhere);
  }, [elsewhere, router]);
  useEffect(() => {
    if (incident && !elsewhere) document.title = t("incidents.documentTitle", { title: incidentTitle(incident), host: incident.hostname });
  }, [incident, elsewhere]);

  if (!valid || (error instanceof ApiError && error.status === 404)) {
    return (
      <NotFound
        title={t("incidents.notFound")}
        actions={<ButtonLink href={scopedHref(incidentsHref(), scope)}>{t("incidents.backToIncidents")}</ButtonLink>}
      >
        {t("incidents.notFoundText")}
      </NotFound>
    );
  }
  if (!data || !incident || !updatedAt || elsewhere) {
    return error !== null && !isUnauthorized(error) ? (
      <ErrorState what={t("incidents.load.one")} error={describeError(error)} onRetry={refresh} />
    ) : (
      <LoadingBlock label={t("incidents.loading")} />
    );
  }

  const open = incident.state === "open";
  const host = (
    <Link href={scopedHref(incidentPeerHref(incident), scope)} className={own.underline}>
      {incident.hostname}
    </Link>
  );
  const title = isOffline(incident)
    ? rich(open ? "incidents.isOffline" : "incidents.wasOffline", { host })
    : rich("incidents.on", { title: incidentTitle(incident), host });
  return (
    <Page>
      <IncidentLayout
        incident={incident}
        attempts={data.attempts}
        run={data.run}
        title={title}
        back={<BackLink href={scopedHref(incidentsHref(), scope)}>{t("incidents.title")}</BackLink>}
        now={updatedAt}
        refreshLine={<RefreshLine updatedAt={updatedAt} stale={stale} />}
        stale={stale && <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
        chart={null}
        refresh={refresh}
        onMessage={onMessage}
      />
    </Page>
  );
}
