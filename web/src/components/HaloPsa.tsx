"use client";

import { type FormEvent, type ReactNode, useState } from "react";

import { rich, t } from "@/i18n";
import {
  ApiError,
  type PsaConnection,
  type PsaConnectionRequest,
  type PsaConnectionTest,
  api,
  describeError,
} from "@/lib/api";
import { administersEverything, useMe } from "@/lib/me";
import { INTEGRATIONS_PATH } from "@/lib/routes";
import { usePolledData } from "@/lib/usePolledData";

import { psaStatus } from "./IntegrationsCatalogue";
import own from "./HaloPsa.module.css";
import fleet from "./fleetSettings/Fleet.module.css";
import { Advanced, BackLink, Field, FormActions, FormCard } from "./fleetSettings/ui/Form";
import { PsaAssets } from "./PsaAssets";
import { PsaCustomerLinks } from "./PsaCustomerLinks";
import { PsaSiteLinks } from "./PsaSiteLinks";
import { PsaTickets } from "./PsaTickets";
import { Button, ButtonLink, fieldClass } from "./ui/Button";
import { cx } from "./ui/cx";
import { InlineConfirm } from "./ui/InlineConfirm";
import { Banner, NoPermission, PageHeader } from "./ui/PageState";
import { RelativeTime } from "./ui/RelativeTime";
import { Label } from "./ui/StatusLabel";
import { Switch } from "./ui/Switch";
import { LoadState } from "./LoadState";

/** `/settings/integrations/halopsa/`: global administrators only, like the API (ADR-0164). */
export function HaloPsaPage() {
  const me = useMe();
  if (!administersEverything(me)) {
    return <NoPermission title={t("psa.needGlobal")}>{t("psa.needGlobalBody")}</NoPermission>;
  }
  return <HaloPsa />;
}

/** The address as the server keeps it, to tell whether the saved secret still applies. */
export function sameAddress(typed: string, saved: string): boolean {
  const clean = (url: string) => url.trim().replace(/\/+$/, "").replace(/\/(api|auth)$/, "");
  return clean(typed) === clean(saved);
}

function HaloPsa() {
  const { data, error, refresh } = usePolledData(api.psaConnection);
  const back = <BackLink href={INTEGRATIONS_PATH}>{t("integrations.title")}</BackLink>;
  const status = psaStatus(data?.connection);
  const header = (
    <PageHeader
      title={t("psa.catalogue.halopsa")}
      status={status && <Label tone={status.tone}>{status.text}</Label>}
      sub={data ? <p className={fleet.description}>{t("psa.intro")}</p> : undefined}
    />
  );
  if (!data) {
    return (
      <div className={fleet.page}>
        {back}
        {header}
        {error instanceof ApiError && error.status === 403 ? (
          <NoPermission title={t("psa.needGlobal")} />
        ) : (
          <LoadState what={t("psa.what")} error={error} onRetry={refresh} />
        )}
      </div>
    );
  }
  return (
    <div className={fleet.page}>
      {back}
      {header}
      <ConnectionForm key={data.connection?.updated_at ?? "new"} saved={data.connection} onSaved={refresh} />
      {data.connection ? (
        <>
          <PsaCustomerLinks key={`customers-${data.connection.base_url}`} connection={data.connection} onSaved={refresh} />
          <PsaSiteLinks key={data.connection.base_url} />
          <PsaTickets key={`tickets-${data.connection.base_url}`} connection={data.connection} onSaved={refresh} />
          <PsaAssets key={`assets-${data.connection.base_url}`} />
        </>
      ) : (
        <p className={fleet.description}>
          <strong>{t("psa.step.sites")}</strong> {t("psa.sites.saveFirst")}
        </p>
      )}
    </div>
  );
}

type TestState = PsaConnectionTest | "testing" | null;

/**
 * The connection (`FormHalo` in the mockup): address, client ID and secret,
 * then where to find them and the rarer settings folded away. Its button
 * tests the connection and saves it when HaloPSA lets MonitorFlow in; a
 * failed test offers to save anyway.
 */
function ConnectionForm({ saved, onSaved }: { saved: PsaConnection | null; onSaved: () => void }) {
  const [baseUrl, setBaseUrl] = useState(saved?.base_url ?? "");
  const [tenant, setTenant] = useState(saved?.tenant ?? "");
  const [clientId, setClientId] = useState(saved?.client_id ?? "");
  const [secret, setSecret] = useState("");
  const [enabled, setEnabled] = useState(saved?.enabled ?? true);
  const [test, setTest] = useState<TestState>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState(false);

  const secretKept = saved !== null && saved.secret_error === null && sameAddress(baseUrl, saved.base_url);
  const ready = baseUrl.trim() !== "" && clientId.trim() !== "" && (secretKept || secret.trim() !== "");
  const body: PsaConnectionRequest = {
    base_url: baseUrl.trim(),
    tenant: tenant.trim() || null,
    client_id: clientId.trim(),
    client_secret: secret,
    enabled,
  };

  function changed() {
    setTest(null);
    setDone(false);
  }

  async function save() {
    setBusy(true);
    setError(null);
    try {
      await api.savePsaConnection(body);
      setDone(true);
      onSaved();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  async function testThenSave(event: FormEvent) {
    event.preventDefault();
    setTest("testing");
    setError(null);
    setDone(false);
    let result: PsaConnectionTest;
    try {
      result = await api.testPsaConnection(body);
    } catch (e) {
      result = { ok: false, agent_name: null, error: describeError(e) };
    }
    setTest(result);
    if (result.ok) await save();
  }

  let secretNote: ReactNode = t("psa.secretNote");
  if (saved?.secret_error) secretNote = t("psa.secretBroken", { error: saved.secret_error });
  else if (saved && !secretKept) secretNote = t("psa.secretAgain");
  const failed = test !== null && test !== "testing" && !test.ok;

  return (
    <>
      <FormCard title={t("psa.step.connect")} onSubmit={(e) => void testThenSave(e)}>
        <Field label={t("psa.address")} hint={t("psa.addressNote")}>
          <input
            className={cx(fieldClass, fleet.mono)}
            type="url"
            inputMode="url"
            value={baseUrl}
            onChange={(e) => {
              setBaseUrl(e.target.value);
              changed();
            }}
            placeholder="https://halo.example.com"
            spellCheck={false}
            required
          />
        </Field>
        <Field label={t("psa.clientId")}>
          <input
            className={fieldClass}
            value={clientId}
            onChange={(e) => {
              setClientId(e.target.value);
              changed();
            }}
            autoComplete="off"
            spellCheck={false}
            required
          />
        </Field>
        <Field label={t("psa.clientSecret")} hint={secretNote}>
          <input
            className={fieldClass}
            type="password"
            autoComplete="new-password"
            value={secret}
            onChange={(e) => {
              setSecret(e.target.value);
              changed();
            }}
            placeholder={secretKept ? t("psa.secretKept") : undefined}
            required={!secretKept}
          />
        </Field>
        <Advanced summary={t("psa.where.title")} note={t("psa.where.steps")} open={!saved}>
          <ol className={own.where}>
            <li>{t("psa.where.application")}</li>
            <li>{t("psa.where.method")}</li>
            <li>{t("psa.where.permissions")}</li>
            <li>{t("psa.where.copy")}</li>
          </ol>
        </Advanced>
        <Advanced
          summary={t("psa.advanced")}
          note={t("psa.advancedNote")}
          open={Boolean(saved?.tenant) || saved?.enabled === false}
        >
          <Field label={t("psa.tenant")} hint={t("psa.tenantNote")}>
            <input
              className={fieldClass}
              value={tenant}
              onChange={(e) => {
                setTenant(e.target.value);
                changed();
              }}
              autoComplete="off"
              spellCheck={false}
            />
          </Field>
          <Switch
            checked={enabled}
            onChange={(on) => {
              setEnabled(on);
              changed();
            }}
            label={t("psa.enabled")}
            note={t("psa.enabledNote")}
          />
        </Advanced>
        {saved && <SavedState saved={saved} />}
        {error && (
          <p className={fleet.error} role="alert">
            {error}
          </p>
        )}
        <FormActions>
          <Button type="submit" variant="k" disabled={!ready || busy || test === "testing"}>
            {test === "testing" ? t("psa.testing") : busy ? t("psa.saving") : t("psa.testAndSave")}
          </Button>
          <ButtonLink variant="ghost" href={INTEGRATIONS_PATH}>
            {t("psa.cancel")}
          </ButtonLink>
          {failed && (
            <Button disabled={!ready || busy} onClick={() => void save()}>
              {t("psa.saveAnyway")}
            </Button>
          )}
        </FormActions>
        <TestLine test={test} />
        {done && (
          <p className={fleet.status} role="status">
            {t("psa.saved")}
          </p>
        )}
        <p className={fleet.settingNote}>{t("psa.testNote")}</p>
      </FormCard>
      {saved && (
        <div>
          <InlineConfirm
            trigger={t("psa.remove")}
            title={t("psa.removeTitle")}
            consequence={t("psa.removeConsequence")}
            confirmLabel={t("psa.remove")}
            onConfirm={async () => {
              await api.deletePsaConnection();
              onSaved();
            }}
            describeError={describeError}
          />
        </div>
      )}
    </>
  );
}

function TestLine({ test }: { test: TestState }) {
  if (test === null || test === "testing") return null;
  return test.ok ? (
    <p className={own.line} role="status">
      <Label tone="ok">{t("psa.testOk", { agent: test.agent_name ?? "" })}</Label>
    </p>
  ) : (
    <p className={own.line} role="alert">
      <Label tone="bad">{t("psa.testFailed")}</Label> {test.error}
    </p>
  );
}

/** The saved connection's last success and last error. */
function SavedState({ saved }: { saved: PsaConnection }) {
  const now = new Date();
  return (
    <>
      <p className={own.line}>
        {saved.last_success_at
          ? rich("psa.state.lastSuccess", { when: <RelativeTime value={saved.last_success_at} now={now} /> })
          : t("psa.state.never")}
      </p>
      {saved.last_error && saved.last_error_at && (
        <Banner tone="bad">
          {rich("psa.state.lastError", {
            when: <RelativeTime value={saved.last_error_at} now={now} />,
            error: saved.last_error,
          })}
        </Banner>
      )}
    </>
  );
}
