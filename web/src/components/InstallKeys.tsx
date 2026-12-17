"use client";

import { useId, useState } from "react";

import { Button } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { StatusLabel } from "@/components/ui/StatusLabel";
import { formatAgo } from "@/components/ui/time";
import { t } from "@/i18n";
import { type InstallKey, type PendingHost, api, describeError } from "@/lib/api";
import { formatWhen } from "@/lib/clock";
import { placeLabel } from "@/lib/customers";
import { useMultiCustomer } from "@/lib/me";

import styles from "./AdminPages.module.css";
import o from "./Onboarding.module.css";

export const DAY = 86_400;

/** Validity choices; the API takes one hour to one year, 30 days by default. */
export const VALIDITY = [
  [DAY, "install.validity.1d"],
  [7 * DAY, "install.validity.7d"],
  [30 * DAY, "install.validity.30d"],
  [90 * DAY, "install.validity.90d"],
  [365 * DAY, "install.validity.1y"],
] as const;

/** "3 of 10 hosts", or "3 hosts" without a limit. */
export function hostsWords(key: Pick<InstallKey, "host_count" | "max_hosts">): string {
  return key.max_hosts === null
    ? t("install.hosts", { count: key.host_count })
    : t("install.hostsOf", { done: key.host_count, count: key.max_hosts });
}

/** When a token or an install command was made, and by whom. */
export function createdCell(row: { created_at: string; created_by_username: string | null }, now: Date) {
  return (
    <>
      {formatWhen(new Date(row.created_at), now)}{" "}
      <span className={styles.dim}>
        {t("install.tokens.by", { name: row.created_by_username ?? t("install.tokens.byUnknown") })}
      </span>
    </>
  );
}

/** When it expires, with the time left while it still works. */
export function expiresCell(expiresAt: string, live: boolean, now: Date) {
  const expires = new Date(expiresAt);
  return live ? (
    <>
      {formatWhen(expires, now)} <span className={styles.dim}>· {formatAgo(expires, now)}</span>
    </>
  ) : (
    formatWhen(expires, now)
  );
}

/** Hosts enrolled by a key that asks for approval: they connect once approved. */
export function PendingHosts({ hosts, now, onChange }: { hosts: PendingHost[]; now: Date; onChange: () => void }) {
  const titleId = useId();
  const [error, setError] = useState<string | null>(null);
  if (hosts.length === 0) return null;

  async function approve(host: PendingHost) {
    setError(null);
    try {
      await api.decidePendingHost(host.peer_id, "approve");
      onChange();
    } catch (e) {
      setError(t("install.pending.approveFailed", { name: host.hostname, error: describeError(e) }));
    }
  }

  return (
    <section className={cx(o.card, o.cardList)} aria-labelledby={titleId}>
      <div>
        <h2 className={o.cardTitle}>
          <span id={titleId}>{t("install.pending.title")}</span> <span className={o.count}>{hosts.length}</span>
        </h2>
        <p className={o.muted}>{t("install.pending.note")}</p>
      </div>
      <ul className={o.list} aria-label={t("install.pending.label")}>
        {hosts.map((host) => (
          <li key={host.peer_id} className={o.item} aria-label={host.hostname}>
            <div className={o.itemMain}>
              <div className={o.itemTitle}>
                <span className={o.mono}>{host.hostname}</span>
                {host.peer_id !== host.hostname && (
                  <span className={o.count}>{t("install.pending.named", { name: host.peer_id })}</span>
                )}
              </div>
              <div className={o.itemSub}>
                {[
                  host.site_name,
                  host.source ? t("install.pending.fromAddress", { address: host.source }) : null,
                  t("install.pending.installedWhen", { when: formatWhen(new Date(host.created_at), now) }),
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </div>
            </div>
            <div className={o.itemActions}>
              <Button
                variant="k"
                size="small"
                onClick={() => void approve(host)}
                aria-label={t("install.pending.approveName", { name: host.hostname })}
              >
                {t("install.pending.approve")}
              </Button>
              <InlineConfirm
                layout="row"
                trigger={t("install.pending.reject")}
                triggerVariant="default"
                triggerName={t("install.pending.rejectName", { name: host.hostname })}
                title={t("install.pending.rejectTitle")}
                consequence={t("install.pending.rejectConsequence", { name: host.peer_id })}
                confirmLabel={t("install.pending.rejectConfirm")}
                pendingLabel={t("install.pending.rejecting")}
                onConfirm={async () => {
                  await api.decidePendingHost(host.peer_id, "reject");
                  onChange();
                }}
                describeError={(e) => t("install.pending.rejectFailed", { error: describeError(e) })}
              />
            </div>
          </li>
        ))}
      </ul>
      {error && (
        <p className={o.error} role="alert">
          {error}
        </p>
      )}
    </section>
  );
}

/**
 * The install commands still working, without their secret, each with
 * Revoke; expired and revoked ones open on demand.
 */
export function InstallKeyTable({
  keys,
  now,
  onChange,
}: {
  keys: InstallKey[] | undefined;
  now: Date;
  onChange: () => void;
}) {
  const titleId = useId();
  const multiCustomer = useMultiCustomer();
  const [showAll, setShowAll] = useState(false);
  const active = keys?.filter((key) => key.state === "active") ?? [];
  const inactive = (keys?.length ?? 0) - active.length;
  const rows = showAll ? (keys ?? []) : active;
  return (
    <section className={cx(o.card, o.cardList)} aria-labelledby={titleId}>
      <div className={o.row}>
        <h2 className={o.cardTitle}>
          <span id={titleId}>{t("install.keys.activeTitle")}</span> <span className={o.count}>{keys ? active.length : ""}</span>
        </h2>
        {inactive > 0 && (
          <Button size="small" variant="ghost" aria-expanded={showAll} onClick={() => setShowAll(!showAll)}>
            {showAll ? t("install.keys.hideInactive") : t("install.keys.showInactive", { count: inactive })}
          </Button>
        )}
      </div>
      {keys && keys.length === 0 ? (
        <p className={o.note}>{t("install.keys.none")}</p>
      ) : keys && rows.length === 0 ? (
        <p className={o.note}>{t("install.keys.noneActive")}</p>
      ) : (
        <ul className={o.list} aria-label={t("install.keys.activeTitle")} aria-busy={!keys}>
          {rows.map((key) => {
            const live = key.state === "active";
            const expires = new Date(key.expires_at);
            return (
              <li key={key.id} className={o.item} aria-label={placeLabel(key.customer_name, key.site_name, multiCustomer)}>
                <div className={cx(o.itemMain, !live && o.itemMuted)}>
                  <div className={o.itemTitle}>
                    {t("install.keys.line", {
                      site: placeLabel(key.customer_name, key.site_name, multiCustomer),
                      hosts: hostsWords(key),
                    })}
                    {key.role === "relay" && <span className={cx(o.tag, o.tagNeutral)}>{t("install.keys.relayTag")}</span>}
                    {key.require_approval && <span className={o.tag}>{t("install.keys.approvalTag")}</span>}
                  </div>
                  <div className={o.itemSub}>
                    {live
                      ? t("install.keys.expiresIn", { in: formatAgo(expires, now) })
                      : t("install.keys.expiredOn", { when: formatWhen(expires, now) })}
                    {" · "}
                    {t("install.keys.createdBy", {
                      when: formatWhen(new Date(key.created_at), now),
                      name: key.created_by_username ?? t("install.tokens.byUnknown"),
                    })}
                  </div>
                </div>
                {live ? (
                  <InlineConfirm
                    layout="row"
                    trigger={t("install.tokens.revoke")}
                    triggerVariant="default"
                    triggerName={t("install.keys.revokeName", { site: key.site_name })}
                    title={t("install.keys.revokeTitle")}
                    consequence={t("install.keys.revokeConsequence")}
                    confirmLabel={t("install.keys.revokeConfirm")}
                    pendingLabel={t("install.revoking")}
                    onConfirm={async () => {
                      await api.revokeInstallKey(key.id);
                      onChange();
                    }}
                    describeError={(e) => t("install.keys.revokeFailed", { error: describeError(e) })}
                  />
                ) : (
                  <StatusLabel kind="installKey" value={key.state} />
                )}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
