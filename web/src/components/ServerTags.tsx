"use client";

import { type FormEvent, useEffect, useState } from "react";

import { Button } from "@/components/ui/Button";
import { FormActions, FormCard } from "@/components/ui/Form";
import { SkeletonLines } from "@/components/ui/PageState";
import { Pill, Pills } from "@/components/ui/Pill";
import { t } from "@/i18n";
import { type Server, type ServerTag, type Tag, api, describeError, isAbortError } from "@/lib/api";

import admin from "./AdminPages.module.css";
import { TagBadge, TagDot } from "./TagBadge";
import styles from "./ServerTags.module.css";

/** A server's tags on the line under its name, each saying on hover how it came. */
export function ServerTagBadges({ tags }: { tags: ServerTag[] }) {
  if (tags.length === 0) return null;
  return (
    <ul className={styles.list} aria-label={t("tags.server.label")}>
      {tags.map((g) => (
        <li key={g.id} title={g.by_rule ? t("tags.server.byRule") : t("tags.server.byHand")}>
          <TagBadge name={g.name} color={g.color} />
        </li>
      ))}
    </ul>
  );
}

/** What the editor sends: the tags chosen by hand, in the order of `tags`. */
export function chosenIds(tags: Tag[], chosen: ReadonlySet<string>): string[] {
  return tags.filter((g) => chosen.has(g.id)).map((g) => g.id);
}

/**
 * The tags a person puts on a server, under its header: the global ones
 * and its customer's, each a toggle. A tag its rules put stays chosen and
 * dimmed, as taking it off by hand would not remove it.
 */
export function EditServerTags({ server, onClose, onSaved }: { server: Server; onClose: () => void; onSaved: () => void }) {
  const [tags, setTags] = useState<Tag[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [chosen, setChosen] = useState(() => new Set((server.tags ?? []).filter((g) => g.by_hand).map((g) => g.id)));
  const byRule = new Set((server.tags ?? []).filter((g) => g.by_rule).map((g) => g.id));
  useEffect(() => {
    const controller = new AbortController();
    api.tags(controller.signal, server.customer_id).then(
      (list) => setTags(list.tags),
      (e: unknown) => !isAbortError(e) && setError(describeError(e)),
    );
    return () => controller.abort();
  }, [server.customer_id]);
  const toggle = (id: string) =>
    setChosen((current) => {
      const next = new Set(current);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!tags) return;
    setBusy(true);
    setError(null);
    try {
      await api.setServerTags(server.id, chosenIds(tags, chosen));
      onSaved();
    } catch (e) {
      setError(describeError(e));
      setBusy(false);
    }
  };
  return (
    <FormCard title={t("tags.server.title", { name: server.hostname })} description={t("tags.server.intro")} onSubmit={submit} noValidate>
      {tags === null ? (
        !error && <SkeletonLines lines={1} />
      ) : tags.length === 0 ? (
        <p className={styles.note}>{t("tags.server.none")}</p>
      ) : (
        <Pills label={t("tags.server.label")}>
          {tags.map((g) => {
            const ruled = byRule.has(g.id) && !chosen.has(g.id);
            return (
              <Pill
                key={g.id}
                pressed={ruled || chosen.has(g.id)}
                disabled={ruled}
                title={ruled ? t("tags.server.byRule") : undefined}
                onClick={() => toggle(g.id)}
              >
                <TagDot color={g.color} />
                {g.name}
              </Pill>
            );
          })}
        </Pills>
      )}
      {byRule.size > 0 && <p className={styles.note}>{t("tags.server.ruledNote")}</p>}
      {error && (
        <p className={admin.formError} role="alert">
          {error}
        </p>
      )}
      <FormActions>
        <Button type="submit" variant="k" disabled={busy || !tags}>
          {busy ? t("tags.form.saving") : t("tags.form.save")}
        </Button>
        <Button variant="ghost" onClick={onClose} disabled={busy}>
          {t("tags.form.cancel")}
        </Button>
      </FormActions>
    </FormCard>
  );
}
