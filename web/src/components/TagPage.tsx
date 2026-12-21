"use client";

import { useSearchParams } from "next/navigation";
import { useCallback, useEffect, useId, useMemo, useState } from "react";

import fleet from "@/components/fleetSettings/Fleet.module.css";
import { Breadcrumb } from "@/components/ui/Breadcrumb";
import { ButtonLink } from "@/components/ui/Button";
import { NotFound, PageHeader } from "@/components/ui/PageState";
import { t } from "@/i18n";
import { ApiError, type Me, type Site, type Tag, type TagRule, api } from "@/lib/api";
import { multiCustomer } from "@/lib/me";
import { TAGS_PATH } from "@/lib/routes";
import { usePolledData } from "@/lib/usePolledData";
import { UUID } from "@/lib/uuid";

import admin from "./AdminPages.module.css";
import { AdminLayout } from "./AdminLayout";
import { LoadState } from "./LoadState";
import { MonitoringSettings } from "./MonitoringSettings";
import { TagDot } from "./TagBadge";
import styles from "./Tags.module.css";

/** The tag page for the `id` query parameter. */
export function TagView() {
  const id = useSearchParams().get("id");
  return <AdminLayout>{(me) => <TagPage key={id} id={id} me={me} />}</AdminLayout>;
}

async function load(id: string, signal: AbortSignal): Promise<Tag | null> {
  try {
    return await api.tag(id, signal);
  } catch (e) {
    if (e instanceof ApiError && e.status === 404) return null;
    throw e;
  }
}

/** One rule in words: "System: Debian · Host name: db-*". */
export function describeTagRule(rule: TagRule, sites: Site[]): string {
  const part = (label: string, value: string) => t("tags.page.part", { label, value });
  const site = (id: string) => sites.find((s) => s.id === id)?.name ?? t("tags.page.siteGone");
  return [
    rule.system && part(t("tags.rules.system"), t(`tags.rules.system.${rule.system}` as "tags.rules.system.linux")),
    rule.version && part(t("tags.rules.version"), rule.version),
    rule.site_id && part(t("tags.rules.site"), site(rule.site_id)),
    rule.hostname && part(t("tags.rules.hostname"), rule.hostname),
    rule.software && part(t("tags.rules.software"), rule.software),
    rule.service && part(t("tags.rules.service"), rule.service),
  ]
    .filter(Boolean)
    .join(" · ");
}

/** The rules that put the tag, in words; nothing for those who do not manage it. */
function Rules({ rules }: { rules: TagRule[] }) {
  const titleId = useId();
  // Until the site names come, a rule naming a site waits rather than say it is gone.
  const [sites, setSites] = useState<Site[] | null>(null);
  const named = rules.some((r) => r.site_id);
  useEffect(() => {
    if (!named) return;
    const controller = new AbortController();
    api.sites(controller.signal).then(
      (s) => setSites(s.sites),
      () => setSites([]),
    );
    return () => controller.abort();
  }, [named]);
  return (
    <section className={admin.section} aria-labelledby={titleId}>
      <div className={admin.sectionHead}>
        <h2 id={titleId} className={admin.sectionTitle}>
          {t("tags.page.rules")}
        </h2>
      </div>
      {rules.length === 0 ? (
        <p className={admin.sectionNote}>{t("tags.page.noRules")}</p>
      ) : (
        <>
          <p className={admin.sectionNote}>{t("tags.page.rulesNote")}</p>
          {(!named || sites) && (
            <ul className={styles.ruleList}>
              {rules.map((rule, i) => (
                <li key={i}>{describeTagRule(rule, sites ?? [])}</li>
              ))}
            </ul>
          )}
        </>
      )}
    </section>
  );
}

/**
 * A tag's page (ADR-0240): who it belongs to, its rules, its servers and
 * the checks and alerts it brings, in the panel a site uses.
 */
export function TagPage({ id, me }: { id: string | null; me: Me }) {
  const valid = id !== null && UUID.test(id);
  const fetcher = useCallback((signal: AbortSignal) => load(id ?? "", signal), [id]);
  const { data: tag, error, refresh } = usePolledData(fetcher, { enabled: valid, intervalMs: 60_000 });
  // Stable across refreshes, so the panel does not reload with the tag.
  const tagId = tag?.id;
  const tagName = tag?.name;
  const target = useMemo(() => (tagId && tagName ? { kind: "tag" as const, id: tagId, name: tagName } : undefined), [tagId, tagName]);

  useEffect(() => {
    if (tag) document.title = `${tag.name} · MonitorFlow`;
  }, [tag]);

  const crumb = <Breadcrumb parents={[{ label: t("tags.title"), href: TAGS_PATH }]} />;
  if (!valid || tag === null) {
    return (
      <div className={fleet.page}>
        {crumb}
        <NotFound title={t("tags.page.notFound")} actions={<ButtonLink href={TAGS_PATH}>{t("tags.page.back")}</ButtonLink>} />
      </div>
    );
  }
  if (!tag || !target) {
    return (
      <div className={fleet.page}>
        {crumb}
        <LoadState what={t("tags.page.what")} error={error} onRetry={refresh} label={t("tags.page.loading")} />
      </div>
    );
  }
  const owner = multiCustomer(me) ? (tag.customer_name ?? t("tags.global")) : undefined;
  return (
    <div className={fleet.page}>
      {crumb}
      <PageHeader
        detail
        title={
          <span className={styles.pageTitle}>
            <TagDot color={tag.color} />
            {tag.name}
          </span>
        }
        meta={owner}
        actions={<ButtonLink href={`/?tag=${encodeURIComponent(tag.id)}`}>{t("tags.page.servers", { count: tag.server_count })}</ButtonLink>}
        sub={
          <p className={fleet.description}>
            {tag.description && `${tag.description} · `}
            {t("tags.page.priority", { priority: tag.priority })}
          </p>
        }
      />
      {tag.rules !== null && <Rules rules={tag.rules} />}
      <MonitoringSettings target={target} canEdit={tag.can_change} />
    </div>
  );
}
