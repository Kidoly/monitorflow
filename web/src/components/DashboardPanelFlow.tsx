"use client";

import { type ReactNode, useEffect, useRef, useState } from "react";

import { t } from "@/i18n";
import type { Panel } from "@/lib/api";
import { widthLabel } from "@/lib/dashboards";
import { Button, fieldClass } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { RowMenu } from "@/components/ui/RowMenu";

import styles from "./DashboardPanelFlow.module.css";

/*
 * How the panel area of a dashboard being edited moves the eye and the
 * focus (ADR-0216): the panel form opens where it was asked for, the page
 * then goes to the panel added or changed and says so, and removing a
 * panel goes through a menu and a confirmation.
 */

/** How long a panel just added or changed stays outlined. */
export const PLACED_MS = 2000;

/** The class of a grid cell holding a panel, marked `data-panel`: the target of the scroll after a change. */
export const cellClass = styles.cell;

/** The controls a form can start on, in the order they come. */
const FOCUSABLE = ["input:not([type='hidden'])", "select", "textarea", "button"].map((s) => `${s}:not([disabled])`).join(", ");

/** Smooth, unless the user asked for less motion. */
function behavior(): ScrollBehavior {
  return typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth";
}

function bringIntoView(element: Element, block: ScrollLogicalPosition) {
  // Missing in jsdom.
  if (typeof element.scrollIntoView === "function") element.scrollIntoView({ behavior: behavior(), block });
}

/**
 * A panel is drawn before its data, smaller: when it grows within
 * `PLACED_MS` of being placed, it is scrolled into view again, once.
 */
function followGrowth(element: Element) {
  // Missing in jsdom.
  if (typeof ResizeObserver !== "function") return;
  const height = element.getBoundingClientRect().height;
  const observer = new ResizeObserver(() => {
    if (element.getBoundingClientRect().height <= height) return;
    observer.disconnect();
    bringIntoView(element, "nearest");
  });
  observer.observe(element);
  setTimeout(() => observer.disconnect(), PLACED_MS);
}

/** The element marked `data-flow={key}`: an Add or Edit button. */
function flowTarget(key: string): HTMLElement | null {
  return [...document.querySelectorAll<HTMLElement>("[data-flow]")].find((e) => e.dataset.flow === key) ?? null;
}

/** The `data-flow` key of a panel's Edit button. */
export const editKey = (panel: Pick<Panel, "id">) => `edit:${panel.id}`;
/** The `data-flow` key of the Add a panel buttons (one shows at a time). */
export const ADD_KEY = "add";

/**
 * Where the panel form opens: in place of the button or panel that asked
 * for it. On open it scrolls into view and focuses its first control, which
 * is whatever the form puts first (a select today, a search field later).
 * `wide` makes it take a whole row of the panel grid.
 */
export function PanelFormSlot({ wide, children }: { wide?: boolean; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const slot = ref.current;
    if (!slot) return;
    bringIntoView(slot, "start");
    slot.querySelector<HTMLElement>(FOCUSABLE)?.focus({ preventScroll: true });
  }, []);
  return (
    <div ref={ref} className={cx(styles.slot, wide && styles.grid)}>
      {children}
    </div>
  );
}

type Verb = "added" | "changed";

/**
 * The state of the panel area while editing: what opened the form, the
 * panel just placed (outlined for `PLACED_MS`, with a note until the next
 * change) and the sentence the polite status says. `active` is false once
 * the editor closes, which forgets it all.
 */
export function usePanelFlow(active: boolean) {
  const [placed, setPlaced] = useState<{ id: string; verb: Verb; outlined: boolean } | null>(null);
  const [said, setSaid] = useState("");
  const opener = useRef(ADD_KEY);
  // What to focus after the next render: the panel's own button once it is drawn.
  const pending = useRef<{ key: string; scroll: boolean } | null>(null);

  useEffect(() => {
    const next = pending.current;
    if (!next) return;
    pending.current = null;
    const target = flowTarget(next.key);
    if (!target) return;
    if (next.scroll) {
      const cell = target.closest("[data-panel]") ?? target;
      bringIntoView(cell, "start");
      followGrowth(cell);
    }
    // Not while the page scrolls smoothly to the panel: the jump would cut it short.
    target.focus({ preventScroll: next.scroll });
  });

  const outlined = placed?.outlined === true;
  useEffect(() => {
    if (!outlined) return;
    const timer = setTimeout(() => setPlaced((p) => p && { ...p, outlined: false }), PLACED_MS);
    return () => clearTimeout(timer);
  }, [outlined, placed?.id]);

  // The editor closed (saved or cancelled): a panel edited later starts afresh.
  const [wasActive, setWasActive] = useState(active);
  if (wasActive !== active) {
    setWasActive(active);
    if (!active) {
      setPlaced(null);
      setSaid("");
    }
  }

  return {
    /** The panel just added or changed, and whether it is still outlined. */
    placed,
    /** The polite status's sentence. */
    said,
    /** The form opens from the button `key` (`ADD_KEY` or `editKey(panel)`). */
    open(key: string) {
      opener.current = key;
      setPlaced(null);
      setSaid("");
    },
    /** The form closed without a change: back to what opened it. */
    cancel() {
      pending.current = { key: opener.current, scroll: false };
    },
    /** `panel` was added or changed: go to it, outline it and say so. */
    done(panel: Panel, verb: Verb) {
      pending.current = { key: editKey(panel), scroll: true };
      setPlaced({ id: panel.id, verb, outlined: true });
      setSaid(t(verb === "added" ? "dashboards.view.added" : "dashboards.view.changed", { title: panel.title }));
    },
    /** The panels changed otherwise (moved, resized, about to be removed): the note goes. */
    arranged() {
      setPlaced(null);
      setSaid("");
    },
    /** `panel` was removed: say so and focus `next`'s Edit button, else Add a panel. */
    removed(panel: Panel, next: Panel | undefined) {
      pending.current = { key: next ? editKey(next) : ADD_KEY, scroll: false };
      setPlaced(null);
      setSaid(t("dashboards.view.removed", { title: panel.title }));
    },
  };
}

/** The polite status of the panel area, always in the page so that screen readers hear each change. */
export function PanelStatus({ said }: { said: string }) {
  return (
    <p role="status" className="visually-hidden">
      {said}
    </p>
  );
}

/** "Added, remember to save" on the panel's top border; the status says it in full. */
export function PlacedNote({ verb }: { verb: Verb }) {
  return (
    <span className={styles.note} aria-hidden="true">
      {t(verb === "added" ? "dashboards.view.addedNote" : "dashboards.view.changedNote")}
    </span>
  );
}

/**
 * The toolbar under a panel being edited: Edit, Earlier, Later, the width
 * and a ⋯ menu holding Remove, which asks first. `disabled` while a panel
 * form is open, so the panels stay where the form expects them.
 */
export function PanelTools({
  panel,
  first,
  last,
  disabled,
  canEdit,
  onEdit,
  onMove,
  onWidth,
  onRemove,
}: {
  panel: Panel;
  first: boolean;
  last: boolean;
  disabled: boolean;
  /** False until the servers the form lists are loaded. */
  canEdit: boolean;
  onEdit: () => void;
  onMove: (delta: -1 | 1) => void;
  onWidth: (width: Panel["width"]) => void;
  onRemove: () => void;
}) {
  const [confirming, setConfirming] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const removed = useRef(false);
  const title = panel.title;
  return (
    <>
      <div ref={ref} className={styles.tools} role="group" aria-label={t("dashboards.view.arrange", { title })}>
        <Button
          size="small"
          data-flow={editKey(panel)}
          onClick={onEdit}
          disabled={disabled || !canEdit}
          aria-label={t("dashboards.view.editPanel", { title })}
        >
          {t("dashboards.view.edit")}
        </Button>
        <Button size="small" onClick={() => onMove(-1)} disabled={disabled || first} aria-label={t("dashboards.view.moveEarlier", { title })}>
          {t("dashboards.view.earlier")}
        </Button>
        <Button size="small" onClick={() => onMove(1)} disabled={disabled || last} aria-label={t("dashboards.view.moveLater", { title })}>
          {t("dashboards.view.later")}
        </Button>
        <span className={styles.end}>
          <select
            className={fieldClass}
            aria-label={t("dashboards.view.widthOf", { title })}
            value={panel.width}
            disabled={disabled}
            onChange={(e) => onWidth(Number(e.target.value) as Panel["width"])}
          >
            {([1, 2, 3] as const).map((w) => (
              <option key={w} value={w}>
                {widthLabel(w)}
              </option>
            ))}
          </select>
          <RowMenu
            label={t("dashboards.view.panelMenu", { title })}
            disabled={disabled}
            items={[{ label: t("dashboards.view.remove"), danger: true, onSelect: () => setConfirming(true) }]}
          />
        </span>
      </div>
      {confirming && (
        <InlineConfirm
          trigger={t("dashboards.view.remove")}
          title={t("dashboards.view.removePanel", { title })}
          consequence={t("dashboards.view.removeText")}
          confirmLabel={t("dashboards.view.removeConfirm")}
          onConfirm={() => {
            removed.current = true;
            onRemove();
          }}
          onClose={() => {
            setConfirming(false);
            // Cancelled: back to the menu's button. Removed: the page focuses a neighbour.
            if (!removed.current) ref.current?.querySelector<HTMLElement>("[aria-haspopup='menu']")?.focus();
          }}
        />
      )}
    </>
  );
}
