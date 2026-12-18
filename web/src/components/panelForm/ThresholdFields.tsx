"use client";

import { useId } from "react";

import { t } from "@/i18n";
import type { Panel } from "@/lib/api";
import { lowIsBad } from "@/lib/dashboards";
import { metricTitle } from "@/lib/metrics";
import { type LimitCheck, type LimitField, type LimitTexts, inPercent, swapped } from "@/lib/panelThresholds";
import { cx } from "@/components/ui/cx";

import admin from "../AdminPages.module.css";
import styles from "./ThresholdFields.module.css";

/** "Mémoire disponible" as it reads inside a sentence, an acronym left as it is. */
const inSentence = (title: string) => (title.length > 1 && title[1] === title[1]!.toLowerCase() ? title[0]!.toLowerCase() + title.slice(1) : title);

/**
 * One number field with its unit inside the box and its error under it,
 * linked to the field with `aria-describedby` along with `also`, a message
 * shared with another field.
 */
function LimitInput({
  field,
  label,
  placeholder,
  percent,
  texts,
  error,
  also,
  onChange,
}: {
  field: LimitField;
  label: string;
  placeholder: string;
  percent: boolean;
  texts: LimitTexts;
  error?: string;
  also?: string;
  onChange: (texts: LimitTexts) => void;
}) {
  const id = useId();
  const unitId = `${id}-unit`;
  const errorId = `${id}-error`;
  const invalid = error !== undefined || also !== undefined;
  const describedBy = [percent && unitId, error !== undefined && errorId, also].filter(Boolean).join(" ");
  return (
    <div className={admin.field}>
      <label htmlFor={id}>{label}</label>
      <div className={cx(styles.box, invalid && styles.invalid)}>
        <input
          id={id}
          inputMode="decimal"
          autoComplete="off"
          placeholder={placeholder}
          value={texts[field]}
          onChange={(e) => onChange({ ...texts, [field]: e.target.value })}
          aria-invalid={invalid || undefined}
          aria-describedby={describedBy || undefined}
        />
        {percent && (
          <span id={unitId} className={styles.unit}>
            %
          </span>
        )}
      </div>
      {error !== undefined && (
        <span id={errorId} className={styles.error} role="alert">
          {error}
        </span>
      )}
    </div>
  );
}

/**
 * The thresholds of a panel, in the main column of its form (ADR-0214):
 * typed in percent for ratios, labelled by which side is bad, checked as
 * they are typed, with a button to swap a pair given the wrong way round.
 */
export function ThresholdFields({
  panel,
  texts,
  check,
  onChange,
}: {
  panel: Panel;
  texts: LimitTexts;
  check: LimitCheck;
  onChange: (texts: LimitTexts) => void;
}) {
  const orderId = useId();
  const percent = inPercent(panel);
  const low = lowIsBad(panel.metric ?? "");
  const labels = low
    ? { warning: t("dashboards.form.warningBelow"), critical: t("dashboards.form.criticalBelow") }
    : { warning: t("dashboards.form.warningFrom"), critical: t("dashboards.form.criticalFrom") };
  const order = check.order;
  return (
    <fieldset className={cx(admin.fieldset, styles.section)}>
      <legend className={admin.legend}>
        {t("dashboards.form.thresholds")}{" "}
        <span className={styles.direction}>
          {"· "}
          {low ? t("dashboards.form.lowIsBad", { metric: inSentence(metricTitle(panel.metric ?? "")) }) : t("dashboards.form.highIsBad")}
        </span>
      </legend>
      <div className={styles.pair}>
        {(["warning", "critical"] as const).map((level) => (
          <LimitInput
            key={level}
            field={level}
            label={labels[level]}
            placeholder={t("dashboards.form.none")}
            percent={percent}
            texts={texts}
            error={check.errors[level]}
            also={order && orderId}
            onChange={onChange}
          />
        ))}
      </div>
      {order && (
        <p className={styles.error}>
          <span id={orderId} role="alert">
            {order.message}
          </span>
          {order.kind === "inverted" && (
            <>
              {" "}
              <button type="button" className={styles.swap} onClick={() => onChange(swapped(texts))}>
                {t("dashboards.form.swap")}
              </button>
            </>
          )}
        </p>
      )}
    </fieldset>
  );
}

/**
 * The two ends of a panel's scale, in the grid of its Advanced options:
 * in percent for ratios too, the end under its start when it does not go up.
 */
export function ScaleFields({
  panel,
  texts,
  check,
  onChange,
}: {
  panel: Panel;
  texts: LimitTexts;
  check: LimitCheck;
  onChange: (texts: LimitTexts) => void;
}) {
  const percent = inPercent(panel);
  return (
    <>
      {(["min", "max"] as const).map((end) => (
        <LimitInput
          key={end}
          field={end}
          label={end === "min" ? t("dashboards.form.min") : t("dashboards.form.max")}
          placeholder={t("dashboards.form.auto")}
          percent={percent}
          texts={texts}
          error={check.errors[end] ?? (end === "max" ? check.scale : undefined)}
          onChange={onChange}
        />
      ))}
    </>
  );
}
