"use client";

import { useState } from "react";

import type { Panel, PanelKind } from "@/lib/api";
import { suggestedTitle } from "@/lib/dashboards";
import { kindChangeNote, kindChoices, switchKind } from "@/lib/dashboardKinds";
import { rich, t } from "@/i18n";

import admin from "./AdminPages.module.css";
import styles from "./KindChoice.module.css";
import { KindTiles } from "./KindTiles";

/** What the note was written for: once the panel differs, it is out of date and hidden. */
const noteKey = (p: Panel) => JSON.stringify([p.kind, p.metric, p.combine, p.order, p.title]);

/**
 * How to draw a panel, in its form (ADR-0218): the kinds suited to its
 * data, the heading saying why, and a note of what else changed when a
 * tile is chosen (servers combining, order, dropped settings, title), as
 * `withKind` changes them. `onChange` gets the panel as `switchKind` gives
 * it; the form sets the title unless it was typed.
 */
export function KindChoice({ panel, titleTyped, onChange }: { panel: Panel; titleTyped: boolean; onChange: (next: Panel) => void }) {
  const { kinds, unsuited, data } = kindChoices(panel);
  const [note, setNote] = useState<{ key: string; text: string } | null>(null);

  function choose(kind: PanelKind) {
    const next = switchKind(panel, kind);
    const shown = titleTyped ? next : { ...next, title: suggestedTitle(next) };
    const text = kindChangeNote(panel, shown);
    setNote(text ? { key: noteKey(shown), text } : null);
    onChange(next);
  }

  const heading = t("dashboards.form.drawAs");
  return (
    <fieldset className={admin.fieldset}>
      <legend className={admin.legend}>
        {data
          ? rich("dashboards.form.drawAsWhy", { heading, why: <span className={admin.fieldNote}>{t(`dashboards.form.suited.${data}`)}</span> })
          : heading}
      </legend>
      <KindTiles label={heading} kinds={kinds} unsuited={unsuited} value={panel.kind} onChange={choose} />
      {/* Always there, so screen readers announce what is written into it. */}
      <p className={styles.note} role="status">
        {note && note.key === noteKey(panel) ? note.text : ""}
      </p>
    </fieldset>
  );
}
