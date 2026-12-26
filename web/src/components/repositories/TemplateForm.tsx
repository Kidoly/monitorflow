"use client";

import { useRouter } from "next/navigation";
import { type FormEvent, useEffect, useState } from "react";

import { Button, ButtonLink, fieldClass } from "@/components/ui/Button";
import { Advanced, Field, FieldGroup, FormActions, FormCard } from "@/components/ui/Form";
import { Banner } from "@/components/ui/PageState";
import { SegmentedControl } from "@/components/ui/SegmentedControl";
import { t } from "@/i18n";
import { type Customer, type Me, type RepositoryDelivery, type RepositoryKey, api, describeError, isAbortError } from "@/lib/api";
import { administersEverything, multiCustomer } from "@/lib/me";
import {
  ARCHITECTURES,
  type Architecture,
  type Product,
  alsoServes,
  defaultName,
  localized,
  mirrorProblem,
  releasesOf,
  sourceOf,
  sourceText,
  templatesFor,
  versionName,
} from "@/lib/repositories";
import { REPOSITORIES_PATH, addedRepositoryHref } from "@/lib/routes";

import { CustomerField, DeliveryField, KeyCheck, type Login, LoginFields, saveError } from "./fields";

/** The key of the template `key`, read again at each `attempt`; both null while it is being read. */
function useTemplateKey(key: string | undefined): { value: RepositoryKey | null; error: string | null; retry: () => void } {
  const [attempt, setAttempt] = useState(0);
  const [read, setRead] = useState<{ of: string; value: RepositoryKey | null; error: string | null } | null>(null);
  const of = `${key} ${attempt}`;
  useEffect(() => {
    if (!key) return;
    const controller = new AbortController();
    api.readRepositoryKey({ template: key }, controller.signal).then(
      (value) => setRead({ of, value, error: null }),
      (e: unknown) => !isAbortError(e) && setRead({ of, value: null, error: describeError(e) }),
    );
    return () => controller.abort();
  }, [key, of]);
  const current = read?.of === of ? read : null;
  return { value: current?.value ?? null, error: current?.error ?? null, retry: () => setAttempt((n) => n + 1) };
}

/**
 * Adding a vendor's repository: the person says which distribution their
 * servers run, MonitorFlow fills the rest and reads the key for them to
 * confirm (ADR-0238).
 */
export function TemplateForm({ me, product, customers }: { me: Me; product: Product; customers: Customer[] }) {
  const router = useRouter();
  const releases = releasesOf(product);
  const [releaseId, setReleaseId] = useState(releases.length === 1 ? releases[0]!.id : "");
  const [templateKey, setTemplateKey] = useState("");
  const [delivery, setDelivery] = useState<RepositoryDelivery>("direct");
  const [architecture, setArchitecture] = useState<Architecture>("x86_64");
  const [ownName, setOwnName] = useState<string | null>(null);
  const [customerId, setCustomerId] = useState(customers.length === 1 ? customers[0]!.id : "");
  const [login, setLogin] = useState<Login>({ username: "", password: "" });
  const [trusted, setTrusted] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const templates = templatesFor(product, releaseId);
  const template = templates.length === 1 ? templates[0] : templates.find((x) => x.key === templateKey);
  const release = template?.releases.find((r) => r.id === releaseId);
  const key = useTemplateKey(template?.key);
  const problem = release ? mirrorProblem({ url: "", suite: release.suite }) : null;
  const through: RepositoryDelivery = problem ? "direct" : delivery;
  const source = template && release && sourceOf(template, release, through, architecture);
  const name = ownName ?? (template && release ? defaultName(product, template, release, through) : "");
  const also = template && release && through === "direct" ? alsoServes(template, release) : [];

  const missing = () => {
    if (!releaseId) return t("repositories.missing.distribution");
    if (!template) return t("repositories.missing.version");
    if (through === "direct" && !customerId) return t("repositories.missing.customer");
    if (template.credentials && !(login.username && login.password)) return t("repositories.missing.login");
    if (!name.trim()) return t("repositories.missing.name");
    if (!key.value) return t("repositories.missing.key");
    return trusted === key.value.fingerprint ? null : t("repositories.missing.trust");
  };

  async function submit(event: FormEvent) {
    event.preventDefault();
    const problem = missing();
    setError(problem);
    if (problem || !template || !source || !key.value) return;
    setBusy(true);
    try {
      const { armored, fingerprint } = key.value;
      const added = await api.addRepository({
        delivery: through,
        ...(through === "direct" && { customer_id: customerId }),
        name: name.trim(),
        family: template.family,
        ...source,
        key: { armored, fingerprint },
        ...(template.credentials && { credentials: login }),
        template: template.key,
      });
      router.push(addedRepositoryHref(added.id));
    } catch (e) {
      setError(saveError(e));
      setBusy(false);
    }
  }

  return (
    <FormCard title={product.name} description={product.about} onSubmit={submit} noValidate>
      <Field
        label={t("repositories.form.distribution")}
        hint={also.length > 0 ? t("repositories.form.alsoServes", { names: also.map((r) => r.name).join(", ") }) : undefined}
      >
        <select className={fieldClass} value={releaseId} onChange={(e) => setReleaseId(e.target.value)}>
          {releases.length > 1 && <option value="">{t("repositories.form.chooseDistribution")}</option>}
          {releases.map((r) => (
            <option key={r.id} value={r.id}>
              {r.name}
            </option>
          ))}
        </select>
      </Field>
      {templates.length > 1 && (
        <Field label={t("repositories.form.version")}>
          <select className={fieldClass} value={template?.key ?? ""} onChange={(e) => setTemplateKey(e.target.value)}>
            <option value="">{t("repositories.form.chooseVersion")}</option>
            {templates.map((x) => (
              <option key={x.key} value={x.key}>
                {versionName(x)}
              </option>
            ))}
          </select>
        </Field>
      )}
      {template && release && source && (
        <>
          {template.note && <Banner tone="info">{localized(template.note)}</Banner>}
          {administersEverything(me) && (
            <DeliveryField value={through} onChange={setDelivery} vendor={template.vendor} problem={problem} />
          )}
          {multiCustomer(me) && through === "direct" && (
            <CustomerField customers={customers} value={customerId} onChange={setCustomerId} />
          )}
          {template.credentials && <LoginFields value={login} onChange={setLogin} />}
          <FieldGroup label={t("repositories.key.title")}>
            <KeyCheck
              repositoryKey={key.value}
              error={key.error}
              onRetry={key.retry}
              trusted={trusted === template.fingerprint}
              onTrust={(on) => setTrusted(on ? template.fingerprint : null)}
              docs={{ href: template.docs, vendor: template.vendor }}
            >
              {t(template.fingerprint_published ? "repositories.key.published" : "repositories.key.notPublished", {
                vendor: template.vendor,
              })}
            </KeyCheck>
          </FieldGroup>
          <Advanced summary={t("repositories.form.details")}>
            <Field label={t("repositories.form.name")} hint={t("repositories.form.nameHint")}>
              <input className={fieldClass} value={name} onChange={(e) => setOwnName(e.target.value)} maxLength={100} />
            </Field>
            {template.family === "dnf" && through === "mirror" && (
              <FieldGroup label={t("repositories.form.architecture")}>
                <SegmentedControl
                  label={t("repositories.form.architecture")}
                  options={ARCHITECTURES.map((value) => ({ value, label: value }))}
                  value={architecture}
                  onChange={setArchitecture}
                />
              </FieldGroup>
            )}
            <FieldGroup label={t("repositories.form.source")} hint={sourceText(source)}>
              {null}
            </FieldGroup>
          </Advanced>
        </>
      )}
      {error && <Banner tone="bad">{error}</Banner>}
      <FormActions>
        <Button variant="k" type="submit" disabled={busy}>
          {busy ? t("repositories.form.saving") : t("repositories.form.submit")}
        </Button>
        <ButtonLink variant="ghost" href={REPOSITORIES_PATH}>
          {t("repositories.form.cancel")}
        </ButtonLink>
      </FormActions>
    </FormCard>
  );
}
