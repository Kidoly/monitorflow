"use client";

import Link from "next/link";
import { useId } from "react";

import { t } from "@/i18n";
import type { ScriptRun } from "@/lib/api";
import { tierDot, tierName, tierTag } from "@/lib/remediation";
import { scriptRunHref } from "@/lib/routes";
import { runProgress } from "@/lib/scripts";
import { serverReason } from "@/lib/serverReasons";
import { ButtonLink } from "@/components/ui/Button";
import { formatAgo, formatDay, formatExact } from "@/components/ui/time";

import styles from "./Remediation.module.css";
import { Dot, Tag } from "./RemediationUi";
import { requester } from "./ScriptLibrary";
import { Decision } from "./ScriptRunPage";

/**
 * Script runs waiting for a decision (ADR-0189), under the AI's commands
 * on the approval queue, one card each like them: runs asked by someone
 * who may not approve their tier, and runs of automation rules the risk
 * rules keep for a person. Nothing while there is none.
 */
export function ScriptApprovals({ runs, now, onDone }: { runs: ScriptRun[]; now: Date; onDone: () => void }) {
  const titleId = useId();
  if (runs.length === 0) return null;
  return (
    <section className={styles.group} aria-labelledby={titleId}>
      <h2 id={titleId} className={styles.groupTitle}>
        {t("scripts.approvals.title")} <span className={styles.count}>{runs.length}</span>
      </h2>
      <p className={styles.muted}>{t("scripts.approvals.note")}</p>
      <ul className={styles.cards} aria-label={t("scripts.approvals.title")}>
        {runs.map((r) => {
          const name = t("scripts.runs.of", { name: r.script_name, version: r.version });
          return (
            <li key={r.id}>
              <article className={styles.card} aria-label={name}>
                <div className={styles.cardHead}>
                  <Dot tone={tierDot(r.tier)} />
                  <strong className={styles.cardTitle}>
                    <Link href={scriptRunHref(r.id)} className={styles.quietLink}>
                      {name}
                    </Link>
                  </strong>
                  <span className={styles.muted}>
                    · {requester(r)} · {runProgress(r)} ·{" "}
                    <time dateTime={r.created_at} title={formatExact(new Date(r.created_at))}>
                      {formatAgo(new Date(r.created_at), now)}
                    </time>
                  </span>
                  <span className={styles.spacer} />
                  <Tag tone={tierTag(r.tier)}>{tierName(r.tier)}</Tag>
                </div>
                {r.reason && <p className={styles.muted}>{serverReason(r.reason)}</p>}
                <div className={styles.actions}>
                  <Decision run={r} onDone={onDone} compact />
                  <span className={styles.spacer} />
                  {r.expires_at && (
                    <time dateTime={r.expires_at} title={formatExact(new Date(r.expires_at))} className={styles.muted}>
                      {t("scripts.approvals.expiresAt", { at: formatDay(new Date(r.expires_at), now) })}
                    </time>
                  )}
                  <ButtonLink href={scriptRunHref(r.id)}>{t("scripts.approvals.viewRun")}</ButtonLink>
                </div>
              </article>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
