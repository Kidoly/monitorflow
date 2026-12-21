"use client";

import Link from "next/link";
import { type FormEvent, Fragment, useCallback, useEffect, useId, useState } from "react";

import { rich, t } from "@/i18n";
import { LOCALE_NAMES } from "@/i18n/locale";
import {
  type AiForm as AiFormBody,
  type AiModel,
  type AiProvider,
  type AiSettings,
  type AiSubscriptionStatus,
  type ChannelTestResult,
  type Server,
  type SiteSourcesChange,
  ApiError,
  api,
  describeError,
} from "@/lib/api";
import { aiCommands } from "@/lib/commandKinds";
import { administersEverything, useMe } from "@/lib/me";
import { AI_COMMANDS_SECTION, serverHref } from "@/lib/routes";
import { REFRESH_MS, usePolledData } from "@/lib/usePolledData";
import { SegmentedControl } from "@/components/ui/SegmentedControl";

import { CopySnippet } from "./adminParts";
import own from "./AiSettings.module.css";
import sys from "./settings/System.module.css";
import { Button, fieldClass } from "./ui/Button";
import { cx } from "./ui/cx";
import { InlineConfirm } from "./ui/InlineConfirm";
import { ErrorState, LoadingBlock, NoPermission, PageHeader } from "./ui/PageState";
import { SwitchResult } from "./SiteAiCommands";
import { Label } from "./ui/StatusLabel";
import { Switch } from "./ui/Switch";

/** `/settings/ai/`: global administrators only, like the API (ADR-0064). */
export function AiSettingsPage() {
  const me = useMe();
  if (!administersEverything(me)) {
    return (
      <NoPermission title={t("ai.needAdmin")}>{t("ai.needAdminBody")}</NoPermission>
    );
  }
  return <Ai />;
}

/** The choices of AI, in their order on the page; their words are `ai.provider.*` (ADR-0096, ADR-0222). */
const PROVIDERS: AiProvider[] = ["anthropic", "claude_subscription", "openai", "openai_compatible"];

/**
 * Run on the server's host: installs Claude Code if needed, then its own sign-in (ADR-0222). The
 * server says it in `login_command`; this is the compose install's, until it has.
 */
export const CLAUDE_LOGIN = "sudo docker exec -it monitorflow-server-1 monitorflow-server claude-login";

/** The command that signs Claude Code out, to sign in to another account: the sign-in's, with claude-logout. */
export function logoutCommand(login: string): string {
  return login.replace(/claude-login$/, "claude-logout");
}

/** How often the page asks whether Claude Code is signed in, while it waits for it. */
const SIGN_IN_POLL_MS = 3_000;

const OPENAI_MODEL = "gpt-5.1";

/** `ollama.lan:11434` of `http://ollama.lan:11434/v1`. */
function host(url: string | null): string {
  try {
    return url ? new URL(url).host : "";
  } catch {
    return url ?? "";
  }
}

/** What AI runs with, for a configuration the form does not show. */
function describeAi(settings: AiSettings): string {
  switch (settings.provider) {
    case "anthropic":
      return modelName(settings, settings.model);
    case "claude_subscription":
      return t("ai.fromPlan", { model: modelName(settings, settings.model) });
    case "openai":
      return t("ai.fromOpenAi", { model: settings.model });
    case "openai_compatible":
      return t("ai.onHost", { model: settings.model, host: host(settings.base_url) });
  }
}

/** A model of the short list by its name, or its id when the list does not have it. */
function modelName(settings: AiSettings, model: string): string {
  return settings.models.find((m) => m.id === model)?.name ?? model;
}

/** Whether `provider` picks its model from the short list, as Anthropic's. */
function shortList(provider: AiProvider): boolean {
  return provider === "anthropic" || provider === "claude_subscription";
}

/** When to pick `model` in a few words, in the page's language; null for a code this page does not know. */
function modelFit(model: AiModel): string | null {
  switch (model.fit) {
    case "recommended":
      return t("ai.fit.recommended");
    case "half_price":
      return t("ai.fit.half_price");
    case "cheapest":
      return t("ai.fit.cheapest");
    default:
      return null;
  }
}

/** Whether the stored settings can run as they are, so the header switch may turn AI on. */
function canRun(settings: AiSettings): boolean {
  if (settings.provider === "openai_compatible") return Boolean(settings.base_url && settings.model);
  // Claude Code's sign-in is on the server, which tests it before turning AI on.
  if (settings.provider === "claude_subscription") return Boolean(settings.model);
  return settings.has_key;
}

function Ai() {
  const fetcher = useCallback((signal: AbortSignal) => api.aiSettings(signal), []);
  const { data, error, refresh } = usePolledData(fetcher);
  const [saved, setSaved] = useState<AiSettings | null>(null);
  const [switching, setSwitching] = useState(false);
  const [switchError, setSwitchError] = useState<string | null>(null);
  const settings = saved ?? data;

  /** The header switch: the stored settings, on or off; the stored key stays. */
  async function turn(on: boolean) {
    if (!settings) return;
    setSwitching(true);
    setSwitchError(null);
    try {
      setSaved(
        await api.setAiSettings({
          provider: settings.provider,
          api_key: null,
          base_url: settings.provider === "openai_compatible" ? settings.base_url : null,
          model: settings.model,
          enabled: on,
        }),
      );
    } catch (e) {
      setSwitchError(e instanceof ApiError && e.status === 400 ? e.message : describeError(e));
    } finally {
      setSwitching(false);
    }
  }

  const header = (
    <PageHeader
      title={t("ai.title")}
      sub={<p className={sys.lede}>{t("ai.meta")}</p>}
      actions={
        settings && (
          <Switch
            checked={settings.enabled}
            onChange={(on) => void turn(on)}
            disabled={switching || settings.from_config || (!settings.enabled && !canRun(settings))}
            aria-label={t("ai.title")}
            rowClassName={own.headerSwitch}
            label={
              <span className={cx(settings.enabled && own.on)}>
                {settings.enabled ? t("ai.active") : t("ai.inactive")}
              </span>
            }
          />
        )
      }
    />
  );
  if (!settings) {
    return (
      <div className={sys.page}>
        {header}
        {error ? <ErrorState what={t("ai.what")} error={describeError(error)} onRetry={refresh} /> : <LoadingBlock />}
      </div>
    );
  }
  return (
    <div className={sys.page}>
      {header}
      {switchError && (
        <p className={sys.error} role="alert">
          {switchError}
        </p>
      )}
      {settings.from_config ? <FromConfig settings={settings} /> : <AiForm settings={settings} onSaved={setSaved} />}
      <DiagnosisLanguage settings={settings} onSaved={setSaved} />
      <CheckSuggestions settings={settings} onSaved={setSaved} />
      {settings.enabled && <AllowCommands />}
    </div>
  );
}

/**
 * The language the AI writes its diagnoses in (ADR-0181): the one most people chose for the
 * interface, unless chosen here. Not part of `[ai]`, so it stays editable when the configuration
 * sets AI. Saved as soon as it is picked.
 */
function DiagnosisLanguage({ settings, onSaved }: { settings: AiSettings; onSaved: (settings: AiSettings) => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const id = useId();
  // Older servers do not say: nothing to choose.
  if (settings.effective_language === undefined) return null;
  const value = settings.language ?? "auto";
  async function choose(next: string) {
    setBusy(true);
    setError(null);
    try {
      onSaved(await api.setAiLanguage(next === "en" || next === "fr" ? next : null));
    } catch (e) {
      setError(t("ai.language.failed", { error: describeError(e) }));
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className={sys.card} aria-labelledby={id}>
      <div className={sys.head}>
        <div className={sys.rowText}>
          <h2 id={id} className={sys.title}>
            {t("ai.language.label")}
          </h2>
          <p className={sys.note}>{t("ai.language.note")}</p>
        </div>
        <div className={cx(sys.control, sys.w260)}>
          <select
            className={fieldClass}
            aria-label={t("ai.language.field")}
            value={value}
            disabled={busy}
            onChange={(e) => void choose(e.target.value)}
          >
            <option value="auto">
              {value === "auto"
                ? t("ai.language.auto", { language: LOCALE_NAMES[settings.effective_language] })
                : t("ai.language.autoPlain")}
            </option>
            <option value="en">{LOCALE_NAMES.en}</option>
            <option value="fr">{LOCALE_NAMES.fr}</option>
          </select>
        </div>
      </div>
      {error && (
        <p className={sys.error} role="alert">
          {error}
        </p>
      )}
    </section>
  );
}

/**
 * Whether people may ask the AI for the checks a server lacks (ADR-0239): its own switch, off
 * by default even with AI on, as each ask is a paid request. Saved as soon as it is flipped.
 */
function CheckSuggestions({ settings, onSaved }: { settings: AiSettings; onSaved: (settings: AiSettings) => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const id = useId();
  // Older servers do not say: nothing to switch.
  if (settings.check_suggestions === undefined) return null;
  async function turn(on: boolean) {
    setBusy(true);
    setError(null);
    try {
      onSaved(await api.setAiCheckSuggestions(on));
    } catch (e) {
      setError(t("ai.checkSuggestions.failed", { error: describeError(e) }));
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className={sys.card} aria-labelledby={id}>
      <div className={sys.head}>
        <div className={sys.rowText}>
          <h2 id={id} className={sys.title}>
            {t("ai.checkSuggestions.title")}
          </h2>
          <p className={sys.note}>{t("ai.checkSuggestions.note")}</p>
        </div>
        <div className={sys.control}>
          <Switch
            checked={settings.check_suggestions}
            onChange={(on) => void turn(on)}
            disabled={busy}
            aria-label={t("ai.checkSuggestions.title")}
            label={settings.check_suggestions ? t("ai.active") : t("ai.inactive")}
          />
        </div>
      </div>
      {error && (
        <p className={sys.error} role="alert">
          {error}
        </p>
      )}
    </section>
  );
}

/** The configuration wins: the page only tests what it sets. */
function FromConfig({ settings }: { settings: AiSettings }) {
  const [test, setTest] = useState<TestState>(null);
  return (
    <section className={sys.card} aria-label={t("ai.fromConfigLabel")}>
      <h2 className={sys.title}>{t("ai.providerTitle")}</h2>
      <p className={own.text}>{rich("ai.fromConfig", { section: <code>[ai]</code>, line: <code>enabled = true</code> })}</p>
      <p className={own.text}>{t("ai.configModel", { ai: describeAi(settings) })}</p>
      <div className={cx(sys.foot, sys.split)}>
        <TestLine test={test} />
        <TestButton onResult={setTest} body={{ api_key: null, model: "" }} />
      </div>
    </section>
  );
}

type TestState = ChannelTestResult | "testing" | null;

function TestButton({
  body,
  disabled,
  onResult,
}: {
  body: AiFormBody;
  disabled?: boolean;
  onResult: (test: TestState) => void;
}) {
  async function run() {
    onResult("testing");
    try {
      onResult(await api.testAiSettings(body));
    } catch (e) {
      onResult({ ok: false, error: describeError(e) });
    }
  }
  return (
    <Button disabled={disabled} onClick={() => void run()}>
      {t("ai.test")}
    </Button>
  );
}

/** What the last test said; an empty box keeps the buttons at the right. */
function TestLine({ test }: { test: TestState }) {
  if (test === null) return <span />;
  if (test === "testing") return <span className={sys.dim}>{t("ai.testing")}</span>;
  return test.ok ? (
    <span role="status">
      <Label tone="ok">{t("ai.working")}</Label> <span className={sys.dim}>{t("ai.answered")}</span>
    </span>
  ) : (
    <span role="alert">
      <Label tone="bad">{t("ai.failing")}</Label> {test.error}
    </span>
  );
}

/** Whether a typed address is the stored one, which the server keeps without a trailing slash. */
function sameAddress(typed: string, stored: string | null): boolean {
  return typed.trim().replace(/\/+$/, "") === (stored ?? "");
}

/** The model the form starts with for `provider`: the stored one when it is that provider's. */
function startModel(settings: AiSettings, provider: AiProvider): string {
  if (provider === settings.provider) return settings.model;
  if (shortList(provider)) return settings.models[0]?.id ?? "";
  return provider === "openai" ? OPENAI_MODEL : "";
}

type ModelQuery = Omit<AiFormBody, "model">;
type ModelList = { models: string[]; error: string | null };

/** What to list models with, or null while the form cannot say. */
function modelQuery(provider: AiProvider, baseUrl: string, key: string, hasKey: boolean): ModelQuery | null {
  if (shortList(provider)) return null;
  if (provider === "openai" && !key.trim() && !hasKey) return null;
  if (provider === "openai_compatible" && !baseUrl.trim()) return null;
  return { provider, api_key: key || null, base_url: provider === "openai_compatible" ? baseUrl : null };
}

function AiForm({ settings, onSaved }: { settings: AiSettings; onSaved: (settings: AiSettings) => void }) {
  const [provider, setProvider] = useState<AiProvider>(settings.provider);
  const [key, setKey] = useState("");
  const [replacing, setReplacing] = useState(false);
  const [baseUrl, setBaseUrl] = useState(settings.base_url ?? "");
  const [model, setModel] = useState(settings.model);
  const [test, setTest] = useState<TestState>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState<ModelQuery | null>(() =>
    modelQuery(settings.provider, settings.base_url ?? "", "", settings.has_key),
  );
  const [listed, setListed] = useState<ModelList | null>(null);
  const [plan, setPlan] = useState<AiSubscriptionStatus | null>(null);
  const id = useId();
  const local = provider === "openai_compatible";
  // A Claude plan signs in on the server, through Claude Code: no key here.
  const subscription = provider === "claude_subscription";
  // The stored key belongs to the stored provider and, for a local model,
  // to the stored address: the server sends it nowhere else.
  const moved = local && settings.has_key && provider === settings.provider && !sameAddress(baseUrl, settings.base_url);
  const hasKey = settings.has_key && provider === settings.provider && !moved;
  // A plan known to be signed out waits for the command; one not known, Test says what is wrong.
  const canUse = local
    ? baseUrl.trim() !== "" && model.trim() !== ""
    : subscription
      ? model !== "" && (plan?.signed_in !== false || plan.error !== null)
      : hasKey || key.trim() !== "";
  const chosen = shortList(provider) ? settings.models.find((m) => m.id === model) : undefined;
  // A model this page has no words for: the server's own note says when to pick it.
  const note = chosen && modelFit(chosen) === null ? chosen.note : undefined;
  const form: AiFormBody = { provider, api_key: key || null, base_url: local ? baseUrl : null, model };

  useEffect(() => {
    if (!query) return;
    let live = true;
    api
      .aiModels(query)
      .then((list) => {
        if (!live) return;
        setListed(list);
        // A local server's first model is a good start when none is typed.
        if (query.provider === "openai_compatible") setModel((typed) => typed || list.models[0] || "");
      })
      .catch((e: unknown) => live && setListed({ models: [], error: describeError(e) }));
    return () => {
      live = false;
    };
  }, [query]);

  function changed() {
    setTest(null);
    setError(null);
  }

  /** Lists models again for what the form now holds. */
  function relist(next: { provider?: AiProvider; baseUrl?: string; key?: string } = {}) {
    const p = next.provider ?? provider;
    const q = modelQuery(p, next.baseUrl ?? baseUrl, next.key ?? key, settings.has_key && p === settings.provider);
    if (JSON.stringify(q) === JSON.stringify(query)) return;
    setListed(null);
    setQuery(q);
  }

  function choose(next: AiProvider) {
    setProvider(next);
    setKey("");
    setReplacing(false);
    const url = next === settings.provider ? (settings.base_url ?? "") : "";
    setBaseUrl(url);
    setModel(startModel(settings, next));
    changed();
    relist({ provider: next, baseUrl: url, key: "" });
  }

  async function save(enabled: boolean) {
    setBusy(true);
    setError(null);
    try {
      onSaved(await api.setAiSettings({ ...form, enabled }));
      setKey("");
      setReplacing(false);
      setTest(null);
    } catch (e) {
      setError(e instanceof ApiError && e.status === 400 ? e.message : describeError(e));
    }
    setBusy(false);
  }

  function submit(e: FormEvent) {
    e.preventDefault();
    void save(true);
  }

  const keyLabel = local ? t("ai.keyLocal") : t("ai.key");
  const keyPlaceholder = hasKey
    ? t("ai.keySaved")
    : moved
      ? t("ai.keyAgain")
      : provider === "openai_compatible"
        ? t("ai.keyNoneLocal")
        : provider === "openai"
          ? "sk-…"
          : "sk-ant-…";
  const keyNote = subscription ? null : t(`ai.keyNote.${provider}`);

  return (
    <section className={sys.card} aria-labelledby={`${id}-title`}>
      <div>
        <h2 id={`${id}-title`} className={sys.title}>
          {t("ai.providerTitle")}
        </h2>
        {!settings.enabled && <p className={sys.note}>{t("ai.offNote")}</p>}
      </div>
      <form id={id} className={own.form} onSubmit={submit} aria-label={t("ai.formLabel")}>
        <div className={own.field}>
          <SegmentedControl
            label={t("ai.which")}
            options={PROVIDERS.map((p) => ({ value: p, label: t(`ai.provider.${p}`) }))}
            value={provider}
            onChange={choose}
          />
          <p className={own.hint}>{t(`ai.providerNote.${provider}`)}</p>
        </div>
        {local && (
          <label className={own.field}>
            <span className={own.label}>{t("ai.address")}</span>
            <input
              className={fieldClass}
              type="url"
              inputMode="url"
              value={baseUrl}
              onChange={(e) => {
                setBaseUrl(e.target.value);
                changed();
              }}
              onBlur={() => relist()}
              placeholder="http://ollama.lan:11434/v1"
            />
            <span className={own.hint}>
              {baseUrl.trim().toLowerCase().startsWith("http://") ? t("ai.httpNote") : t("ai.addressNote")}
            </span>
          </label>
        )}
        {subscription ? (
          <PlanSignIn status={plan} onStatus={setPlan} />
        ) : hasKey && !replacing ? (
          <div className={own.field}>
            <span id={`${id}-key`} className={own.label}>
              {keyLabel}
            </span>
            <div className={own.stored} role="group" aria-labelledby={`${id}-key`}>
              <span>
                <span aria-hidden="true">•••••••• </span>
                {t("ai.keyStored")}
              </span>
              <Button size="small" onClick={() => setReplacing(true)}>
                {t("ai.replaceKey")}
              </Button>
            </div>
            <span className={own.hint}>{keyNote}</span>
          </div>
        ) : (
          <label className={own.field}>
            <span className={own.label}>{keyLabel}</span>
            <input
              className={fieldClass}
              type="password"
              autoComplete="new-password"
              autoFocus={replacing}
              value={key}
              onChange={(e) => {
                setKey(e.target.value);
                changed();
              }}
              onBlur={() => relist()}
              placeholder={keyPlaceholder}
            />
            <span className={own.hint}>{keyNote}</span>
          </label>
        )}
        <label className={own.field}>
          <span className={own.label}>{t("ai.model")}</span>
          {shortList(provider) ? (
            <select
              className={fieldClass}
              value={model}
              onChange={(e) => {
                setModel(e.target.value);
                changed();
              }}
            >
              {settings.models.map((m) => {
                const fit = modelFit(m);
                return (
                  <option key={m.id} value={m.id}>
                    {fit ? t("ai.modelWithFit", { model: m.name, fit }) : m.name}
                  </option>
                );
              })}
            </select>
          ) : (
            <>
              <input
                className={fieldClass}
                list={`${id}-models`}
                value={model}
                onChange={(e) => {
                  setModel(e.target.value);
                  changed();
                }}
                placeholder={local ? "qwen3:8b" : OPENAI_MODEL}
                spellCheck={false}
              />
              <datalist id={`${id}-models`}>
                {listed?.models.map((m) => <option key={m} value={m} />)}
              </datalist>
            </>
          )}
          {note && <span className={own.hint}>{note}</span>}
          {!shortList(provider) && <ModelsLine query={query} listed={listed} />}
        </label>
        {local && (
          <p className={own.hint}>
            {rich("ai.localNote", { tokens: 32_000, setting: <code>OLLAMA_CONTEXT_LENGTH=32768</code> })}
          </p>
        )}
        {error && (
          <p className={sys.error} role="alert">
            {error}
          </p>
        )}
      </form>
      <div className={cx(sys.foot, sys.split)}>
        {/* Outside the form: InlineConfirm is a form of its own; Save reaches the form by its id. */}
        <div className={own.footStart}>
          {settings.has_key && (
            <InlineConfirm
              trigger={t("ai.removeKey")}
              triggerVariant="ghost"
              title={t("ai.removeTitle")}
              consequence={t("ai.removeConsequence")}
              confirmLabel={t("ai.remove")}
              onConfirm={async () => onSaved(await api.removeAiKey())}
              describeError={describeError}
            />
          )}
          <TestLine test={test} />
        </div>
        <div className={sys.actions}>
          <TestButton disabled={!canUse} body={form} onResult={setTest} />
          <Button type="submit" form={id} variant="k" disabled={busy || !canUse}>
            {settings.enabled ? t("ai.save") : t("ai.enable")}
          </Button>
        </div>
      </div>
    </section>
  );
}

/** Whether the models the server offers could be read. */
function ModelsLine({ query, listed }: { query: ModelQuery | null; listed: ModelList | null }) {
  if (!query) return null;
  if (!listed) return <span className={own.hint}>{t("ai.readingModels")}</span>;
  if (listed.error) {
    return <span className={own.hint}>{t("ai.modelsError", { error: listed.error })}</span>;
  }
  if (listed.models.length === 0) return <span className={own.hint}>{t("ai.noModels")}</span>;
  return <span className={own.hint}>{t("ai.models", { count: listed.models.length })}</span>;
}

/** `max` as Claude names it, `Max` as people do. */
function planName(plan: string): string {
  return plan.charAt(0).toUpperCase() + plan.slice(1);
}

/**
 * Claude Code on the server and its sign-in, for a Claude plan (ADR-0222): the command that installs
 * and signs it in until it is, then whom it is signed in as. Asked every 3 s while it waits for the
 * sign-in, then at the page's pace. `onStatus` gets each answer, so the form knows whether AI can run.
 */
function PlanSignIn({
  status,
  onStatus,
}: {
  status: AiSubscriptionStatus | null;
  onStatus: (status: AiSubscriptionStatus) => void;
}) {
  const fetcher = useCallback(
    async (signal: AbortSignal) => {
      const read = await api.aiSubscription(signal);
      onStatus(read);
      return read;
    },
    [onStatus],
  );
  const { data, error } = usePolledData(fetcher, { intervalMs: status?.signed_in ? REFRESH_MS : SIGN_IN_POLL_MS });
  const id = useId();
  return (
    <div className={own.field} role="group" aria-labelledby={id}>
      <span id={id} className={own.label}>
        {t("ai.plan.label")}
      </span>
      {data ? (
        <PlanState status={data} />
      ) : error ? (
        <PlanSteps lead={t("ai.plan.failed", { error: describeError(error) })} command={CLAUDE_LOGIN} />
      ) : (
        <span className={own.hint}>{t("ai.plan.checking")}</span>
      )}
    </div>
  );
}

function PlanState({ status }: { status: AiSubscriptionStatus }) {
  // Older servers in the middle of an update may not say it yet.
  const command = status.login_command || CLAUDE_LOGIN;
  if (status.error) return <PlanSteps lead={t("ai.plan.failed", { error: status.error })} command={command} />;
  if (!status.installed) return <PlanSteps lead={t("ai.plan.notInstalled")} command={command} />;
  if (!status.signed_in) return <PlanSteps lead={t("ai.plan.signedOut")} command={command} />;
  const plan = status.plan ? planName(status.plan) : null;
  const who =
    status.email && plan
      ? t("ai.plan.as", { email: status.email, plan })
      : status.email
        ? t("ai.plan.asEmail", { email: status.email })
        : plan
          ? t("ai.plan.asPlan", { plan })
          : null;
  return (
    <>
      <p className={own.text} role="status">
        <Label tone={status.subscription ? "ok" : "warn"}>{t("ai.plan.signedIn")}</Label>
        {who && ` ${who}`}
        {status.version && <span className={sys.dim}> · {t("ai.plan.version", { version: status.version })}</span>}
      </p>
      {!status.subscription && <p className={own.hint}>{t("ai.plan.console")}</p>}
      <p className={own.hint}>{rich("ai.plan.switch", { command: <code>{logoutCommand(command)}</code> })}</p>
    </>
  );
}

/** What is missing, and the one command that makes it right. */
function PlanSteps({ lead, command }: { lead: string; command: string }) {
  return (
    <>
      <p className={own.text}>{lead}</p>
      <p className={own.hint}>{t("ai.plan.run")}</p>
      <CopySnippet text={command} copyName={t("ai.plan.copy")} label={t("ai.plan.command")} />
      <p className={own.hint}>{t("ai.plan.waiting")}</p>
    </>
  );
}

/** The servers that do not run AI's commands, by what stops them; none is "off" while none accepts. */
function notAccepting(servers: Server[]): [string, Server[]][] {
  const named = (state: ReturnType<typeof aiCommands>) => servers.filter((s) => aiCommands(s) === state);
  const accepted = named("accepted").length;
  const groups: [string, Server[]][] = [
    // With none on, listing every server adds nothing to "none accepts".
    [t("ai.group.off"), accepted === 0 ? [] : named("off")],
    [t("ai.group.unknown"), named("unknown")],
    [t("ai.group.unsupported"), named("unsupported")],
  ];
  return groups.filter(([, list]) => list.length > 0);
}

/**
 * Where each server stands, and AI commands on or off for every server at once (ADR-0173); per site
 * and per server from their pages (ADR-0098).
 */
function AllowCommands() {
  const fetcher = useCallback((signal: AbortSignal) => api.servers(signal), []);
  const { data, refresh } = usePolledData(fetcher);
  const [result, setResult] = useState<{ on: boolean; change: SiteSourcesChange } | null>(null);
  const [open, setOpen] = useState(false);
  const id = useId();
  // Linked from the approval queue: the section shows once the settings are read, after the browser looked for it.
  useEffect(() => {
    if (window.location.hash === `#${AI_COMMANDS_SECTION}`) {
      document.getElementById(AI_COMMANDS_SECTION)?.scrollIntoView?.();
    }
  }, []);
  const servers = data?.servers ?? [];
  const groups = notAccepting(servers);
  const others = groups.reduce((sum, [, list]) => sum + list.length, 0);
  const action = (on: boolean) => (
    <InlineConfirm
      trigger={on ? t("ai.all.onTrigger") : t("ai.all.offTrigger")}
      triggerVariant={on ? "k" : "danger"}
      title={on ? t("ai.all.onTitle") : t("ai.all.offTitle")}
      consequence={on ? t("fleet.siteAi.onConsequence") : t("fleet.siteAi.offConsequence")}
      confirmLabel={on ? t("fleet.siteAi.onConfirm") : t("fleet.siteAi.offConfirm")}
      confirmVariant={on ? "k" : "danger"}
      pendingLabel={t("fleet.siteAi.sending")}
      onConfirm={async () => {
        setResult({ on, change: await api.switchAllAiCommands(on) });
        refresh();
      }}
      describeError={(e) => t("fleet.siteAi.failed", { error: describeError(e) })}
    />
  );
  return (
    <section id={AI_COMMANDS_SECTION} className={sys.card} aria-labelledby={id}>
      <div>
        <h2 id={id} className={sys.title}>
          {t("ai.allowTitle")}
        </h2>
        <p className={sys.note}>{t("ai.allowBody")}</p>
      </div>
      {servers.length > 0 && <Accepting servers={servers} />}
      {open && (
        <div className={own.groups} id={`${id}-others`}>
          <p>{t("ai.allowWhere")}</p>
          {groups.map(([title, list]) => (
            <p key={title}>
              {title}{" "}
              {list.map((server, i) => (
                <Fragment key={server.id}>
                  {i > 0 && ", "}
                  <Link href={serverHref(server.id, "commands")}>{server.hostname}</Link>
                </Fragment>
              ))}
            </p>
          ))}
        </div>
      )}
      {result && <SwitchResult {...result} />}
      {servers.length > 0 && (
        <div className={cx(sys.foot, sys.split)}>
          {others > 0 ? (
            <Button aria-expanded={open} aria-controls={`${id}-others`} onClick={() => setOpen(!open)}>
              {t("ai.seeOthers", { count: others })}
            </Button>
          ) : (
            <span />
          )}
          <div className={sys.actions}>
            {action(false)}
            {action(true)}
          </div>
        </div>
      )}
    </section>
  );
}

/** How many servers run AI's commands now, in words and as a bar. */
function Accepting({ servers }: { servers: Server[] }) {
  const accepted = servers.filter((s) => aiCommands(s) === "accepted").length;
  return (
    <div>
      <p className={own.count}>
        {accepted === 0
          ? t("ai.noneAccepting")
          : rich("ai.accepting", { count: accepted, accepted: <strong>{accepted}</strong>, total: servers.length })}
      </p>
      <div className={sys.meter} aria-hidden="true">
        <span style={{ width: `${(accepted / servers.length) * 100}%` }} />
      </div>
    </div>
  );
}
