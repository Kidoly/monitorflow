"use client";

import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { useCallback, useState } from "react";

import { rich, t } from "@/i18n";
import { type NetworkScanAddResult, type NetworkScanHost, api, describeError } from "@/lib/api";
import { active, checksWords, failureText, probeWords, sections } from "@/lib/discovery";
import { DISCOVERY_PATH, TOKENS_PATH, discoveryEditHref, serverHref } from "@/lib/routes";
import { scopedHref, useScope } from "@/lib/scope";
import { usePolledData } from "@/lib/usePolledData";
import { Button, ButtonLink, fieldClass } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { type Column, DataTable, PrimaryCell } from "@/components/ui/DataTable";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { Page } from "@/components/ui/Page";
import { Banner, NotFound, PageHeader, RefreshLine } from "@/components/ui/PageState";
import { RelativeTime } from "@/components/ui/RelativeTime";
import { Label } from "@/components/ui/StatusLabel";

import styles from "./AdminPages.module.css";
import o from "./Onboarding.module.css";
import { useScannableSites } from "./NetworkScanForm";
import { LoadState } from "./LoadState";

const TEMPLATES = ["switch", "router", "firewall", "printer", "ups", "nas", "generic"] as const;

/** What answered, in words: "Answers ping · Open ports 22, 80 · SNMP: UPS card". */
function answeredWords(host: NetworkScanHost): string {
  const parts = [host.ping ? t("discovery.pingAnswers") : t("discovery.noPing")];
  if (host.ports.length > 0) parts.push(t("discovery.openPorts", { ports: host.ports.join(", ") }));
  if (host.snmp) parts.push(t("discovery.snmpSays", { description: host.snmp_description ?? host.snmp_name ?? "" }));
  return parts.join(" · ");
}

/** The proposal of `host` in one line. */
function proposalWords(host: NetworkScanHost): string {
  const p = host.proposal;
  switch (p.action) {
    case "agent":
      return t(p.os === "windows" ? "discovery.proposal.agent.windows" : "discovery.proposal.agent.linux");
    case "snmp_device":
      return t("discovery.proposal.snmp_device", {
        template: t(`devices.template.${(p.template ?? "generic") as "switch"}`),
      });
    case "monitored":
      return t("discovery.proposal.monitored", {
        name: p.monitored_by?.name ?? "",
        how: t(`discovery.matched.${p.monitored_by?.matched_by ?? "address"}`),
      });
    default:
      return t("discovery.proposal.device");
  }
}

/** Words for what `add` did. */
function addedWords(result: NetworkScanAddResult): string[] {
  const lines = result.added.length > 0 ? [t("discovery.added", { count: result.added.length })] : [];
  for (const s of result.skipped) lines.push(t(`discovery.skipped.${s.reason}`, { address: s.address }));
  return lines;
}

/** Fleet › Network scans › one scan (ADR-0154). */
export function NetworkScanView() {
  const id = useSearchParams().get("id") ?? "";
  const scope = useScope();
  const router = useRouter();
  const sites = useScannableSites();
  const [busy, setBusy] = useState<string | null>(null);
  const [message, setMessage] = useState<{ tone: "ok" | "bad"; lines: string[] } | null>(null);
  const [templates, setTemplates] = useState<Record<string, string>>({});
  const [showDismissed, setShowDismissed] = useState(false);
  const fetcher = useCallback(
    (signal: AbortSignal) =>
      Promise.all([api.networkScan(id, signal), api.networkScanResults(id, signal)]).then(([scan, results]) => ({
        scan,
        results,
      })),
    [id],
  );
  const [fast, setFast] = useState(false);
  const { data, error, stale, updatedAt, refresh } = usePolledData(fetcher, {
    enabled: id !== "",
    intervalMs: fast ? 3_000 : 15_000,
  });
  const running = active(data?.results.current);
  if (running !== fast) setFast(running);

  if (!data) {
    if (error && describeError(error).toLowerCase().includes("not found")) {
      return (
        <Page>
          <NotFound title={t("discovery.view.notFound")} />
        </Page>
      );
    }
    return (
      <Page>
        <LoadState what={t("discovery.title")} error={error} onRetry={refresh} />
      </Page>
    );
  }
  const { scan, results } = data;
  const canModify = sites?.some((s) => s.id === scan.site_id) ?? false;
  const now = new Date();
  const { proposed, monitored, dismissed } = sections(results.hosts);
  const addable = proposed.filter((h) => h.proposal.action !== "agent");

  async function act(key: string, action: () => Promise<string[] | void>) {
    setBusy(key);
    setMessage(null);
    try {
      const lines = await action();
      if (lines) setMessage({ tone: "ok", lines });
      refresh();
    } catch (e) {
      setMessage({ tone: "bad", lines: [t("discovery.actionFailed", { error: describeError(e) })] });
    } finally {
      setBusy(null);
    }
  }
  const add = (hosts: NetworkScanHost[], all = false) =>
    act(all ? "all" : (hosts[0]?.address ?? ""), async () =>
      addedWords(
        await api.addFromNetworkScan(
          scan.id,
          all
            ? { all: true }
            : {
                devices: hosts.map((h) => ({
                  address: h.address,
                  ...(templates[h.address] && { template: templates[h.address] }),
                })),
              },
        ),
      ),
    );

  const current = results.current;
  const last = scan.last_run;
  const status = current ? (
    <Banner tone="info" role="status">
      {current.state === "running"
        ? t("discovery.view.scanning", { scanned: current.scanned, addresses: current.addresses })
        : scan.probe === "relay"
          ? t("discovery.view.queuedRelay", { name: scan.probe_key })
          : t("discovery.view.queued")}
    </Banner>
  ) : last?.state === "failed" ? (
    <Banner tone="bad">{failureText(last)}</Banner>
  ) : null;
  const run = results.run;

  const columns: Column<NetworkScanHost>[] = [
    {
      key: "address",
      header: t("discovery.column.address"),
      cell: (h) => (
        <PrimaryCell
          title={
            <>
              {h.address}{" "}
              {h.new && (
                <Label tone="info" small>
                  {t("discovery.newBadge")}
                </Label>
              )}
            </>
          }
          sub={[h.name, h.mac].filter(Boolean).join(" · ") || undefined}
        />
      ),
    },
    { key: "what", header: t("discovery.column.what"), className: styles.wrap, cell: (h) => answeredWords(h) },
    {
      key: "proposal",
      header: t("discovery.column.proposal"),
      className: styles.wrap,
      cell: (h) => (
        <>
          {h.proposal.monitored_by ? (
            <a href={scopedHref(serverHref(h.proposal.monitored_by.server_id), scope)}>{proposalWords(h)}</a>
          ) : (
            proposalWords(h)
          )}
          {h.proposal.checks.length > 0 && h.proposal.action !== "monitored" && (
            <span className={styles.dim}>
              <br />
              {t("discovery.checks", { checks: checksWords(h) })}
            </span>
          )}
          {h.proposal.action === "snmp_device" && canModify && (
            <label className={styles.field}>
              {t("discovery.template")}
              <select
                className={fieldClass}
                value={templates[h.address] ?? h.proposal.template ?? "generic"}
                onChange={(e) => setTemplates({ ...templates, [h.address]: e.target.value })}
              >
                {TEMPLATES.map((key) => (
                  <option key={key} value={key}>
                    {t(`devices.template.${key}`)}
                  </option>
                ))}
              </select>
            </label>
          )}
        </>
      ),
    },
  ];
  const actions = (h: NetworkScanHost) =>
    canModify && (
      <div className={styles.buttons}>
        {h.proposal.action === "agent" && (
          <ButtonLink variant="k" size="small" href={scopedHref(TOKENS_PATH, scope)}>
            {t("discovery.install")}
          </ButtonLink>
        )}
        {h.proposal.action !== "dismissed" && (
          <Button
            size="small"
            variant={h.proposal.action === "agent" ? "default" : "k"}
            disabled={busy !== null}
            aria-label={`${h.proposal.action === "agent" ? t("discovery.addAsDevice") : t("discovery.add")} ${h.address}`}
            onClick={() => void add([h])}
          >
            {busy === h.address ? t("discovery.adding") : h.proposal.action === "agent" ? t("discovery.addAsDevice") : t("discovery.add")}
          </Button>
        )}
        <Button
          size="small"
          variant="ghost"
          disabled={busy !== null}
          aria-label={`${h.proposal.action === "dismissed" ? t("discovery.restore") : t("discovery.dismiss")} ${h.address}`}
          onClick={() =>
            void act(`d${h.address}`, () =>
              h.proposal.action === "dismissed"
                ? api.restoreScanAddress(scan.id, h.address)
                : api.dismissScanAddress(scan.id, h.address),
            )
          }
        >
          {h.proposal.action === "dismissed" ? t("discovery.restore") : t("discovery.dismiss")}
        </Button>
      </div>
    );

  return (
    <div className={o.column}>
      <Link className={o.back} href={scopedHref(DISCOVERY_PATH, scope)}>
        {t("discovery.back")}
      </Link>
      <div className={o.head}>
        <PageHeader
          title={scan.name}
          meta={<RefreshLine updatedAt={updatedAt} stale={stale} />}
          actions={
            canModify && (
              <>
                <Button
                  variant="k"
                  disabled={current !== null || busy !== null}
                  onClick={() => void act("run", async () => void (await api.runNetworkScan(scan.id)))}
                >
                  {t("discovery.view.scanNow")}
                </Button>
                <ButtonLink href={scopedHref(discoveryEditHref(scan.id), scope)}>{t("discovery.view.edit")}</ButtonLink>
              </>
            )
          }
        />
        <p className={o.lead}>
          <span className={o.mono}>{scan.targets.join(", ")}</span> · {t("discovery.view.from", { probe: probeWords(scan) })}
        </p>
      </div>
      {status}
      {message && (
        <Banner tone={message.tone} role="status">
          {message.lines.map((line) => (
            <div key={line}>{line}</div>
          ))}
        </Banner>
      )}
      {!run ? (
        !current && <p className={o.note}>{t("discovery.view.never")}</p>
      ) : (
        <>
          <div className={o.stack}>
            <p className={o.note}>
              {run.finished_at && (
                <>
                  {rich("discovery.view.lastRun", { when: <RelativeTime value={run.finished_at} now={now} /> })}{" "}
                </>
              )}
              {t("discovery.view.answered", { count: run.answered })}{" "}
              {run.compared && t("discovery.view.changes", { new: run.new, gone: run.gone.length })}
            </p>
            {run.gone.length > 0 && (
              <p className={o.note}>{t("discovery.view.gone", { addresses: run.gone.join(", ") })}</p>
            )}
            {run.dropped > 0 && <p className={o.note}>{t("discovery.view.dropped", { count: run.dropped })}</p>}
          </div>
          {run.ping_error && (
            <Banner tone="warn">{t("discovery.view.pingError", { probe: probeWords(scan), error: run.ping_error })}</Banner>
          )}
          <section className={o.card} aria-labelledby="scan-proposed">
            <div className={o.row}>
              <h2 id="scan-proposed" className={o.cardTitle}>
                {t("discovery.section.proposed")} <span className={o.count}>{proposed.length}</span>
              </h2>
              {canModify && addable.length > 0 && (
                <Button variant="k" size="small" disabled={busy !== null} onClick={() => void add(addable, true)}>
                  {busy === "all" ? t("discovery.adding") : t("discovery.addAll", { count: addable.length })}
                </Button>
              )}
            </div>
            {proposed.length === 0 ? (
              <p className={o.note}>
                {run.answered === 0
                  ? t("discovery.section.noAnswer", { targets: scan.targets.join(", "), probe: probeWords(scan) })
                  : t("discovery.section.nothing")}
              </p>
            ) : (
              <div className={o.phoneStack}>
                <DataTable
                  bare
                  label={t("discovery.section.proposed")}
                  columns={columns}
                  rows={proposed}
                  rowKey={(h) => h.address}
                  rowActions={actions}
                />
              </div>
            )}
          </section>
          {monitored.length > 0 && (
            <section className={o.card} aria-labelledby="scan-monitored">
              <h2 id="scan-monitored" className={o.cardTitle}>
                {t("discovery.section.monitored")} <span className={o.count}>{monitored.length}</span>
              </h2>
              <div className={o.phoneStack}>
                <DataTable
                  bare
                  label={t("discovery.section.monitored")}
                  columns={columns}
                  rows={monitored}
                  rowKey={(h) => h.address}
                />
              </div>
            </section>
          )}
          {dismissed.length > 0 && (
            <section className={cx(o.card, o.dashed)} aria-label={t("discovery.section.dismissed")}>
              <div className={o.row}>
                <h2 className={o.cardTitle}>
                  {t("discovery.section.dismissed")} <span className={o.count}>{dismissed.length}</span>
                </h2>
                <Button size="small" aria-expanded={showDismissed} onClick={() => setShowDismissed(!showDismissed)}>
                  {showDismissed ? t("discovery.hideDismissed") : t("discovery.showDismissed", { count: dismissed.length })}
                </Button>
              </div>
              {showDismissed && (
                <div className={o.phoneStack}>
                  <DataTable
                    bare
                    label={t("discovery.section.dismissed")}
                    columns={columns}
                    rows={dismissed}
                    rowKey={(h) => h.address}
                    rowActions={actions}
                    rowMuted={() => true}
                  />
                </div>
              )}
            </section>
          )}
        </>
      )}
      {canModify && (
        <div className={o.actions}>
          <InlineConfirm
            trigger={t("discovery.view.delete")}
            title={t("discovery.view.deleteConfirm", { name: scan.name })}
            consequence=""
            confirmLabel={t("discovery.view.delete")}
            onConfirm={async () => {
              await api.deleteNetworkScan(scan.id);
              router.push(scopedHref(DISCOVERY_PATH, scope));
            }}
          />
        </div>
      )}
    </div>
  );
}
