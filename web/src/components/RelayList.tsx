"use client";

import Link from "next/link";
import { useCallback, useState } from "react";

import { Card, ListRow, RowList } from "@/components/fleetSettings/ui/Card";
import { BackButton } from "@/components/fleetSettings/ui/Form";
import { Dot, Tag } from "@/components/fleetSettings/ui/Pill";
import fleet from "@/components/fleetSettings/Fleet.module.css";
import { Button } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { Banner, EmptyState, ErrorState, LoadingBlock, PageHeader, RefreshLine, StaleBanner } from "@/components/ui/PageState";
import { RelativeTime } from "@/components/ui/RelativeTime";
import { Label } from "@/components/ui/StatusLabel";
import type { Tone } from "@/components/ui/tone";
import { t } from "@/i18n";
import { type Me, type Relay, api, describeError } from "@/lib/api";
import { certificateProblem, certificateState } from "@/lib/certificates";
import { administersCustomer, multiCustomer } from "@/lib/me";
import { relayHref } from "@/lib/routes";
import { usePolledData } from "@/lib/usePolledData";

import { AddRelay, ConfirmRelayNames } from "./AddRelay";
import { AdminLayout } from "./AdminLayout";
import styles from "./RelayList.module.css";

/** `/settings/relays/`: every relay the user reads. */
export function RelayListPage() {
  return <AdminLayout>{(me) => <RelayList me={me} />}</AdminLayout>;
}

/** Online, Offline, or Revoked once revoked whatever the stream says. */
export function relayStatus(relay: Pick<Relay, "status" | "revoked_at">) {
  return relay.revoked_at ? "revoked" : relay.status;
}

const STATUS_TONE: Record<string, Tone> = { online: "ok", offline: "bad", revoked: "neutral" };

/** "Valid", or a tinted problem once renewal is late or failed; "None" without an unrevoked certificate. */
export function CertificateCell({ notAfter, now }: { notAfter: string | null; now: Date }) {
  if (!notAfter) return <span className={fleet.muted}>{t("relays.certificate.none")}</span>;
  const problem = certificateProblem(notAfter, now);
  if (!problem) return <>{t("relays.certificate.valid")}</>;
  return <Label tone={certificateState(notAfter, now) === "failed" ? "bad" : "warn"}>{problem}</Label>;
}

/** One relay: its state as a dot and words, where it is, what it carries and when it last spoke. */
function RelayRow({ relay, me, now }: { relay: Relay; me: Me; now: Date }) {
  const status = relayStatus(relay);
  const problem = relay.cert_not_after ? certificateProblem(relay.cert_not_after, now) : null;
  const facts = [
    multiCustomer(me) ? `${t("relays.row.site", { site: relay.site_name })} · ${relay.customer_name}` : t("relays.row.site", { site: relay.site_name }),
    relay.server_count === 0
      ? t("relays.row.noServer")
      : t("relays.row.servers", { count: relay.server_count, connected: relay.connected_agents }),
  ];
  return (
    <ListRow
      href={relayHref(relay.id)}
      lead={<Dot tone={STATUS_TONE[status] ?? "neutral"} />}
      title={
        <span className={styles.name}>
          {relay.peer_id}
          {relay.pending_names && <Tag tone="warn">{t("relays.toConfirm")}</Tag>}
        </span>
      }
      description={
        <>
          {facts.join(" · ")} ·{" "}
          {relay.last_heartbeat ? (
            <>
              {t(`relays.row.${status === "online" ? "online" : status === "revoked" ? "revoked" : "offline"}`)}{" "}
              <RelativeTime value={relay.last_heartbeat} now={now} />
            </>
          ) : (
            t("relays.row.neverSeen")
          )}
          {relay.relay_version && <> · v{relay.relay_version}</>}
          {relay.server_names.length > 0 && !relay.pending_names && (
            <>
              {" · "}
              <span className={fleet.mono}>{relay.server_names.join(", ")}</span>
            </>
          )}
        </>
      }
      status={
        problem ? (
          <CertificateCell notAfter={relay.cert_not_after} now={now} />
        ) : !relay.cert_not_after ? (
          <span className={fleet.muted}>{t("relays.row.noCertificate")}</span>
        ) : undefined
      }
    />
  );
}

export function RelayList({ me }: { me: Me }) {
  const [adding, setAdding] = useState(false);
  const [confirmed, setConfirmed] = useState<Relay | null>(null);
  const fetcher = useCallback(async (signal: AbortSignal) => (await api.relays(signal)).relays, []);
  const { data: relays, error, stale, failures, updatedAt, refresh } = usePolledData(fetcher);
  const now = updatedAt ?? new Date();
  const canEnroll = administersCustomer(me);

  if (adding) {
    return (
      <div className={cx(fleet.page, fleet.narrow)}>
        <BackButton onClick={() => setAdding(false)}>{t("relays.title")}</BackButton>
        <AddRelay me={me} onDone={() => setAdding(false)} />
      </div>
    );
  }

  const waiting = relays?.filter((relay) => relay.pending_names && administersCustomer(me, relay.customer_id)) ?? [];
  return (
    <div className={cx(fleet.page, fleet.narrow)}>
      <PageHeader
        title={t("relays.title")}
        meta={relays || error ? <RefreshLine updatedAt={updatedAt} stale={stale} /> : undefined}
        // With no relay yet, the empty state below has the button.
        actions={
          canEnroll &&
          relays?.length !== 0 && (
            <Button variant="k" onClick={() => setAdding(true)}>
              {t("relays.add")}
            </Button>
          )
        }
        sub={<p className={fleet.description}>{t("relays.description")}</p>}
      />
      {stale && updatedAt && (
        <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />
      )}
      {waiting.map((relay) => (
        <ConfirmRelayNames
          key={relay.id}
          relay={relay}
          onConfirmed={() => {
            setConfirmed(relay);
            refresh();
          }}
          onRemoved={refresh}
        />
      ))}
      {confirmed && (
        <Banner tone="info">
          {t("relays.ready", { name: confirmed.peer_id })}{" "}
          <Link href={relayHref(confirmed.id)}>{t("relays.addServersBehind")}</Link>
        </Banner>
      )}
      {!relays && error ? (
        <ErrorState what={t("relays.what")} error={describeError(error)} onRetry={refresh} />
      ) : !relays ? (
        <LoadingBlock label={t("relays.loading")} />
      ) : relays.length === 0 ? (
        <EmptyState
          title={t("relays.empty.title")}
          actions={
            canEnroll && (
              <Button variant="k" onClick={() => setAdding(true)}>
                {t("relays.add")}
              </Button>
            )
          }
        >
          {t("relays.empty.note")}
        </EmptyState>
      ) : (
        <Card flush aria-label={t("relays.title")}>
          <RowList>
            {relays.map((relay) => (
              <RelayRow key={relay.id} relay={relay} me={me} now={now} />
            ))}
          </RowList>
        </Card>
      )}
    </div>
  );
}
