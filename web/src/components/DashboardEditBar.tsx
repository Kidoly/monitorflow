"use client";

import Link from "next/link";
import { type FormEvent, type ReactNode, type Ref, type RefObject, useEffect, useId, useRef, useState } from "react";

import type { Dashboard, DashboardSpec, Sharing, TimeRangeLabel } from "@/lib/api";
import { MAX_NAME, RANGES, rangeLabel } from "@/lib/dashboards";
import { t } from "@/i18n";
import { Button, fieldClass } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { Tag } from "@/components/ui/Pill";
import { RowMenu, type RowMenuItem } from "@/components/ui/RowMenu";
import { SegmentedControl } from "@/components/ui/SegmentedControl";

import styles from "./DashboardEditBar.module.css";

/*
 * The top of a dashboard's editor (ADR-0215): the bar held at the top of the
 * window with the name, the unsaved marker, Cancel, Save and the ⋯ menu, the
 * one period control, and what keeps unsaved changes from being lost.
 */

/** The `id` of PanelForm's `<form>`, which "Add the open panel" submits. */
export const PANEL_FORM_ID = "dashboard-panel-form";

/** What Save sends, the draft's and the saved dashboard's alike. */
interface Saveable {
  name: string;
  shared_with: Sharing;
  spec: DashboardSpec;
}

/** JSON with every object's keys sorted, so equal values compare equal whatever order they were written in. */
function canonical(value: unknown): string {
  return JSON.stringify(value, (_key, v: unknown) =>
    v !== null && typeof v === "object" && !Array.isArray(v)
      ? Object.fromEntries(Object.entries(v).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)))
      : v,
  );
}

/** The sharing without its display name, which the saved one carries and a choice in the list does not. */
const sharingKey = (s: Sharing) => (s.kind === "personal" ? "personal" : `${s.kind}:${s.id}`);

/**
 * Whether Save would change something: `draft` differs from `saved`. For a
 * new dashboard `saved` is the empty draft, so anything set counts.
 */
export function unsaved(draft: Saveable, saved: Saveable): boolean {
  return (
    draft.name !== saved.name ||
    sharingKey(draft.shared_with) !== sharingKey(saved.shared_with) ||
    canonical(draft.spec) !== canonical(saved.spec)
  );
}

/**
 * While `dirty`, closing the tab, reloading or typing another address asks
 * first, with the browser's own question. Links inside the app do not fire
 * it: the App Router cannot hold them (ADR-0215).
 */
export function useLeavePrompt(dirty: boolean) {
  useEffect(() => {
    if (!dirty) return;
    const ask = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      // Browsers before 2023 ask only when it is set.
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", ask);
    return () => window.removeEventListener("beforeunload", ask);
  }, [dirty]);
}

/*
 * A dashboard just created is handed to the page that opens next, at its own
 * address: it shows at once, with the "Dashboard saved" toast, instead of
 * loading again. Module state, since the app navigates without reloading.
 */
let created: Dashboard | null = null;

/** Keeps `dashboard`, just created, for its page. */
export function rememberCreated(dashboard: Dashboard) {
  created = dashboard;
}

/** The dashboard `id` when it was just created here. Reading does not forget it, so rendering twice gives the same. */
export function createdNow(id: string | null): Dashboard | null {
  return id !== null && created?.id === id ? created : null;
}

/** Forgets the dashboard just created, once its page has it. */
export function forgetCreated() {
  created = null;
}

/**
 * Gives the page the bar's height while it is held at the top: as
 * `--dashboard-bar-h` for what sticks under it, and as the window's scroll
 * padding, so what scrolls into view, by script or by Tab, is not hidden
 * under it.
 */
function useBarHeight(ref: RefObject<HTMLElement | null>) {
  useEffect(() => {
    const bar = ref.current;
    if (!bar || typeof ResizeObserver === "undefined") return;
    const root = document.documentElement;
    const clear = () => {
      root.style.removeProperty("--dashboard-bar-h");
      root.style.removeProperty("scroll-padding-top");
    };
    const measure = () => {
      // On a phone the bar scrolls away with the page.
      if (getComputedStyle(bar).position !== "sticky") return clear();
      root.style.setProperty("--dashboard-bar-h", `${bar.offsetHeight}px`);
      root.style.scrollPaddingTop = `calc(var(--demo-banner-h, 0px) + ${bar.offsetHeight + 12}px)`;
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(bar);
    return () => {
      observer.disconnect();
      clear();
    };
  }, [ref]);
}

/** Submits the open panel form, as its own Add or Done button would; a refused panel stays open, its error brought into view. */
function submitOpenPanel() {
  const form = document.getElementById(PANEL_FORM_ID);
  if (!(form instanceof HTMLFormElement)) return;
  form.requestSubmit();
  window.requestAnimationFrame(() => {
    const open = document.getElementById(PANEL_FORM_ID);
    (open?.querySelector('[role="alert"]') ?? open)?.scrollIntoView?.({ block: "nearest" });
  });
}

/** The ⋯ menu of a dashboard's page, as tall as the buttons beside it. */
export function MoreMenu({ items, disabled, ref }: { items: RowMenuItem[]; disabled?: boolean; ref?: Ref<HTMLSpanElement> }) {
  return (
    <span ref={ref} className={styles.more}>
      <RowMenu label={t("dashboards.view.more")} items={items} disabled={disabled} />
    </span>
  );
}

/** The star after the dashboard's default range, in both the view's buttons and the editor's choice. */
export function DefaultMark() {
  return (
    <span className={styles.star} aria-hidden="true">
      {" "}
      ★
    </span>
  );
}

/**
 * The editor's one period control: the range chosen is the one the panels
 * show while editing, and the one saved as the dashboard's default.
 */
export function PeriodChoice({ value, onChange }: { value: TimeRangeLabel; onChange: (range: TimeRangeLabel) => void }) {
  const id = useId();
  return (
    <div className={styles.field}>
      <span id={id} className={styles.label}>
        {t("dashboards.view.period")}
      </span>
      <SegmentedControl
        labelledBy={id}
        value={value}
        onChange={onChange}
        options={RANGES.map((r) => ({
          value: r,
          label: (
            <>
              {rangeLabel(r)}
              {r === value && <DefaultMark />}
            </>
          ),
        }))}
      />
    </div>
  );
}

/** The fields under the bar: who it is shared with and the period. */
export function EditSettings({ children }: { children: ReactNode }) {
  return <div className={styles.settings}>{children}</div>;
}

/**
 * The bar of a dashboard being edited, held at the top of the window: back
 * to the list, the name, "Unsaved changes" while Save would change
 * something, Cancel, Save and the ⋯ menu. While a panel form is open, Save
 * waits and says why, with the two ways out. Leaving by the back link or
 * Cancel with unsaved changes asks first, in the bar. `children` is a
 * confirmation chosen from the menu, shown in the bar so it is in view.
 */
export function DashboardEditBar({
  heading,
  backHref,
  name,
  onName,
  dirty,
  busy,
  panelOpen,
  onSave,
  onCancel,
  onLeave,
  onDropPanel,
  menu,
  menuRef,
  error,
  children,
}: {
  /** The page's h1, for assistive technology: the name field is the visible title. */
  heading: string;
  backHref: string;
  name: string;
  onName: (name: string) => void;
  dirty: boolean;
  busy: boolean;
  /** The panel form open: a new panel, one being changed, or none. */
  panelOpen: "new" | "edit" | null;
  onSave: (event: FormEvent) => void;
  /** Ends editing; for a new dashboard, leaves for the list. */
  onCancel: () => void;
  /** Follows the back link once leaving was confirmed. */
  onLeave: () => void;
  onDropPanel: () => void;
  menu: RowMenuItem[];
  menuRef?: Ref<HTMLSpanElement>;
  /** Why the last save failed. */
  error?: ReactNode;
  children?: ReactNode;
}) {
  const [leaving, setLeaving] = useState<"back" | "cancel" | null>(null);
  // The link or button that asked, for focus to go back to it.
  const asker = useRef<HTMLElement | null>(null);
  const bar = useRef<HTMLDivElement>(null);
  const nameId = useId();
  const hintId = useId();
  const reasonId = useId();
  useBarHeight(bar);

  return (
    <div ref={bar} className={styles.bar}>
      <h1 className="visually-hidden">{heading}</h1>
      <form className={styles.row} onSubmit={onSave} aria-label={t("dashboards.view.form")}>
        <Link
          href={backHref}
          className={styles.back}
          onClick={(event) => {
            if (!dirty) return;
            event.preventDefault();
            asker.current = event.currentTarget;
            setLeaving("back");
          }}
        >
          ← {t("dashboards.list.title")}
        </Link>
        <div className={styles.name}>
          <div className={styles.nameLine}>
            <label htmlFor={nameId} className="visually-hidden">
              {t("dashboards.view.name")}
            </label>
            <input
              id={nameId}
              className={cx(fieldClass, styles.nameField)}
              required
              maxLength={MAX_NAME}
              value={name}
              aria-describedby={name ? undefined : hintId}
              onChange={(e) => onName(e.target.value)}
            />
            <span role="status" className={styles.marker}>
              {dirty && <Tag>{t("dashboards.view.unsaved")}</Tag>}
            </span>
          </div>
          {!name && (
            <p id={hintId} className={styles.hint}>
              {t("dashboards.view.nameHint")}
            </p>
          )}
        </div>
        <div className={styles.actions}>
          <Button
            onClick={(event) => {
              if (!dirty) return onCancel();
              asker.current = event.currentTarget;
              setLeaving("cancel");
            }}
            disabled={busy}
          >
            {t("dashboards.view.cancel")}
          </Button>
          <Button type="submit" variant="k" disabled={busy || panelOpen !== null} aria-describedby={panelOpen ? reasonId : undefined}>
            {busy ? t("dashboards.view.saving") : t("dashboards.view.save")}
          </Button>
          {menu.length > 0 && <MoreMenu ref={menuRef} items={menu} disabled={busy} />}
        </div>
      </form>
      {panelOpen && (
        <div className={styles.blocked}>
          <p id={reasonId} className={styles.reason}>
            {t("dashboards.view.panelOpen")}
          </p>
          <Button size="small" onClick={submitOpenPanel}>
            {panelOpen === "new" ? t("dashboards.view.addOpen") : t("dashboards.view.applyOpen")}
          </Button>
          <Button size="small" variant="ghost" onClick={onDropPanel}>
            {panelOpen === "new" ? t("dashboards.view.dropOpen") : t("dashboards.view.dropOpenChanges")}
          </Button>
        </div>
      )}
      {leaving && (
        <InlineConfirm
          trigger=""
          title={t("dashboards.view.discardTitle")}
          consequence={t("dashboards.view.discardText")}
          confirmLabel={leaving === "back" ? t("dashboards.view.leave") : t("dashboards.view.discard")}
          onConfirm={leaving === "back" ? onLeave : onCancel}
          onClose={() => {
            setLeaving(null);
            asker.current?.focus();
          }}
        />
      )}
      {children}
      {error}
    </div>
  );
}
