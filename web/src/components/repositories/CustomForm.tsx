"use client";

import { useRouter } from "next/navigation";
import { type FormEvent, useState } from "react";

import { Button, ButtonLink, fieldClass } from "@/components/ui/Button";
import { Advanced, Field, FieldGroup, FieldRow, FormActions, FormCard } from "@/components/ui/Form";
import { Banner } from "@/components/ui/PageState";
import { SegmentedControl } from "@/components/ui/SegmentedControl";
import { Switch } from "@/components/ui/Switch";
import { t } from "@/i18n";
import {
  type Customer,
  type Me,
  type MirrorMode,
  type Repository,
  type RepositoryChange,
  type RepositoryDelivery,
  type RepositoryKey,
  api,
  describeError,
} from "@/lib/api";
import { administersEverything, multiCustomer } from "@/lib/me";
import { mirrorProblem, parseAptLine, sourceText, words } from "@/lib/repositories";
import { REPOSITORIES_PATH, addedRepositoryHref } from "@/lib/routes";

import { CustomerField, DeliveryField, KeyCheck, type Login, LoginFields, saveError } from "./fields";
import styles from "./Repositories.module.css";

/**
 * Any apt or dnf repository (ADR-0238), filled by hand; with `existing`,
 * the form changing one. What a mirror copies cannot change, so a mirrored
 * repository only takes another name or login.
 */
export function CustomForm({ me, customers, existing }: { me: Me; customers: Customer[]; existing?: Repository }) {
  const router = useRouter();
  const mirrored = existing?.delivery === "mirror";
  const [family, setFamily] = useState<"apt" | "dnf">(existing?.family ?? "apt");
  const [name, setName] = useState(existing?.name ?? "");
  const [url, setUrl] = useState(existing?.url ?? "");
  const [suite, setSuite] = useState(existing?.suite ?? "");
  const [components, setComponents] = useState(existing?.components.join(" ") ?? "");
  const [architectures, setArchitectures] = useState(existing?.architectures.join(" ") ?? "");
  const [key, setKey] = useState<RepositoryKey | null>(existing?.key ?? null);
  const [trusted, setTrusted] = useState(existing !== undefined);
  const [delivery, setDelivery] = useState<RepositoryDelivery>(existing?.delivery ?? "direct");
  const [mode, setMode] = useState<MirrorMode>("on_demand");
  const [customerId, setCustomerId] = useState(existing?.customer_id ?? (customers.length === 1 ? customers[0]!.id : ""));
  const [needsLogin, setNeedsLogin] = useState(existing?.credentials ?? false);
  const [login, setLogin] = useState<Login>({ username: "", password: "" });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const apt = family === "apt";
  const flat = suite.trim().endsWith("/");
  const source = {
    url: url.trim(),
    suite: apt ? suite.trim() : "",
    components: apt && !flat ? words(components) : [],
    architectures: apt ? words(architectures) : [],
  };
  const problem = mirrored ? null : mirrorProblem(source);
  const through: RepositoryDelivery = problem ? "direct" : delivery;
  const keepsLogin = Boolean(existing?.credentials) && !login.username && !login.password;

  function changeUrl(text: string) {
    const line = apt ? parseAptLine(text) : null;
    setUrl(line?.url ?? text);
    if (!line) return;
    setSuite(line.suite);
    setComponents(line.components.join(" "));
    setArchitectures(line.architectures.join(" "));
  }

  const missing = () => {
    if (!name.trim()) return t("repositories.missing.name");
    if (!/^https?:\/\/[^\s/]/.test(source.url)) return t("repositories.missing.url");
    if (apt && !source.suite) return t("repositories.missing.suite");
    if (apt && !flat && source.components.length === 0) return t("repositories.missing.components");
    if (through === "direct" && !customerId) return t("repositories.missing.customer");
    if (needsLogin && !source.url.startsWith("https://")) return t("repositories.missing.https");
    if (needsLogin && !keepsLogin && !(login.username && login.password)) return t("repositories.missing.login");
    if (!key) return t("repositories.missing.key");
    return trusted ? null : t("repositories.missing.trust");
  };

  async function save({ armored, fingerprint }: RepositoryKey): Promise<string> {
    const signingKey = { armored, fingerprint };
    if (!existing) {
      const added = await api.addRepository({
        delivery: through,
        ...(through === "direct" ? { customer_id: customerId } : { mode: needsLogin ? "on_demand" : mode }),
        name: name.trim(),
        family,
        ...source,
        key: signingKey,
        ...(needsLogin && { credentials: login }),
      });
      return addedRepositoryHref(added.id);
    }
    const change: RepositoryChange = { name: name.trim() };
    if (!mirrored) Object.assign(change, source);
    if (fingerprint !== existing.key.fingerprint || armored !== existing.key.armored) change.key = signingKey;
    if (!needsLogin && existing.credentials) change.credentials = null;
    if (needsLogin && !keepsLogin) change.credentials = login;
    await api.changeRepository(existing.id, change);
    return REPOSITORIES_PATH;
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    const problem = missing();
    setError(problem);
    if (problem || !key) return;
    setBusy(true);
    try {
      router.push(await save(key));
    } catch (e) {
      setError(saveError(e));
      setBusy(false);
    }
  }

  const text = { className: fieldClass, spellCheck: false, autoCapitalize: "none", autoComplete: "off" } as const;
  return (
    <FormCard
      title={existing ? sourceText(existing) : t("repositories.custom.title")}
      description={mirrored ? t("repositories.change.mirrored") : t("repositories.custom.about")}
      onSubmit={submit}
      noValidate
    >
      {!existing && (
        <FieldGroup label={t("repositories.custom.family")}>
          <SegmentedControl
            label={t("repositories.custom.family")}
            options={(["apt", "dnf"] as const).map((value) => ({ value, label: t(`repositories.custom.${value}`) }))}
            value={family}
            onChange={setFamily}
          />
        </FieldGroup>
      )}
      <Field label={t("repositories.form.name")} hint={t("repositories.form.nameHint")}>
        <input className={fieldClass} value={name} onChange={(e) => setName(e.target.value)} maxLength={100} />
      </Field>
      {!mirrored && (
        <>
          <Field label={t("repositories.custom.url")} hint={t(apt ? "repositories.custom.aptHint" : "repositories.custom.dnfHint")}>
            <input {...text} value={url} onChange={(e) => changeUrl(e.target.value)} placeholder="https://packages.example.com/debian" />
          </Field>
          {apt && (
            <FieldRow>
              <Field label={t("repositories.custom.suite")} hint={t("repositories.custom.suiteHint")}>
                <input {...text} value={suite} onChange={(e) => setSuite(e.target.value)} />
              </Field>
              <Field label={t("repositories.custom.components")} hint={t("repositories.custom.componentsHint")}>
                <input {...text} value={components} onChange={(e) => setComponents(e.target.value)} disabled={flat} />
              </Field>
            </FieldRow>
          )}
          <KeyField
            value={key}
            trusted={trusted}
            onTrust={setTrusted}
            onRead={(read) => {
              setKey(read);
              setTrusted(false);
            }}
          />
        </>
      )}
      <Switch
        checked={needsLogin}
        onChange={setNeedsLogin}
        label={t("repositories.custom.login")}
        note={t(existing?.credentials ? "repositories.custom.loginKept" : "repositories.custom.loginNote")}
      />
      {needsLogin && <LoginFields value={login} onChange={setLogin} />}
      {!existing && administersEverything(me) && <DeliveryField value={through} onChange={setDelivery} problem={problem} />}
      {!existing && multiCustomer(me) && through === "direct" && (
        <CustomerField customers={customers} value={customerId} onChange={setCustomerId} />
      )}
      {!existing && through === "mirror" && (
        <FieldGroup
          label={t("repositories.form.mode")}
          hint={t(needsLogin ? "repositories.form.modeLogin" : "repositories.form.modeHint")}
        >
          {!needsLogin && (
            <SegmentedControl
              label={t("repositories.form.mode")}
              options={(["on_demand", "full"] as const).map((value) => ({ value, label: t(`repositories.mode.${value}`) }))}
              value={mode}
              onChange={setMode}
            />
          )}
        </FieldGroup>
      )}
      {apt && !mirrored && (
        <Advanced summary={t("repositories.custom.architectures")} note={t("repositories.form.optional")}>
          <Field label={t("repositories.custom.architectures")} hint={t("repositories.custom.architecturesHint")}>
            <input {...text} value={architectures} onChange={(e) => setArchitectures(e.target.value)} />
          </Field>
        </Advanced>
      )}
      {error && <Banner tone="bad">{error}</Banner>}
      <FormActions>
        <Button variant="k" type="submit" disabled={busy}>
          {busy ? t("repositories.form.saving") : t(existing ? "repositories.change.submit" : "repositories.form.submit")}
        </Button>
        <ButtonLink variant="ghost" href={REPOSITORIES_PATH}>
          {t("repositories.form.cancel")}
        </ButtonLink>
      </FormActions>
    </FormCard>
  );
}

/** The signing key: read from an address or pasted, then shown to be confirmed. `onRead(null)` asks for another one. */
function KeyField({
  value,
  trusted,
  onTrust,
  onRead,
}: {
  value: RepositoryKey | null;
  trusted: boolean;
  onTrust: (trusted: boolean) => void;
  onRead: (key: RepositoryKey | null) => void;
}) {
  const [from, setFrom] = useState<"url" | "armored">("url");
  const [text, setText] = useState("");
  const [reading, setReading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function read() {
    setReading(true);
    setError(null);
    try {
      onRead(await api.readRepositoryKey(from === "url" ? { url: text.trim() } : { armored: text }));
    } catch (e) {
      setError(t("repositories.key.failed", { error: describeError(e) }));
    } finally {
      setReading(false);
    }
  }

  if (value) {
    return (
      <FieldGroup label={t("repositories.key.title")}>
        <KeyCheck
          repositoryKey={value}
          error={null}
          trusted={trusted}
          onTrust={onTrust}
          action={
            <Button size="small" className={styles.docs} onClick={() => onRead(null)}>
              {t("repositories.custom.newKey")}
            </Button>
          }
        >
          {t("repositories.key.compare")}
        </KeyCheck>
      </FieldGroup>
    );
  }
  const change = (next: string) => {
    setText(next);
    setError(null);
  };
  return (
    <FieldGroup label={t("repositories.key.title")}>
      <div className={styles.keyBox}>
        <SegmentedControl
          label={t("repositories.custom.keyFrom")}
          options={[
            { value: "url", label: t("repositories.custom.keyUrl") },
            { value: "armored", label: t("repositories.custom.keyText") },
          ]}
          value={from}
          onChange={(next) => {
            setFrom(next);
            change("");
          }}
        />
        {from === "url" ? (
          <Field label={t("repositories.custom.keyUrlLabel")} hint={t("repositories.custom.keyUrlHint")}>
            <input
              className={fieldClass}
              value={text}
              onChange={(e) => change(e.target.value)}
              placeholder="https://packages.example.com/key.asc"
              autoCapitalize="none"
              autoComplete="off"
              spellCheck={false}
            />
          </Field>
        ) : (
          <Field label={t("repositories.custom.keyTextLabel")}>
            <textarea
              className={fieldClass}
              rows={6}
              value={text}
              onChange={(e) => change(e.target.value)}
              placeholder="-----BEGIN PGP PUBLIC KEY BLOCK-----"
              spellCheck={false}
            />
          </Field>
        )}
        {error && <Banner tone="bad">{error}</Banner>}
        <Button className={styles.docs} disabled={reading || !text.trim()} onClick={() => void read()}>
          {reading ? t("repositories.key.reading") : t("repositories.custom.read")}
        </Button>
      </div>
    </FieldGroup>
  );
}
