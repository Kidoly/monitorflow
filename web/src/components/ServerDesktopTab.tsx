"use client";

import dynamic from "next/dynamic";
import { useState } from "react";

import { t } from "@/i18n";
import { type ServerDetail } from "@/lib/api";
import { administersSite, useMe } from "@/lib/me";
import { desktopRefusal } from "@/lib/remote";
import { desktopHref } from "@/lib/routes";
import { ButtonLink } from "@/components/ui/Button";

import { DesktopRefused, desktopNotes } from "./desktopParts";
import type { DesktopState } from "./RemoteDesktop";
import terminalStyles from "./RemoteTerminal.module.css";
import styles from "./ServerPage.module.css";
import { RemoteSessionsTable, useRemoteSession } from "./ServerTerminalTab";

const DesktopRecordingView = dynamic(() => import("./DesktopRecording").then((m) => m.DesktopRecordingView), {
  ssr: false,
});

/**
 * The Remote desktop tab of a Windows server (ADR-0190): what a desktop session does, a button that
 * opens the live desktop in a browser tab of its own (ADR-0193), and the server's past desktop
 * sessions with the replay of recorded ones (ADR-0192). The list reloads when the person comes back
 * to this tab.
 */
export function ServerDesktopTab({ server }: { server: ServerDetail }) {
  const me = useMe();
  const access = server.remote_terminal;
  const admin = administersSite(me, server.customer_id, server.site_id);
  const [replay, setReplay] = useState<string | null>(null);
  const { sessions, closeSession } = useRemoteSession<DesktopState>(server);

  if (!access) return null;
  const refusal = desktopRefusal(server);
  // Who may only review sessions sees them; a removed server says so above the tabs.
  const explain = refusal !== null && refusal !== "forbidden" && refusal !== "removed";

  return (
    <div className={styles.tab}>
      {explain && <DesktopRefused refusal={refusal} admin={admin} />}
      {refusal === null && (
        <div className={terminalStyles.bar}>
          <span className={terminalStyles.status}>
            {desktopNotes(access)} {t("remote.desktop.newTab")}
          </span>
          <ButtonLink variant="k" size="small" href={desktopHref(server.id)} target="_blank" rel="noopener">
            {t("remote.desktop.openButton")}
          </ButtonLink>
        </div>
      )}
      {replay && <DesktopRecordingView sessionId={replay} onClose={() => setReplay(null)} />}
      {access.can_review && (
        <RemoteSessionsTable
          kind="desktop"
          sessions={sessions}
          admin={admin}
          username={me?.username}
          onClose={closeSession}
          onReplay={setReplay}
        />
      )}
    </div>
  );
}
