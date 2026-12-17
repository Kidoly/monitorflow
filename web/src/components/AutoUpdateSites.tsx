"use client";

import { useId, useState } from "react";

import { rich, t } from "@/i18n";
import type { AutoUpdateChange, AutoUpdatePeerState, AutoUpdateSite, AutoUpdateStatus } from "@/lib/api";
import { useMultiCustomer } from "@/lib/me";
import { SITES_PATH, TOKENS_PATH } from "@/lib/routes";

import styles from "./AutoUpdate.module.css";
import { ProgressBar } from "./AutoUpdateOverview";
import { Button, ButtonLink, fieldClass } from "./ui/Button";
import { type Column, DataTable } from "./ui/DataTable";
import { Missing } from "./ui/Missing";
import type { Tone } from "./ui/tone";

const COUNTS = [
  ["up_to_date", "autoUpdate.count.upToDate"],
  ["pending", "autoUpdate.count.inProgress"],
  ["waiting", "autoUpdate.count.waiting"],
  ["failed", "autoUpdate.count.failed"],
] as const;

const sum = (s: AutoUpdateSite) => COUNTS.reduce((n, [state]) => n + s.totals[state], 0);

/** Where a site's agents stand, in a few words. */
export function siteState(site: AutoUpdateSite, paused: boolean): [string, Tone | null] {
  const { totals } = site;
  if (!site.enabled) return [t("autoUpdate.off"), "neutral"];
  if (sum(site) === 0) return [t("autoUpdate.site.empty"), null];
  if (site.phase === "blocked") return [t("autoUpdate.phase.blocked"), "bad"];
  if (totals.failed > 0) return [t("autoUpdate.count.failed", { count: totals.failed }), "bad"];
  if (totals.waiting + totals.pending === 0) return [t("autoUpdate.tile.upToDate"), "ok"];
  if (paused) return [t("autoUpdate.why.paused"), "warn"];
  if (totals.pending === 0 && totals.waiting === totals.waiting_offline) {
    return [t("autoUpdate.site.offline", { count: totals.waiting }), "warn"];
  }
  if (totals.pending === 0 && totals.waiting === totals.waiting_for_relay) return [t("autoUpdate.why.relay"), "neutral"];
  return [t(`autoUpdate.phase.${site.phase ?? "rolling"}`), "info"];
}

/** "15 up to date · 1 waiting", each count opening the list of those on the site. */
function Counts({
  site,
  href,
  onOpen,
}: {
  site: AutoUpdateSite;
  href: (state: AutoUpdatePeerState, site: string) => string;
  onOpen: (state: AutoUpdatePeerState, site: string) => void;
}) {
  const shown = COUNTS.filter(([state]) => site.totals[state] > 0);
  return (
    <span className={styles.note}>
      {shown.map(([state, key], i) => (
        <span key={state}>
          {i > 0 && " · "}
          <a
            href={href(state, site.id)}
            onClick={(e) => {
              e.preventDefault();
              onOpen(state, site.id);
            }}
          >
            {t(key, { count: site.totals[state] })}
          </a>
        </span>
      ))}
    </span>
  );
}

/** Each site: where its agents and relays stand, and turning automatic updates off or on for it. */
export function SiteTable({
  status,
  busy,
  onSite,
  href,
  onOpen,
}: {
  status: AutoUpdateStatus;
  busy: boolean;
  onSite: (site: AutoUpdateSite, enabled: boolean | null, what: string) => void;
  href: (relays: boolean) => (state: AutoUpdatePeerState, site: string) => string;
  onOpen: (relays: boolean, state: AutoUpdatePeerState, site: string) => void;
}) {
  const multiCustomer = useMultiCustomer();
  const { settings } = status;
  const relaysOf = (site: AutoUpdateSite) => status.relays.sites.find((s) => s.id === site.id);
  const columns: Column<AutoUpdateSite>[] = [
    {
      key: "site",
      header: t("autoUpdate.column.site"),
      cell: (s) => (
        <>
          <strong>{s.name}</strong> {multiCustomer && <span className={styles.dim}>· {s.customer_name}</span>}
        </>
      ),
    },
    {
      key: "state",
      header: t("autoUpdate.column.state"),
      className: styles.wrapCell,
      cell: (s) => {
        const [word, tone] = siteState(s, settings.paused);
        return (
          <span className={styles.why}>
            {tone ? <span className={`${styles.tag} ${styles[`tag-${tone}`]}`}>{word}</span> : <span className={styles.dim}>{word}</span>}
            {/* Only sites that override the server-wide setting say so. */}
            {s.auto_update !== null && <span className={styles.note}>{t("autoUpdate.site.setHere")}</span>}
          </span>
        );
      },
    },
    {
      key: "progress",
      header: t("autoUpdate.column.agentsUpToDate"),
      className: styles.wrapCell,
      cell: (s) => {
        const relays = relaysOf(s);
        if (sum(s) === 0 && (!relays || sum(relays) === 0)) return <Missing word="none" className={styles.dim} />;
        return (
          <span className={styles.why}>
            {sum(s) > 0 && (
              <span className={styles.siteProgress}>
                <ProgressBar kind={s.totals} small />
                {s.totals.up_to_date}/{sum(s)}
              </span>
            )}
            <Counts site={s} href={href(false)} onOpen={(state, id) => onOpen(false, state, id)} />
            {relays && sum(relays) > 0 && (
              <span className={styles.note}>
                {t("autoUpdate.relays")}{" "}
                <Counts site={relays} href={href(true)} onOpen={(state, id) => onOpen(true, state, id)} />
              </span>
            )}
          </span>
        );
      },
    },
  ];
  return (
    <section className={styles.card} aria-label={t("autoUpdate.bySite")}>
      <h2 className={styles.cardTitle}>{t("autoUpdate.bySite")}</h2>
      <div className={styles.stack}>
        <DataTable
          bare
          label={t("autoUpdate.bySite")}
          columns={columns}
          rows={status.agents.sites}
          rowKey={(s) => s.id}
          rowActions={(s) => {
            if (sum(s) === 0) {
              return (
                <ButtonLink size="small" className={styles.quiet} href={TOKENS_PATH}>
                  {t("autoUpdate.site.addAgent")}
                </ButtonLink>
              );
            }
            // On again: inherit when the server-wide setting is on, else turn it on for the site.
            const next = s.enabled ? false : settings.enabled ? null : true;
            const label = s.enabled ? t("autoUpdate.turnOff") : t("autoUpdate.turnOn");
            return (
              <Button
                disabled={busy}
                aria-label={t(s.enabled ? "autoUpdate.site.turnOffFor" : "autoUpdate.site.turnOnFor", { site: s.name })}
                onClick={() => onSite(s, next, label)}
              >
                {label}
              </Button>
            );
          }}
        />
      </div>
    </section>
  );
}

/** The safety stop, the sites' own settings, pausing and turning everything off. */
export function SettingsSection({
  status,
  busy,
  onChange,
}: {
  status: AutoUpdateStatus;
  busy: boolean;
  onChange: (change: AutoUpdateChange, what: string) => void;
}) {
  const { settings } = status;
  const thresholdId = useId();
  const [threshold, setThreshold] = useState(String(settings.failure_threshold));
  const wanted = Number(threshold);
  const validThreshold = Number.isInteger(wanted) && wanted >= 1 && wanted <= 1000;
  return (
    <section className={styles.card} aria-label={t("autoUpdate.settings")}>
      <h2 className={styles.cardTitle}>{t("autoUpdate.settings")}</h2>
      <div className={styles.boxes}>
        <form
          className={styles.box}
          aria-label={t("autoUpdate.safety")}
          onSubmit={(e) => {
            e.preventDefault();
            if (validThreshold) onChange({ failure_threshold: wanted }, t("autoUpdate.changingThreshold"));
          }}
        >
          <h3>{t("autoUpdate.safety")}</h3>
          <div className={styles.threshold}>
            {rich("autoUpdate.thresholdLine", {
              field: (
                <input
                  id={thresholdId}
                  className={fieldClass}
                  type="number"
                  min={1}
                  max={1000}
                  aria-label={t("autoUpdate.threshold")}
                  value={threshold}
                  onChange={(e) => setThreshold(e.target.value)}
                />
              ),
            })}
            <Button type="submit" disabled={busy || !validThreshold || wanted === settings.failure_threshold}>
              {t("autoUpdate.save")}
            </Button>
          </div>
          <p className={styles.muted}>{t("autoUpdate.safetyNote")}</p>
        </form>
        <div className={styles.box}>
          <h3>{t("autoUpdate.overrides")}</h3>
          <p className={styles.muted}>{t("autoUpdate.overridesNote")}</p>
          <ButtonLink size="small" className={styles.quiet} href={SITES_PATH}>
            {t("autoUpdate.overridesLink")}
          </ButtonLink>
        </div>
      </div>
      <div className={styles.actions}>
        <div className={styles.action}>
          <Button
            className={styles.calm}
            disabled={busy}
            onClick={() =>
              onChange({ paused: !settings.paused }, settings.paused ? t("autoUpdate.resumingAll") : t("autoUpdate.pausing"))
            }
          >
            {settings.paused ? t("autoUpdate.resumeAll") : t("autoUpdate.pauseAll")}
          </Button>
          <p className={styles.muted}>{settings.paused ? t("autoUpdate.resumeNote") : t("autoUpdate.pauseNote")}</p>
        </div>
        <div className={styles.action}>
          <Button
            className={settings.enabled ? styles.dangerOutline : undefined}
            disabled={busy || settings.enabled_locked}
            onClick={() =>
              onChange(
                { enabled: !settings.enabled },
                settings.enabled ? t("autoUpdate.turningOff") : t("autoUpdate.turningOn"),
              )
            }
          >
            {settings.enabled ? t("autoUpdate.disable") : t("autoUpdate.enable")}
          </Button>
          <p className={styles.muted}>
            {settings.enabled_locked
              ? t("autoUpdate.lockedNote")
              : settings.enabled
                ? t("autoUpdate.disableNote")
                : t("autoUpdate.enableNote")}
          </p>
        </div>
      </div>
    </section>
  );
}
