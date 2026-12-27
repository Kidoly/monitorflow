"use client";

import { type FormEvent, useState } from "react";

import { rich, t } from "@/i18n";
import {
  type WazuhConnection,
  type WazuhConnectionRequest,
  type WazuhSide,
  type WazuhSideTest,
  type WazuhTest,
  api,
  describeError,
} from "@/lib/api";
import { administersEverything, useMe, useRefreshMe } from "@/lib/me";
import { INTEGRATIONS_PATH, WAZUH_PATH } from "@/lib/routes";
import { usePolledData } from "@/lib/usePolledData";
import { reasonText, timeSince, wazuhGuide, wazuhStatus } from "@/lib/wazuh";

import { LoadState } from "./LoadState";
import own from "./Wazuh.module.css";
import fleet from "./fleetSettings/Fleet.module.css";
import { Advanced, BackLink, Field, FormActions, FormCard } from "./fleetSettings/ui/Form";
import { Button, ButtonLink, buttonClass, fieldClass } from "./ui/Button";
import { cx } from "./ui/cx";
import { InlineConfirm } from "./ui/InlineConfirm";
import { Banner, NoPermission, PageHeader } from "./ui/PageState";
import { RelativeTime } from "./ui/RelativeTime";
import { Label } from "./ui/StatusLabel";
import { Switch } from "./ui/Switch";
import { formatDate } from "./ui/time";

/** `/settings/integrations/wazuh/`: global administrators only, like the API (ADR-0247). */
export function WazuhSettingsPage() {
  const me = useMe();
  if (!administersEverything(me)) {
    return <NoPermission title={t("wazuh.needGlobal")}>{t("wazuh.needGlobalBody")}</NoPermission>;
  }
  return <Settings />;
}

function Settings() {
  const { data, error, refresh } = usePolledData(api.wazuhConnection);
  const refreshMe = useRefreshMe();
  // Here, as the form starts again from what was saved.
  const [done, setDone] = useState(false);
  const connection = data?.connection;
  const status = wazuhStatus(connection);
  function changed() {
    refresh();
    // Its page and tabs show or hide.
    refreshMe();
  }
  return (
    <div className={fleet.page}>
      <BackLink href={INTEGRATIONS_PATH}>{t("integrations.title")}</BackLink>
      <PageHeader
        title={t("wazuh.name")}
        status={status && <Label tone={status.tone}>{status.text}</Label>}
        actions={connection?.enabled && <ButtonLink href={WAZUH_PATH}>{t("wazuh.form.seeServers")}</ButtonLink>}
        sub={data ? <p className={fleet.description}>{t("wazuh.intro")}</p> : undefined}
      />
      {data ? (
        <ConnectionForm key={connection?.updated_at ?? "new"} saved={data.connection} done={done} onDone={setDone} onChanged={changed} />
      ) : (
        <LoadState what={t("wazuh.what")} error={error} onRetry={refresh} forbidden={t("wazuh.needGlobal")} />
      )}
    </div>
  );
}

/** What is typed for one service. */
interface Draft {
  url: string;
  user: string;
  password: string;
  fingerprint: string | null;
}

const draftOf = (saved: WazuhSide | null | undefined): Draft => ({
  url: saved?.url ?? "",
  user: saved?.user ?? "",
  password: "",
  fingerprint: saved?.fingerprint ?? null,
});

/** The address as the server keeps it, to tell whether the saved password still applies. */
export function sameWazuhAddress(typed: string, saved: string, port: number): boolean {
  const clean = (url: string) => {
    const bare = url.trim().replace(/\/+$/, "").toLowerCase();
    const full = /^https:\/\//.test(bare) ? bare : `https://${bare}`;
    return /:\d+$/.test(full) ? full : `${full}:${port}`;
  };
  return clean(typed) === clean(saved);
}

const PORTS = { api: 55000, indexer: 9200 } as const;
type SideName = keyof typeof PORTS;

const keepsPassword = (draft: Draft, saved: WazuhSide | null | undefined, name: SideName) =>
  Boolean(saved) && saved!.password_error === null && sameWazuhAddress(draft.url, saved!.url, PORTS[name]);

const complete = (draft: Draft, saved: WazuhSide | null | undefined, name: SideName) =>
  draft.url.trim() !== "" && draft.user.trim() !== "" && (draft.password !== "" || keepsPassword(draft, saved, name));

const sent = (draft: Draft) => ({ ...draft, url: draft.url.trim(), user: draft.user.trim() });

/**
 * One form for both services: it tests them, then saves when all answer. A
 * private certificate is shown for the person to compare and trust; a
 * failed test offers to save anyway.
 */
function ConnectionForm({
  saved,
  done,
  onDone: setDone,
  onChanged,
}: {
  saved: WazuhConnection | null;
  /** Just saved, until something is typed. */
  done: boolean;
  onDone: (done: boolean) => void;
  onChanged: () => void;
}) {
  const [main, setMain] = useState(() => draftOf(saved?.api));
  const [withIndexer, setWithIndexer] = useState(saved ? saved.indexer !== null : true);
  const [indexer, setIndexer] = useState(() => draftOf(saved?.indexer));
  const [dashboard, setDashboard] = useState(saved?.dashboard_url ?? "");
  const [enabled, setEnabled] = useState(saved?.enabled ?? true);
  const [test, setTest] = useState<WazuhTest | "testing" | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const ready = complete(main, saved?.api, "api") && (!withIndexer || complete(indexer, saved?.indexer, "indexer"));
  const body: WazuhConnectionRequest = {
    enabled,
    api: sent(main),
    indexer: withIndexer ? sent(indexer) : null,
    dashboard_url: dashboard.trim() || null,
  };

  function touched() {
    setTest(null);
    setDone(false);
    setError(null);
  }

  async function save(request = body) {
    setBusy(true);
    setError(null);
    try {
      await api.saveWazuhConnection(request);
      setDone(true);
      onChanged();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  async function testThenSave(request = body) {
    setTest("testing");
    setError(null);
    setDone(false);
    try {
      const result = await api.testWazuhConnection(request);
      setTest(result);
      if (result.api.ok && result.indexer?.ok !== false) await save(request);
    } catch (e) {
      setTest(null);
      setError(describeError(e));
    }
  }

  /** Trusts the certificate shown, then tries again with it. */
  function trust(name: SideName, fingerprint: string) {
    if (name === "api") setMain((d) => ({ ...d, fingerprint }));
    else setIndexer((d) => ({ ...d, fingerprint }));
    const side = body[name];
    void testThenSave({ ...body, [name]: side && { ...side, fingerprint } });
  }

  const result = test === "testing" ? null : test;
  const failed = result !== null && (!result.api.ok || result.indexer?.ok === false);
  const working = busy || test === "testing";
  return (
    <>
      <FormCard
        title={t("wazuh.form.title")}
        onSubmit={(e: FormEvent) => {
          e.preventDefault();
          void testThenSave();
        }}
      >
        <Advanced summary={t("wazuh.prepare.title")} note={t("wazuh.prepare.note")} open={!saved}>
          <ol className={own.where}>
            <li>{t("wazuh.prepare.api")}</li>
            <li>{t("wazuh.prepare.indexer")}</li>
          </ol>
          <div>
            <a className={buttonClass({ size: "small" })} href={wazuhGuide()} target="_blank" rel="noreferrer">
              {t("wazuh.prepare.guide")}
            </a>
          </div>
        </Advanced>
        <SideFields
          name="api"
          draft={main}
          saved={saved?.api}
          test={result?.api}
          disabled={working}
          onChange={(change) => {
            setMain((d) => ({ ...d, ...change }));
            touched();
          }}
          onTrust={(f) => trust("api", f)}
        />
        <Switch
          checked={withIndexer}
          onChange={(on) => {
            setWithIndexer(on);
            touched();
          }}
          label={t("wazuh.form.withIndexer")}
          note={t("wazuh.form.withIndexerNote")}
        />
        {withIndexer && (
          <SideFields
            name="indexer"
            draft={indexer}
            saved={saved?.indexer}
            test={result?.indexer}
            disabled={working}
            onChange={(change) => {
              setIndexer((d) => ({ ...d, ...change }));
              touched();
            }}
            onTrust={(f) => trust("indexer", f)}
          />
        )}
        <Advanced
          summary={t("wazuh.form.advanced")}
          note={t("wazuh.form.advancedNote")}
          open={Boolean(saved?.dashboard_url) || saved?.enabled === false}
        >
          <Field label={t("wazuh.form.dashboard")} hint={t("wazuh.form.dashboardNote")}>
            <input
              className={cx(fieldClass, fleet.mono)}
              inputMode="url"
              value={dashboard}
              onChange={(e) => {
                setDashboard(e.target.value);
                touched();
              }}
              placeholder="https://wazuh.example.com"
              spellCheck={false}
            />
          </Field>
          <Switch
            checked={enabled}
            onChange={(on) => {
              setEnabled(on);
              touched();
            }}
            label={t("wazuh.form.enabled")}
            note={t("wazuh.form.enabledNote")}
          />
        </Advanced>
        {saved && <SavedState saved={saved} />}
        {error && (
          <p className={fleet.error} role="alert">
            {error}
          </p>
        )}
        {result && <TestLines test={result} />}
        <FormActions>
          <Button type="submit" variant="k" disabled={!ready || working}>
            {test === "testing" ? t("wazuh.form.testing") : busy ? t("wazuh.form.saving") : t("wazuh.form.testAndSave")}
          </Button>
          <ButtonLink variant="ghost" href={INTEGRATIONS_PATH}>
            {t("wazuh.form.cancel")}
          </ButtonLink>
          {failed && (
            <Button disabled={!ready || working} onClick={() => void save()}>
              {t("wazuh.form.saveAnyway")}
            </Button>
          )}
        </FormActions>
        {done && (
          <p className={fleet.status} role="status">
            {t("wazuh.form.saved")}
          </p>
        )}
        <p className={fleet.settingNote}>{t("wazuh.form.testNote")}</p>
      </FormCard>
      {saved && (
        <div>
          <InlineConfirm
            trigger={t("wazuh.remove")}
            title={t("wazuh.remove.title")}
            consequence={t("wazuh.remove.consequence")}
            confirmLabel={t("wazuh.remove.confirm")}
            onConfirm={async () => {
              await api.deleteWazuhConnection();
              setDone(false);
              onChanged();
            }}
            describeError={describeError}
          />
        </div>
      )}
    </>
  );
}

const sideTitle = (name: SideName) => t(name === "api" ? "wazuh.form.api" : "wazuh.form.indexer");

/** The address, user and password of one service, and its certificate when private. */
function SideFields({
  name,
  draft,
  saved,
  test,
  disabled,
  onChange,
  onTrust,
}: {
  name: SideName;
  draft: Draft;
  saved: WazuhSide | null | undefined;
  test: WazuhSideTest | null | undefined;
  disabled: boolean;
  onChange: (change: Partial<Draft>) => void;
  onTrust: (fingerprint: string) => void;
}) {
  const kept = keepsPassword(draft, saved, name);
  const note = saved?.password_error
    ? t("wazuh.form.passwordBroken")
    : saved && !kept
      ? t("wazuh.form.passwordAgain")
      : t("wazuh.form.passwordNote");
  const refused = test?.reason === "certificate" ? test.certificate : null;
  const service = sideTitle(name);
  return (
    <fieldset className={own.side}>
      <legend className={own.sideTitle}>{service}</legend>
      <div className={own.fields}>
        <Field label={t("wazuh.form.address")} hint={t(name === "api" ? "wazuh.form.apiNote" : "wazuh.form.indexerNote")}>
          <input
            className={cx(fieldClass, fleet.mono)}
            inputMode="url"
            value={draft.url}
            // A certificate is trusted for one address.
            onChange={(e) => onChange({ url: e.target.value, fingerprint: null })}
            placeholder={`https://wazuh.example.com:${PORTS[name]}`}
            spellCheck={false}
            required
          />
        </Field>
        <Field label={t("wazuh.form.user")}>
          <input
            className={fieldClass}
            value={draft.user}
            onChange={(e) => onChange({ user: e.target.value })}
            placeholder="monitorflow"
            autoComplete="off"
            spellCheck={false}
            required
          />
        </Field>
        <Field label={t("wazuh.form.password")} hint={note}>
          <input
            className={fieldClass}
            type="password"
            autoComplete="new-password"
            value={draft.password}
            onChange={(e) => onChange({ password: e.target.value })}
            placeholder={kept ? t("wazuh.form.passwordKept") : undefined}
            required={!kept}
          />
        </Field>
      </div>
      {refused ? (
        <div className={own.certificate} role="group" aria-label={t("wazuh.certificate.presented")}>
          <strong>{t("wazuh.certificate.presented")}</strong>
          <p>
            {t("wazuh.certificate.subject", {
              subject: refused.subject,
              date: formatDate(new Date(refused.expires_at * 1000)),
            })}
          </p>
          <span className={own.fingerprint}>{refused.fingerprint}</span>
          <p className={own.muted}>{t("wazuh.certificate.compare")}</p>
          <Button size="small" disabled={disabled} onClick={() => onTrust(refused.fingerprint)}>
            {t("wazuh.certificate.trust")}
          </Button>
        </div>
      ) : (
        draft.fingerprint && (
          <div className={own.certificate} role="group" aria-label={t("wazuh.certificate.trusted")}>
            <p className={own.muted}>{t("wazuh.certificate.trusted")}</p>
            <span className={own.fingerprint}>{draft.fingerprint}</span>
            <Button size="small" disabled={disabled} onClick={() => onChange({ fingerprint: null })}>
              {t("wazuh.certificate.forget")}
            </Button>
          </div>
        )
      )}
    </fieldset>
  );
}

function TestLines({ test }: { test: WazuhTest }) {
  const line = (name: SideName, side: WazuhSideTest, ok: string) => (
    <p className={own.line} role={side.ok ? "status" : "alert"}>
      {side.ok ? (
        <Label tone="ok">{ok}</Label>
      ) : (
        <>
          <Label tone="bad">{t("wazuh.test.failed", { service: sideTitle(name) })}</Label> {reasonText(side.reason)}
        </>
      )}
    </p>
  );
  return (
    <>
      {line("api", test.api, t("wazuh.test.apiOk", { count: test.agents ?? 0, version: test.version ?? "" }))}
      {test.indexer && line("indexer", test.indexer, t("wazuh.test.indexerOk"))}
    </>
  );
}

/** When Wazuh was last read, and since when a service does not answer. */
function SavedState({ saved }: { saved: WazuhConnection }) {
  const now = new Date();
  const failing = (name: SideName, side: WazuhSide | null) =>
    side?.failing_since && (
      <Banner tone={name === "api" ? "bad" : "warn"}>
        {t("wazuh.state.failing", {
          service: sideTitle(name),
          time: timeSince(side.failing_since, now),
          reason: reasonText(side.error_reason),
        })}
      </Banner>
    );
  return (
    <>
      <p className={own.line}>
        {saved.api.last_success_at
          ? rich("wazuh.state.lastSuccess", { when: <RelativeTime value={saved.api.last_success_at} now={now} /> })
          : t("wazuh.state.never")}
      </p>
      {failing("api", saved.api)}
      {failing("indexer", saved.indexer)}
    </>
  );
}
