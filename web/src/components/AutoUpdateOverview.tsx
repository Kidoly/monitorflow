"use client";

import { t } from "@/i18n";
import type { AutoUpdateSettings } from "@/lib/api";

import styles from "./AutoUpdate.module.css";
import { Button } from "./ui/Button";
import { Label } from "./ui/StatusLabel";
import type { Tone } from "./ui/tone";

/** "Automatic: on" and the button that pauses or resumes every rollout, for the title line. */
export function AutomaticState({
  settings,
  busy,
  onPause,
}: {
  settings: AutoUpdateSettings;
  busy: boolean;
  onPause: (paused: boolean) => void;
}) {
  const [word, tone]: [string, Tone] = settings.paused
    ? [t("autoUpdate.state.paused"), "warn"]
    : settings.enabled
      ? [t("autoUpdate.state.on"), "ok"]
      : [t("autoUpdate.state.off"), "neutral"];
  return (
    <span className={styles.state}>
      <Label tone={tone}>{word}</Label>
      <Button size="small" disabled={busy} onClick={() => onPause(!settings.paused)}>
        {settings.paused ? t("autoUpdate.resumeShort") : t("autoUpdate.pause")}
      </Button>
    </span>
  );
}
