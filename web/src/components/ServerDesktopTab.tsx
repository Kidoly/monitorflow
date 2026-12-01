"use client";

import dynamic from "next/dynamic";
import { type FormEvent, useCallback, useRef, useState } from "react";

import { t } from "@/i18n";
import { type ServerDetail, api } from "@/lib/api";
import { WINDOWS_ALLOW_DESKTOP } from "@/lib/install";
import { administersSite, useMe } from "@/lib/me";
import { desktopAcceptance } from "@/lib/remote";
import { usePolledData } from "@/lib/usePolledData";
import { Button, fieldClass } from "@/components/ui/Button";
import { Banner } from "@/components/ui/PageState";
import { CopyButton } from "@/components/ui/SecretField";

import adminStyles from "./AdminPages.module.css";
import type { DesktopControls, DesktopCredentials, DesktopState, FilesEvent } from "./RemoteDesktop";
import desktopStyles from "./RemoteDesktop.module.css";
import terminalStyles from "./RemoteTerminal.module.css";
import styles from "./ServerPage.module.css";
import { RemoteSessionsTable } from "./ServerTerminalTab";

// IronRDP's WebAssembly client, a few MB, is loaded only on this tab.
const RemoteDesktop = dynamic(() => import("./RemoteDesktop").then((m) => m.RemoteDesktop), { ssr: false });
const DesktopRecordingView = dynamic(() => import("./DesktopRecording").then((m) => m.DesktopRecordingView), {
  ssr: false,
});

function filesLine(event: FilesEvent): string {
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

function statusLine(state: DesktopState | null): string {
  switch (state?.step) {
    case undefined:
    case "starting":
      return t("remote.desktop.starting");
    case "connecting":
      return t("remote.desktop.connecting");
    case "open":
      return t("remote.desktop.open");
    case "closed":
      return t("remote.desktop.closed", { reason: state.reason });
  }
}

const EMPTY: DesktopCredentials = { username: "", password: "", domain: "" };

/**
 * The Remote desktop tab of a Windows server (ADR-0190): a sign-in with a Windows account, the live
 * desktop through the server's own Remote Desktop service, and the server's past desktop sessions with
 * the replay of recorded ones (ADR-0192).
 */
export function ServerDesktopTab({ server }: { server: ServerDetail }) {
  const me = useMe();
  const access = server.remote_terminal;
  const accepts = desktopAcceptance(server);
  const admin = administersSite(me, server.customer_id, server.site_id);
  const [form, setForm] = useState<DesktopCredentials>(EMPTY);
  // A new key starts a new session; null shows the sign-in.
  const [run, setRun] = useState<number | null>(null);
  // The account typed for the next session, until the session takes it.
  const account = useRef<DesktopCredentials>(EMPTY);
  const takeAccount = useCallback(() => {
    const taken = account.current;
    account.current = EMPTY;
    return taken;
  }, []);
  const [state, setState] = useState<DesktopState | null>(null);
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [controls, setControls] = useState<DesktopControls | null>(null);
  const [replay, setReplay] = useState<string | null>(null);
  const [files, setFiles] = useState<FilesEvent | null>(null);
  const fetcher = useCallback((signal: AbortSignal) => api.remoteSessions(server.id, signal), [server.id]);
  const sessions = usePolledData(fetcher, { enabled: access?.can_review ?? false });
  const refreshSessions = sessions.refresh;
  const onState = useCallback(
    (next: DesktopState, id: string | null) => {
      setState(next);
      if (id) setSessionId(id);
      if (next.step === "open" || next.step === "closed") refreshSessions();
    },
    [refreshSessions],
  );

  if (!access) return null;
  const canStart = access.can_open && accepts === "accepted" && !server.revoked_at;
  const live = run !== null && state?.step !== "closed";

  async function closeSession(id: string) {
    try {
      await api.closeRemoteSession(id);
    } finally {
      refreshSessions();
    }
  }

  function connect(event: FormEvent) {
    event.preventDefault();
    setState(null);
    setSessionId(null);
    setFiles(null);
    account.current = form;
    setRun((previous) => (previous ?? 0) + 1);
    // The password goes to the client only, for the time it signs in.
    setForm({ ...form, password: "" });
  }

  return (
    <div className={styles.tab}>
      {access.can_open && accepts !== "accepted" && !server.revoked_at && <NotAllowed accepts={accepts} admin={admin} />}
      {canStart && (
        <div className={terminalStyles.recording}>
          <div className={terminalStyles.bar}>
            <span className={terminalStyles.status} role="status">
              {run === null ? t("remote.desktop.intro", { minutes: access.idle_timeout_minutes }) : statusLine(state)}
              {run === null && access.recorded && ` ${t("remote.terminal.recordedNote")}`}
              {run === null &&
                ` ${t(access.desktop_clipboard ? "remote.desktop.clipboardOn" : "remote.desktop.clipboardOff")}`}
              {run === null && access.desktop_files && ` ${t("remote.desktop.filesOn")}`}
            </span>
            {live && (
              <span className={adminStyles.buttonRow}>
                {controls?.sendFiles && (
                  <Button size="small" onClick={() => void controls.sendFiles?.()}>
                    {t("remote.desktop.sendFiles")}
                  </Button>
                )}
                {controls && (
                  <Button size="small" onClick={controls.ctrlAltDel}>
                    {t("remote.desktop.ctrlAltDel")}
                  </Button>
                )}
                <Button
                  size="small"
                  onClick={() => {
                    if (sessionId) void closeSession(sessionId);
                    setRun(null);
                    setState(null);
                  }}
                >
                  {t("remote.desktop.close")}
                </Button>
              </span>
            )}
          </div>
          {live && files && (
            <div className={terminalStyles.bar}>
              <span className={terminalStyles.status} role="status">
                {filesLine(files)}
              </span>
              {files.kind === "offered" && controls?.downloadFiles && (
                <Button size="small" onClick={() => void controls.downloadFiles?.()}>
                  {t("remote.desktop.downloadFiles")}
                </Button>
              )}
            </div>
          )}
          {!live && (
            <form className={desktopStyles.signIn} onSubmit={connect}>
              <label>
                {t("remote.desktop.user")}
                <input
                  className={fieldClass}
                  value={form.username}
                  onChange={(e) => setForm({ ...form, username: e.target.value })}
                  autoComplete="off"
                  spellCheck={false}
                  autoCapitalize="none"
                  required
                />
              </label>
              <label>
                {t("remote.desktop.password")}
                <input
                  className={fieldClass}
                  type="password"
                  value={form.password}
                  onChange={(e) => setForm({ ...form, password: e.target.value })}
                  // Never the saved MonitorFlow sign-in: it would go to Windows.
                  autoComplete="new-password"
                  required
                />
              </label>
              <label>
                {t("remote.desktop.domain")}
                <input
                  className={fieldClass}
                  value={form.domain}
                  onChange={(e) => setForm({ ...form, domain: e.target.value })}
                  placeholder={t("remote.desktop.domainHint")}
                  autoComplete="off"
                  spellCheck={false}
                  autoCapitalize="none"
                />
              </label>
              <Button variant="k" type="submit">
                {t("remote.desktop.connect")}
              </Button>
            </form>
          )}
          {run !== null && state?.step !== "closed" && (
            <RemoteDesktop
              key={run}
              serverId={server.id}
              hostname={server.hostname}
              takeAccount={takeAccount}
              onState={onState}
              onControls={setControls}
              onFiles={setFiles}
            />
          )}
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

/** Why no desktop opens here, with the lines that allow it for administrators. */
function NotAllowed({ accepts, admin }: { accepts: ReturnType<typeof desktopAcceptance>; admin: boolean }) {
  if (accepts === "unknown") return <Banner tone="info">{t("remote.desktop.notYet")}</Banner>;
  if (accepts === "unsupported") return <Banner tone="info">{t("remote.desktop.unsupported")}</Banner>;
  return (
    <div className={styles.tab}>
      <Banner tone="info">{admin ? t("remote.desktop.notAllowedAdmin") : t("remote.desktop.notAllowed")}</Banner>
      {admin && (
        <div className={adminStyles.snippet}>
          <pre className={adminStyles.code} aria-label={t("remote.desktop.allowLine")}>
            {WINDOWS_ALLOW_DESKTOP}
          </pre>
          <CopyButton
            text={WINDOWS_ALLOW_DESKTOP}
            name={t("remote.copy")}
            size="small"
            className={adminStyles.snippetCopy}
          />
        </div>
      )}
    </div>
  );
}
