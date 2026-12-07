"use client";

import dynamic from "next/dynamic";
import { useSearchParams } from "next/navigation";
import { type FormEvent, useCallback, useEffect, useRef, useState } from "react";

import { t } from "@/i18n";
import { ApiError, type Me, type ServerDetail, api, describeError, isAbortError, isUnauthorized } from "@/lib/api";
import { useFullScreen } from "@/lib/fullScreen";
import { administersSite } from "@/lib/me";
import { desktopRefusal } from "@/lib/remote";
import { UUID } from "@/lib/uuid";
import { Button, ButtonLink, fieldClass } from "@/components/ui/Button";
import { ErrorState, LoadingBlock, NotFound } from "@/components/ui/PageState";

import adminStyles from "./AdminPages.module.css";
import styles from "./DesktopPage.module.css";
import { DesktopRefused, desktopNotes, filesLine, statusLine } from "./desktopParts";
import type { DesktopControls, DesktopCredentials, DesktopState, FilesEvent } from "./RemoteDesktop";

// IronRDP's WebAssembly client, a few MB, is loaded only on this page.
const RemoteDesktop = dynamic(() => import("./RemoteDesktop").then((m) => m.RemoteDesktop), { ssr: false });

const EMPTY: DesktopCredentials = { username: "", password: "", domain: "" };

/**
 * `/desktop/?id=` (ADR-0193): a Windows server's live remote desktop in a browser tab of its own,
 * outside the signed-in layout, so the desktop takes the whole window. Signed out, the API's 401
 * sends the browser to the login page.
 */
export function DesktopPage() {
  const id = useSearchParams().get("id");
  const valid = id !== null && UUID.test(id);
  const [loaded, setLoaded] = useState<{ me: Me; server: ServerDetail } | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    if (!valid) return;
    const controller = new AbortController();
    Promise.all([api.me(controller.signal), api.server(id, controller.signal)]).then(
      ([me, server]) => {
        setLoaded({ me, server });
        setError(null);
      },
      (e: unknown) => {
        if (!isAbortError(e)) setError(e);
      },
    );
    return () => controller.abort();
  }, [id, valid, attempt]);

  const hostname = loaded?.server.hostname;
  useEffect(() => {
    if (hostname) document.title = t("remote.desktop.documentTitle", { host: hostname });
  }, [hostname]);

  if (!valid || (error instanceof ApiError && error.status === 404)) {
    return (
      <main className={styles.center}>
        <NotFound title={t("server.notFound")} actions={<ButtonLink href="/">{t("server.back")}</ButtonLink>} />
      </main>
    );
  }
  if (!loaded) {
    return (
      <main className={styles.center}>
        {error !== null && !isUnauthorized(error) ? (
          <ErrorState what={t("server.what")} error={describeError(error)} onRetry={() => setAttempt((n) => n + 1)} />
        ) : (
          <LoadingBlock label={t("server.loading")} />
        )}
      </main>
    );
  }
  const { me, server } = loaded;
  return <DesktopSession server={server} admin={administersSite(me, server.customer_id, server.site_id)} />;
}

/**
 * The sign-in, centered, then the live desktop under one thin bar. The Windows password is typed
 * here and handed to the client once; it is never in the address, in storage or in another tab.
 */
function DesktopSession({ server, admin }: { server: ServerDetail; admin: boolean }) {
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
  const [controls, setControls] = useState<DesktopControls | null>(null);
  const [files, setFiles] = useState<FilesEvent | null>(null);
  const [state, setState] = useState<DesktopState | null>(null);
  const [sessionId, setSessionId] = useState<string | null>(null);
  const onState = useCallback((next: DesktopState, id: string | null) => {
    setState(next);
    if (id) setSessionId(id);
  }, []);
  const fullScreen = useFullScreen();
  const { exit } = fullScreen;
  const live = run !== null && state?.step !== "closed";

  // The sign-in is not shown in full screen.
  useEffect(() => {
    if (!live) exit();
  }, [live, exit]);

  const refusal = desktopRefusal(server);
  const access = server.remote_terminal;
  const heading = (
    <header>
      <h1 className={styles.host}>{server.hostname}</h1>
      <p className={styles.kind}>{t("remote.desktop.tab")}</p>
    </header>
  );
  if (refusal !== null || !access) {
    return (
      <main className={styles.center}>
        <section className={styles.card}>
          {heading}
          <DesktopRefused refusal={refusal ?? "forbidden"} admin={admin} />
        </section>
      </main>
    );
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

  function close() {
    if (sessionId) void api.closeRemoteSession(sessionId).catch(() => undefined);
    setRun(null);
    setState(null);
    setSessionId(null);
  }

  if (!live) {
    return (
      <main className={styles.center}>
        <section className={styles.card}>
          {heading}
          {state?.step === "closed" && (
            <p className={styles.closed} role="status">
              {statusLine(state)}
            </p>
          )}
          <p className={styles.note}>{desktopNotes(access)}</p>
          <form className={adminStyles.formGrid} onSubmit={connect}>
            <label className={adminStyles.field}>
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
            <label className={adminStyles.field}>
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
            <label className={adminStyles.field}>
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
        </section>
      </main>
    );
  }

  const status = statusLine(state);
  const filesText = files && filesLine(files);
  return (
    <div className={styles.live}>
      <header className={styles.bar}>
        <div className={styles.lines}>
          <b className={styles.name}>{server.hostname}</b>
          <span className={styles.line} role="status" title={status}>
            {status}
          </span>
          {filesText && (
            <span className={styles.line} role="status" title={filesText}>
              {filesText}
            </span>
          )}
        </div>
        <div className={styles.actions}>
          {files?.kind === "offered" && controls?.downloadFiles && (
            <Button size="small" onClick={() => void controls.downloadFiles?.()}>
              {t("remote.desktop.downloadFiles")}
            </Button>
          )}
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
          {fullScreen.supported && (
            <Button size="small" onClick={fullScreen.toggle}>
              {fullScreen.on ? t("remote.desktop.exitFullScreen") : t("remote.desktop.fullScreen")}
            </Button>
          )}
          <Button size="small" onClick={close}>
            {t("remote.desktop.close")}
          </Button>
        </div>
      </header>
      <RemoteDesktop
        key={run}
        serverId={server.id}
        hostname={server.hostname}
        takeAccount={takeAccount}
        onState={onState}
        onControls={setControls}
        onFiles={setFiles}
      />
    </div>
  );
}
