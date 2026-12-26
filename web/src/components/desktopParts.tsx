"use client";

import { t } from "@/i18n";
import { type RemoteTerminalAccess } from "@/lib/api";
import { WINDOWS_ALLOW_DESKTOP } from "@/lib/install";
import { type DesktopRefusal, describeEnd } from "@/lib/remote";
import { Banner } from "@/components/ui/PageState";

import { CopySnippet } from "./adminParts";
import type { DesktopState, FilesEvent } from "./RemoteDesktop";
import styles from "./ServerPage.module.css";

/**
 * What the server page's Remote desktop tab and the desktop's own page share (ADR-0193): why no
 * desktop opens, what a session does, and the lines shown while one runs.
 */

/** What a desktop session does on this server: idle time, recording, clipboard and files. */
export function desktopNotes(access: RemoteTerminalAccess): string {
  return [
    t("remote.desktop.intro", { minutes: access.idle_timeout_minutes }),
    access.recorded && t("remote.terminal.recordedNote"),
    t(access.desktop_clipboard ? "remote.desktop.clipboardOn" : "remote.desktop.clipboardOff"),
    access.desktop_files && t("remote.desktop.filesOn"),
  ]
    .filter(Boolean)
    .join(" ");
}

/** Where a live desktop stands, for its status line. */
export function statusLine(state: DesktopState | null): string {
  switch (state?.step) {
    case undefined:
    case "starting":
      return t("remote.desktop.starting");
    case "connecting":
      return t("remote.desktop.connecting");
    case "open":
      return t("remote.desktop.open");
    case "closed":
      return t("remote.desktop.closed", { reason: describeEnd(state.reason) });
  }
}

/** What last happened to files, where the session copies them. */
export function filesLine(event: FilesEvent): string {
  switch (event.kind) {
    case "offered":
      return t("remote.desktop.filesOffered", { names: event.names.join(", ") });
    case "sent":
      return t("remote.desktop.filesSent");
    case "received":
      return t("remote.desktop.filesReceived", { count: event.count });
    case "error":
      return t("remote.desktop.filesError", { message: event.message });
  }
}

/** Why no desktop opens on the server, with the lines that allow it for its administrators. */
export function DesktopRefused({ refusal, admin }: { refusal: DesktopRefusal; admin: boolean }) {
  switch (refusal) {
    case "forbidden":
      return <Banner tone="info">{t("remote.desktop.forbidden")}</Banner>;
    case "removed":
      return <Banner tone="info">{t("remote.desktop.removed")}</Banner>;
    case "notYet":
      return <Banner tone="info">{t("remote.desktop.notYet")}</Banner>;
    case "unsupported":
      return <Banner tone="info">{t("remote.desktop.unsupported")}</Banner>;
    case "notAllowed":
      return (
        <div className={styles.tab}>
          <Banner tone="info">{admin ? t("remote.desktop.notAllowedAdmin") : t("remote.desktop.notAllowed")}</Banner>
          {admin && (
            <CopySnippet text={WINDOWS_ALLOW_DESKTOP} copyName={t("remote.copy")} label={t("remote.desktop.allowLine")} />
          )}
        </div>
      );
  }
}
