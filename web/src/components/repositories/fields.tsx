"use client";

import type { ReactNode } from "react";

import { Button, ButtonLink, fieldClass } from "@/components/ui/Button";
import { type Choice, ChoiceTiles } from "@/components/ui/ChoiceTiles";
import { Field, FieldGroup, FieldRow } from "@/components/ui/Form";
import { Banner, NoPermission, SkeletonLines } from "@/components/ui/PageState";
import { Switch } from "@/components/ui/Switch";
import { t } from "@/i18n";
import { ApiError, type Customer, type RepositoryDelivery, type RepositoryKey, describeError } from "@/lib/api";
import { multiCustomer, useMe } from "@/lib/me";
import { fingerprintText } from "@/lib/repositories";

import styles from "./Repositories.module.css";

/** Why saving a repository failed, in the person's language when it can be told. */
export function saveError(e: unknown): string {
  return e instanceof ApiError && e.code === "name_taken"
    ? t("repositories.form.taken")
    : t("repositories.form.failed", { error: describeError(e) });
}

/** What those who administer no customer see instead of the pages of repositories. */
export function NoRepositories() {
  return (
    <NoPermission title={t("repositories.role.title")}>
      {t(multiCustomer(useMe()) ? "repositories.role.text" : "repositories.role.allSites")}
    </NoPermission>
  );
}

/**
 * The key the central server read, with its fingerprint, always shown and
 * confirmed by the person before anything is saved (ADR-0238). `children`
 * says what to compare it with.
 */
export function KeyCheck({
  repositoryKey,
  error,
  onRetry,
  trusted,
  onTrust,
  docs,
  action,
  children,
}: {
  /** Null while it is being read. */
  repositoryKey: RepositoryKey | null;
  error: string | null;
  onRetry?: () => void;
  trusted: boolean;
  onTrust: (trusted: boolean) => void;
  docs?: { href: string; vendor: string };
  /** A button under the key, to read another one. */
  action?: ReactNode;
  children: ReactNode;
}) {
  if (error) {
    return (
      <Banner tone="bad">
        <p className={styles.keyLine}>{t("repositories.key.failed", { error })}</p>
        <Button size="small" className={styles.retry} onClick={onRetry}>
          {t("repositories.key.retry")}
        </Button>
      </Banner>
    );
  }
  if (!repositoryKey) return <SkeletonLines label={t("repositories.key.reading")} />;
  return (
    <div className={styles.keyBox}>
      <span className={styles.keyOwner}>{repositoryKey.user_ids[0]}</span>
      <span className={styles.keyFingerprint} aria-label={t("repositories.key.fingerprint")} role="group">
        {fingerprintText(repositoryKey.fingerprint)}
      </span>
      <p className={styles.keyLine}>{children}</p>
      {docs && (
        <ButtonLink size="small" href={docs.href} target="_blank" rel="noreferrer" className={styles.docs}>
          {t("repositories.key.docs", { vendor: docs.vendor })}
        </ButtonLink>
      )}
      {action}
      <Switch checked={trusted} onChange={onTrust} label={t("repositories.key.trust")} note={t("repositories.key.trustNote")} />
    </div>
  );
}

/** Direct or through the mirror, each in a sentence; `problem` is why a mirror cannot copy it. */
export function DeliveryField({
  value,
  onChange,
  vendor,
  problem,
}: {
  value: RepositoryDelivery;
  onChange: (value: RepositoryDelivery) => void;
  vendor?: string;
  problem: "flat" | "variables" | null;
}) {
  const options: Choice<RepositoryDelivery>[] = [
    {
      value: "direct",
      label: t("repositories.form.direct"),
      note: vendor ? t("repositories.form.directHelp", { vendor }) : t("repositories.form.directHelpOther"),
    },
    {
      value: "mirror",
      label: t("repositories.form.mirror"),
      note: problem ? t(`repositories.form.${problem}`) : t("repositories.form.mirrorHelp"),
      disabled: problem !== null,
    },
  ];
  return (
    <FieldGroup label={t("repositories.form.delivery")}>
      <ChoiceTiles label={t("repositories.form.delivery")} options={options} value={value} onChange={onChange} columns={2} />
    </FieldGroup>
  );
}

/** Whose servers a direct repository is for; only shown with several customers. */
export function CustomerField({ customers, value, onChange }: { customers: Customer[]; value: string; onChange: (id: string) => void }) {
  return (
    <Field label={t("repositories.form.customer")} hint={t("repositories.form.customerHint")}>
      <select className={fieldClass} value={value} onChange={(e) => onChange(e.target.value)}>
        <option value="">{t("repositories.form.chooseCustomer")}</option>
        {customers.map((c) => (
          <option key={c.id} value={c.id}>
            {c.name}
          </option>
        ))}
      </select>
    </Field>
  );
}

export interface Login {
  username: string;
  password: string;
}

export function LoginFields({ value, onChange }: { value: Login; onChange: (login: Login) => void }) {
  return (
    <FieldRow>
      <Field label={t("repositories.form.username")}>
        <input
          className={fieldClass}
          value={value.username}
          onChange={(e) => onChange({ ...value, username: e.target.value })}
          autoComplete="off"
          autoCapitalize="none"
          spellCheck={false}
        />
      </Field>
      <Field label={t("repositories.form.password")}>
        <input
          className={fieldClass}
          type="password"
          value={value.password}
          onChange={(e) => onChange({ ...value, password: e.target.value })}
          autoComplete="new-password"
        />
      </Field>
    </FieldRow>
  );
}
