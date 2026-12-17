"use client";

import { type KeyboardEvent, useRef, useState } from "react";

import { t } from "@/i18n";
import { MAX_PORTS, PORT_PRESETS, type PortPreset, parsePorts, presetOf, serviceName } from "@/lib/discovery";
import { SegmentedControl } from "@/components/ui/SegmentedControl";

import o from "./Onboarding.module.css";
import styles from "./ScanPorts.module.css";

const PRESETS = [...(Object.keys(PORT_PRESETS) as PortPreset[]), "custom"] as const;

/** `ports` with those typed in `text` added, or why they cannot be. */
export function addPorts(ports: readonly number[], text: string): { ports: number[] } | { problem: string } {
  const typed = parsePorts(text);
  if (typed === null) return { problem: t("discovery.ports.invalid") };
  const next = [...new Set([...ports, ...typed])].sort((a, b) => a - b);
  if (next.length > MAX_PORTS) return { problem: t("discovery.ports.tooMany", { max: MAX_PORTS }) };
  return { ports: next };
}

/**
 * The TCP ports a scan tries: a preset to start from, then one tag per port
 * with its usual service and a button to remove it, and a field to add
 * more. What is typed there is added on Enter, a comma or leaving it; the
 * form adds it too when sent.
 */
export function ScanPorts({
  ports,
  onChange,
  draft,
  onDraft,
}: {
  ports: number[];
  onChange: (ports: number[]) => void;
  draft: string;
  onDraft: (text: string) => void;
}) {
  const input = useRef<HTMLInputElement>(null);
  const [custom, setCustom] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const preset = custom ? "custom" : (presetOf(ports) ?? "custom");

  function commit() {
    if (draft.trim() === "") return;
    const result = addPorts(ports, draft);
    if ("problem" in result) {
      setProblem(result.problem);
      return;
    }
    setProblem(null);
    onChange(result.ports);
    onDraft("");
  }

  function onKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (event.key === "Enter" || event.key === ",") {
      event.preventDefault();
      commit();
    } else if (event.key === "Backspace" && draft === "" && ports.length > 0) {
      onChange(ports.slice(0, -1));
    }
  }

  return (
    <div className={o.field}>
      <span id="scan-ports" className={o.label}>
        {t("discovery.form.ports")}
      </span>
      <SegmentedControl
        className={o.pillGroup}
        label={t("discovery.ports.presets")}
        value={preset}
        onChange={(value) => {
          setCustom(value === "custom");
          setProblem(null);
          if (value !== "custom") onChange([...PORT_PRESETS[value]]);
          else input.current?.focus();
        }}
        options={PRESETS.map((value) => ({ value, label: t(`discovery.ports.preset.${value}`) }))}
      />
      {/* A click on the box's free space goes to the field, as in one input. */}
      <div
        className={styles.box}
        role="group"
        aria-labelledby="scan-ports"
        onClick={(e) => {
          if (e.target === e.currentTarget) input.current?.focus();
        }}
      >
        {ports.map((port) => (
          <span key={port} className={styles.tag}>
            <span className={styles.number}>{port}</span>
            {serviceName(port) && <span className={styles.service}>{serviceName(port)}</span>}
            <button
              type="button"
              className={styles.remove}
              aria-label={t("discovery.ports.remove", { port: String(port) })}
              onClick={() => onChange(ports.filter((other) => other !== port))}
            >
              ×
            </button>
          </span>
        ))}
        <input
          ref={input}
          className={styles.input}
          value={draft}
          inputMode="numeric"
          spellCheck={false}
          placeholder={t("discovery.ports.addPlaceholder")}
          aria-label={t("discovery.ports.add")}
          aria-invalid={problem ? true : undefined}
          onChange={(e) => {
            setProblem(null);
            onDraft(e.target.value);
          }}
          onKeyDown={onKeyDown}
          onBlur={commit}
        />
      </div>
      {problem ? (
        <span role="alert" className={o.error}>
          {problem}
        </span>
      ) : (
        <span className={o.hint}>{t("discovery.form.portsHint", { max: MAX_PORTS })}</span>
      )}
    </div>
  );
}
