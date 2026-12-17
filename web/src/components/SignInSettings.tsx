"use client";

import { type FormEvent, type ReactNode, useCallback, useId, useState } from "react";

import { t } from "@/i18n";
import {
  type GroupMapping,
  type IdentityProvider,
  type IdentityProviderKind,
  type IdentityProviderList,
  type IdentityProviderSettings,
  type IdentityProviderTestResult,
  type LdapSettings,
  type OidcSettings,
  type Role,
  api,
  describeError,
} from "@/lib/api";
import { administersEverything, useMe, useMultiCustomer, useMultiSite } from "@/lib/me";
import { usePolledData } from "@/lib/usePolledData";
import { Switch } from "@/components/ui/Switch";
import { SegmentedControl } from "@/components/ui/SegmentedControl";

import s from "./settings/Access.module.css";
import { loadPlaces } from "./adminParts";
import { apiMessage } from "./apiMessage";
import { type Names, ScopeSelect, describeGrant, scopeOption } from "./UsersAdmin";
import { Button, fieldClass } from "./ui/Button";
import { cx } from "./ui/cx";
import { InlineConfirm } from "./ui/InlineConfirm";
import { Banner, NoPermission, PageHeader } from "./ui/PageState";
import { RowMenu } from "./ui/RowMenu";
import { CopyButton } from "./ui/SecretField";
import { Label } from "./ui/StatusLabel";
import { LoadState } from "./LoadState";

/** `/settings/sign-in/`: global administrators only, like the API (ADR-0145). */
export function SignInSettingsPage() {
  const me = useMe();
  if (!me) return null;
  if (!administersEverything(me)) {
    return <NoPermission title={t("signIn.needAdmin")}>{t("signIn.needAdminBody")}</NoPermission>;
  }
  return <SignIn />;
}

const ROLES: Role[] = ["viewer", "operator", "approver", "administrator"];

const OIDC_DEFAULTS: OidcSettings = {
  kind: "oidc",
  issuer: "",
  client_id: "",
  scopes: "openid profile email groups",
  groups_claim: "groups",
  ca_pem: null,
};

/** Filters of the two usual kinds of directory. */
const PRESETS = {
  openldap: {
    user_filter: "(|(uid={username})(sAMAccountName={username}))",
    group_filter: "(|(member={dn})(uniqueMember={dn})(memberUid={username}))",
    group_name_attribute: "cn",
  },
  ad: {
    user_filter: "(&(objectClass=user)(sAMAccountName={username}))",
    group_filter: "(&(objectClass=group)(member={dn}))",
    group_name_attribute: "cn",
  },
} as const;

const LDAP_DEFAULTS: LdapSettings = {
  kind: "ldap",
  url: "",
  starttls: false,
  ca_pem: null,
  bind_dn: "",
  user_base_dn: "",
  group_base_dn: null,
  nested_groups: true,
  ...PRESETS.openldap,
};

/** The form open in place of the list. */
type Editing = { kind: IdentityProviderKind; provider: IdentityProvider | null } | null;

/**
 * Whether a group's role can be limited to a place: with several customers,
 * or one customer with several sites. A single company with one site maps a
 * group to a role, nothing else (ADR-0145).
 */
function useSeveralPlaces(): boolean {
  const customers = useMultiCustomer();
  const sites = useMultiSite();
  return customers || sites;
}

function SignIn() {
  const fetcher = useCallback((signal: AbortSignal) => api.identityProviders(signal), []);
  const { data, error, refresh } = usePolledData(fetcher);
  const [editing, setEditing] = useState<Editing>(null);
  // The places to pick from, and to name in a test's roles, while a provider is open.
  const severalPlaces = useSeveralPlaces();
  const { data: names } = usePolledData(loadPlaces, { enabled: severalPlaces && editing !== null });

  const add = (
    <span className={s.primaryMenu}>
      <RowMenu
        label={t("signIn.addMenu")}
        trigger={t("signIn.add")}
        size="default"
        items={[
          { label: t("signIn.kind.oidc"), onSelect: () => setEditing({ kind: "oidc", provider: null }) },
          { label: t("signIn.kind.ldap"), onSelect: () => setEditing({ kind: "ldap", provider: null }) },
        ]}
      />
    </span>
  );
  const header = (
    <PageHeader title={t("signIn.title")} sub={<p className={s.lead}>{t("signIn.meta")}</p>} actions={data && add} />
  );
  if (!data) {
    return (
      <div className={s.page}>
        {header}
        <LoadState what={t("signIn.what")} error={error} onRetry={refresh} />
      </div>
    );
  }

  if (editing) {
    // The provider being edited, as the last read has it.
    const current = editing.provider ? (data.providers.find((p) => p.id === editing.provider!.id) ?? null) : null;
    return (
      <div className={s.page}>
        <button type="button" className={s.back} onClick={() => setEditing(null)}>
          <span aria-hidden="true">← </span>
          {t("signIn.title")}
        </button>
        <ProviderForm
          key={editing.provider?.id ?? `new-${editing.kind}`}
          kind={editing.kind}
          provider={current}
          list={data}
          names={names}
          onSaved={(saved) => {
            setEditing({ kind: saved.kind, provider: saved });
            refresh();
          }}
          onCancel={() => setEditing(null)}
        />
        {current && <GroupsEditor key={`groups-${current.id}`} provider={current} names={names} onSaved={refresh} />}
      </div>
    );
  }

  return (
    <div className={s.page}>
      {header}
      <ul className={s.list} aria-label={t("signIn.providers")}>
        {data.providers.length === 0 && <li className={s.empty}>{t("signIn.none")}</li>}
        {data.providers.map((provider) => (
          <ProviderRow
            key={provider.id}
            provider={provider}
            onEdit={() => setEditing({ kind: provider.kind, provider })}
            onChanged={refresh}
          />
        ))}
      </ul>
      <p className={s.aside}>
        <LockIcon />
        <span>{t("signIn.localAdmins", { count: data.local_administrators })}</span>
      </p>
    </div>
  );
}

function KeyIcon() {
  return (
    <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
      <circle cx="8" cy="15" r="4" />
      <path d="m11 12 9-9M17 6l3 3" />
    </svg>
  );
}

function LockIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
      <rect x="5" y="11" width="14" height="10" rx="2" />
      <path d="M8 11V7a4 4 0 0 1 8 0v4" />
    </svg>
  );
}

/** A provider: its name, kind and accounts, the switch that turns it on or off, and its menu. */
function ProviderRow({
  provider,
  onEdit,
  onChanged,
}: {
  provider: IdentityProvider;
  onEdit: () => void;
  onChanged: () => void;
}) {
  const [removing, setRemoving] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // The server tests the provider before turning it on, and says why it refuses.
  async function turn(on: boolean) {
    setBusy(true);
    setError(null);
    try {
      await api.updateIdentityProvider(provider.id, {
        name: provider.name,
        enabled: on,
        secret: null,
        settings: provider.settings,
      });
      onChanged();
    } catch (e) {
      setError(apiMessage(e, 400, 409));
    }
    setBusy(false);
  }

  return (
    <li>
      <div className={s.row}>
        <span className={s.icon}>
          <KeyIcon />
        </span>
        <div className={s.rowMain}>
          <div className={s.rowName}>{provider.name}</div>
          <div className={s.rowSub}>
            {t(`signIn.kind.${provider.kind}`)} · {t("signIn.accounts", { count: provider.accounts })}
          </div>
        </div>
        <div className={s.rowEnd}>
          <Switch
            checked={provider.enabled}
            disabled={busy}
            onChange={(on) => void turn(on)}
            aria-label={t("signIn.turnOn", { name: provider.name })}
          />
          <RowMenu
            label={t("signIn.actionsFor", { name: provider.name })}
            size="default"
            items={[
              { label: t("signIn.edit"), onSelect: onEdit },
              { label: t("signIn.remove"), danger: true, onSelect: () => setRemoving(true) },
            ]}
          />
        </div>
      </div>
      {(removing || error) && (
        <div className={s.rowDetail}>
          {removing && (
            <InlineConfirm
              trigger={t("signIn.remove")}
              title={t("signIn.removeTitle", { name: provider.name })}
              consequence={t("signIn.removeConsequence", { count: provider.accounts })}
              confirmLabel={t("signIn.remove")}
              describeError={describeError}
              onClose={() => setRemoving(false)}
              onConfirm={async () => {
                await api.removeIdentityProvider(provider.id);
                onChanged();
              }}
            />
          )}
          {error && (
            <p className={s.rowError} role="alert">
              {error}
            </p>
          )}
        </div>
      )}
    </li>
  );
}

type TestState = IdentityProviderTestResult | "testing" | null;

function ProviderForm({
  kind,
  provider,
  list,
  names,
  onSaved,
  onCancel,
}: {
  kind: IdentityProviderKind;
  provider: IdentityProvider | null;
  list: IdentityProviderList;
  /** The places, to name those of the test's roles. */
  names: Names | undefined;
  onSaved: (provider: IdentityProvider) => void;
  onCancel: () => void;
}) {
  const titleId = useId();
  const namePlaceholder = kind === "oidc" ? "Keycloak" : t("signIn.ldapNamePlaceholder");
  const [name, setName] = useState(provider?.name ?? "");
  const [settings, setSettings] = useState<IdentityProviderSettings>(
    provider?.settings ?? (kind === "oidc" ? OIDC_DEFAULTS : LDAP_DEFAULTS),
  );
  const [secret, setSecret] = useState("");
  const [person, setPerson] = useState({ username: "", password: "" });
  const [test, setTest] = useState<TestState>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const enabled = provider?.enabled ?? false;

  function changed() {
    setTest(null);
    setError(null);
    setSaved(false);
  }

  function update(patch: Partial<OidcSettings> | Partial<LdapSettings>) {
    setSettings((was) => ({ ...was, ...patch }) as IdentityProviderSettings);
    changed();
  }

  async function runTest(): Promise<boolean> {
    setTest("testing");
    try {
      const withPerson = settings.kind === "ldap" && person.username.trim() !== "";
      const result = await api.testIdentityProvider({
        id: provider?.id,
        secret: secret || null,
        settings,
        ...(withPerson && { username: person.username, password: person.password }),
      });
      setTest(result);
      return result.ok;
    } catch (e) {
      setTest({
        ok: false,
        error: apiMessage(e, 400),
        oidc: null,
        ldap: null,
        roles: [],
      });
      return false;
    }
  }

  async function save(on: boolean) {
    setBusy(true);
    setError(null);
    const body = { name, enabled: on, secret: secret || null, settings };
    try {
      const result = provider
        ? await api.updateIdentityProvider(provider.id, body)
        : await api.createIdentityProvider(body);
      setSecret("");
      // The person tried was only for the test: their password is not kept once the directory is saved.
      setPerson((p) => ({ ...p, password: "" }));
      setSaved(true);
      onSaved(result);
    } catch (e) {
      setError(apiMessage(e, 400, 409));
    }
    setBusy(false);
  }

  /** "Test then turn on": the test first, and the provider saved on only if it passes. */
  async function testThenOn(e: FormEvent) {
    e.preventDefault();
    if (await runTest()) await save(true);
  }

  function submit(e: FormEvent) {
    if (!enabled) return void testThenOn(e);
    e.preventDefault();
    void save(true);
  }

  const secretPlaceholder = provider?.has_secret ? t("signIn.secretSaved") : "";
  const title = provider ? provider.name : kind === "oidc" ? t("signIn.newOidc") : t("signIn.newLdap");
  const secretField = (
    <label className={s.field}>
      {settings.kind === "oidc" ? t("signIn.clientSecret") : t("signIn.bindPassword")}
      <input
        className={fieldClass}
        type="password"
        autoComplete="new-password"
        value={secret}
        placeholder={secretPlaceholder}
        onChange={(e) => {
          setSecret(e.target.value);
          changed();
        }}
      />
      <span className={s.hint}>
        {settings.kind === "oidc" ? t("signIn.clientSecretNote") : t("signIn.bindPasswordNote")}
      </span>
    </label>
  );
  const tryPerson = (
    <fieldset className={s.field}>
      <legend>{t("signIn.tryPerson")}</legend>
      <div className={s.fieldRow}>
        <label className={s.field}>
          {t("auth.username")}
          <input
            className={fieldClass}
            autoComplete="off"
            value={person.username}
            onChange={(e) => {
              setPerson({ ...person, username: e.target.value });
              setTest(null);
            }}
          />
        </label>
        <label className={s.field}>
          {t("auth.password")}
          <input
            className={fieldClass}
            type="password"
            autoComplete="new-password"
            value={person.password}
            onChange={(e) => {
              setPerson({ ...person, password: e.target.value });
              setTest(null);
            }}
          />
        </label>
      </div>
      <span className={s.hint}>{t("signIn.tryPersonNote")}</span>
    </fieldset>
  );
  const testing = test === "testing";

  return (
    <form className={s.form} onSubmit={submit} aria-labelledby={titleId}>
      <h2 id={titleId} className={s.formTitle}>
        {title}
      </h2>
      <label className={s.field}>
        {t("signIn.name")}
        <input
          className={fieldClass}
          value={name}
          required
          maxLength={64}
          placeholder={namePlaceholder}
          onChange={(e) => {
            setName(e.target.value);
            changed();
          }}
        />
        <span className={s.hint}>{t("signIn.nameNote", { name: name.trim() || namePlaceholder })}</span>
      </label>
      {settings.kind === "oidc" ? (
        <OidcFields settings={settings} update={update} list={list} secretField={secretField} />
      ) : (
        <LdapFields settings={settings} update={update} secretField={secretField} tryPerson={tryPerson} />
      )}
      {/* The test on its own, above the form's actions, with what it found. */}
      <div className={s.actions}>
        <Button disabled={testing} onClick={() => void runTest()}>
          {testing ? t("signIn.testing") : t("signIn.test")}
        </Button>
      </div>
      <TestLine test={test} names={names} />
      {error && (
        <p className={s.error} role="alert">
          {error}
        </p>
      )}
      <div className={s.actions}>
        {enabled ? (
          <Button type="submit" variant="k" disabled={busy}>
            {t("signIn.save")}
          </Button>
        ) : (
          <>
            <Button type="submit" variant="k" disabled={busy || testing}>
              {t("signIn.testThenOn")}
            </Button>
            <Button disabled={busy} onClick={() => void save(false)}>
              {t("signIn.saveOff")}
            </Button>
          </>
        )}
        <Button disabled={busy} onClick={onCancel}>
          {t("signIn.cancel")}
        </Button>
        {saved && <span role="status">{t("signIn.saved")}</span>}
      </div>
    </form>
  );
}

/** The dashed fold of a form's rarer fields, with what it holds at its right. */
function AdvancedFold({ note, children }: { note: string; children: ReactNode }) {
  return (
    <details className={s.advanced}>
      <summary>
        <span>
          <span className={s.arrow} aria-hidden="true">
            ▸
          </span>{" "}
          {t("signIn.advanced")}
        </span>
        <span className={s.advancedNote}>{note}</span>
      </summary>
      <div className={s.advancedBody}>{children}</div>
    </details>
  );
}

function OidcFields({
  settings,
  update,
  list,
  secretField,
}: {
  settings: OidcSettings;
  update: (patch: Partial<OidcSettings>) => void;
  list: IdentityProviderList;
  secretField: ReactNode;
}) {
  return (
    <>
      <label className={s.field}>
        {t("signIn.issuer")}
        <input
          className={fieldClass}
          type="url"
          inputMode="url"
          required
          spellCheck={false}
          value={settings.issuer}
          placeholder="https://id.example.com/realms/acme"
          onChange={(e) => update({ issuer: e.target.value })}
        />
        <span className={s.hint}>{t("signIn.issuerNote")}</span>
      </label>
      <label className={s.field}>
        {t("signIn.clientId")}
        <input
          className={fieldClass}
          required
          spellCheck={false}
          value={settings.client_id}
          placeholder="monitorflow"
          onChange={(e) => update({ client_id: e.target.value })}
        />
      </label>
      {secretField}
      <div className={s.field}>
        {t("signIn.redirectUri")}
        <div className={s.copyField}>
          <code>{list.redirect_uri}</code>
          <CopyButton text={list.redirect_uri} name={t("signIn.redirectUri")} />
        </div>
        <span className={s.hint}>{t("signIn.redirectUriNote")}</span>
      </div>
      <AdvancedFold note={t("signIn.oidcAdvancedNote")}>
        <label className={s.field}>
          {t("signIn.groupsClaim")}
          <input
            className={fieldClass}
            spellCheck={false}
            value={settings.groups_claim}
            onChange={(e) => update({ groups_claim: e.target.value })}
          />
          <span className={s.hint}>{t("signIn.groupsClaimNote")}</span>
        </label>
        <label className={s.field}>
          {t("signIn.scopes")}
          <input
            className={fieldClass}
            spellCheck={false}
            value={settings.scopes}
            onChange={(e) => update({ scopes: e.target.value })}
          />
        </label>
        <CaField value={settings.ca_pem} onChange={(ca_pem) => update({ ca_pem })} />
      </AdvancedFold>
    </>
  );
}

function CaField({ value, onChange }: { value: string | null; onChange: (pem: string | null) => void }) {
  return (
    <label className={s.field}>
      {t("signIn.ca")}
      <textarea
        className={fieldClass}
        rows={4}
        spellCheck={false}
        value={value ?? ""}
        placeholder="-----BEGIN CERTIFICATE-----"
        onChange={(e) => onChange(e.target.value.trim() ? e.target.value : null)}
      />
      <span className={s.hint}>{t("signIn.caNote")}</span>
    </label>
  );
}

function LdapFields({
  settings,
  update,
  secretField,
  tryPerson,
}: {
  settings: LdapSettings;
  update: (patch: Partial<LdapSettings>) => void;
  secretField: ReactNode;
  tryPerson: ReactNode;
}) {
  const preset = settings.user_filter === PRESETS.ad.user_filter ? "ad" : "openldap";
  const text = (key: "bind_dn" | "user_base_dn", label: string, placeholder: string, note?: string) => (
    <label className={s.field}>
      {label}
      <input
        className={cx(fieldClass, s.mono)}
        required
        spellCheck={false}
        value={settings[key]}
        placeholder={placeholder}
        onChange={(e) => update({ [key]: e.target.value })}
      />
      {note && <span className={s.hint}>{note}</span>}
    </label>
  );
  return (
    <>
      <fieldset className={s.field}>
        <legend>{t("signIn.preset")}</legend>
        <SegmentedControl
          label={t("signIn.preset")}
          options={(["ad", "openldap"] as const).map((p) => ({ value: p, label: t(`signIn.preset.${p}`) }))}
          value={preset}
          onChange={(p) => update({ ...PRESETS[p] })}
        />
      </fieldset>
      <label className={s.field}>
        {t("signIn.url")}
        <input
          className={cx(fieldClass, s.mono)}
          required
          spellCheck={false}
          value={settings.url}
          placeholder="ldaps://ldap.example.com"
          onChange={(e) => {
            const url = e.target.value;
            // The address says which encryption: ldaps:// is LDAPS, ldap:// needs StartTLS.
            update({ url, starttls: url.trim().toLowerCase().startsWith("ldap://") });
          }}
        />
        <span className={s.hint}>{t("signIn.urlNote")}</span>
      </label>
      {text("bind_dn", t("signIn.bindDn"), "cn=monitorflow,ou=services,dc=example,dc=com", t("signIn.bindDnNote"))}
      {secretField}
      {text("user_base_dn", t("signIn.userBase"), "ou=people,dc=example,dc=com")}
      <AdvancedFold note={t("signIn.ldapAdvancedNote")}>
        <fieldset className={s.field}>
          <legend>{t("signIn.security")}</legend>
          <SegmentedControl
            label={t("signIn.security")}
            options={[
              { value: "ldaps", label: t("signIn.ldaps") },
              { value: "starttls", label: t("signIn.starttls") },
            ]}
            value={settings.starttls ? "starttls" : "ldaps"}
            onChange={(v) =>
              v === "starttls"
                ? update({ starttls: true, url: settings.url.replace(/^ldaps:\/\//i, "ldap://") })
                : update({ starttls: false, url: settings.url.replace(/^ldap:\/\//i, "ldaps://") })
            }
          />
        </fieldset>
        <label className={s.field}>
          {t("signIn.groupBase")}
          <input
            className={cx(fieldClass, s.mono)}
            spellCheck={false}
            value={settings.group_base_dn ?? ""}
            placeholder="ou=groups,dc=example,dc=com"
            onChange={(e) => update({ group_base_dn: e.target.value || null })}
          />
          <span className={s.hint}>{t("signIn.groupBaseNote")}</span>
        </label>
        <Switch checked={settings.nested_groups} onChange={(nested_groups) => update({ nested_groups })} label={t("signIn.nested")} />
        <label className={s.field}>
          {t("signIn.userFilter")}
          <input
            className={cx(fieldClass, s.mono)}
            spellCheck={false}
            value={settings.user_filter}
            onChange={(e) => update({ user_filter: e.target.value })}
          />
        </label>
        <label className={s.field}>
          {t("signIn.groupFilter")}
          <input
            className={cx(fieldClass, s.mono)}
            spellCheck={false}
            value={settings.group_filter}
            onChange={(e) => update({ group_filter: e.target.value })}
          />
        </label>
        <label className={s.field}>
          {t("signIn.groupName")}
          <input
            className={fieldClass}
            spellCheck={false}
            value={settings.group_name_attribute}
            onChange={(e) => update({ group_name_attribute: e.target.value })}
          />
        </label>
        <CaField value={settings.ca_pem} onChange={(ca_pem) => update({ ca_pem })} />
        {tryPerson}
      </AdvancedFold>
    </>
  );
}

function TestLine({ test, names }: { test: TestState; names: Names | undefined }) {
  const multiCustomer = useMultiCustomer();
  if (test === null || test === "testing") return null;
  if (!test.ok) {
    return (
      <p role="alert" className={s.outcome}>
        <span>
          <Label tone="bad">{t("signIn.failing")}</Label> {test.error}
        </span>
      </p>
    );
  }
  const lines: string[] = [];
  if (test.oidc) {
    lines.push(t("signIn.foundOidc", { issuer: test.oidc.issuer, count: test.oidc.keys }));
    lines.push(test.oidc.client_checked ? t("signIn.clientChecked") : t("signIn.publicClient"));
  }
  if (test.ldap) {
    lines.push(test.ldap.active_directory ? t("signIn.foundAd") : t("signIn.foundLdap"));
    if (test.ldap.dn) {
      lines.push(
        test.ldap.groups.length > 0
          ? t("signIn.personGroups", { dn: test.ldap.dn, groups: test.ldap.groups.join(", ") })
          : t("signIn.personNoGroups", { dn: test.ldap.dn }),
      );
      lines.push(
        test.roles.length > 0
          ? t("signIn.wouldBe", { roles: test.roles.map((g) => describeGrant(g, names, multiCustomer)).join(", ") })
          : t("signIn.wouldNot"),
      );
    }
  }
  return (
    <div role="status" className={s.outcome}>
      <span>
        <Label tone="ok">{t("signIn.works")}</Label>
      </span>
      {lines.map((line) => (
        <span key={line} className={s.hint}>
          {line}
        </span>
      ))}
    </div>
  );
}

/** "Groups and roles" of a saved provider, saved as a whole. */
function GroupsEditor({
  provider,
  names,
  onSaved,
}: {
  provider: IdentityProvider;
  /** The places a role can be limited to, once loaded. */
  names: Names | undefined;
  onSaved: () => void;
}) {
  const titleId = useId();
  const severalPlaces = useSeveralPlaces();
  const [rows, setRows] = useState<GroupMapping[]>(provider.mappings);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);

  function edit(index: number, patch: Partial<GroupMapping>) {
    setRows(rows.map((row, i) => (i === index ? { ...row, ...patch } : row)));
    setSaved(false);
    setError(null);
  }

  async function save(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const result = await api.setIdentityProviderGroups(
        provider.id,
        rows.filter((r) => r.group.trim() !== ""),
      );
      setRows(result.mappings);
      setSaved(true);
      onSaved();
    } catch (err) {
      setError(apiMessage(err, 400));
    }
    setBusy(false);
  }

  const scopeOf = (value: string): Pick<GroupMapping, "customer_id" | "site_id"> =>
    value.startsWith("c:")
      ? { customer_id: value.slice(2), site_id: null }
      : value.startsWith("s:")
        ? { customer_id: null, site_id: value.slice(2) }
        : { customer_id: null, site_id: null };

  return (
    <form className={s.card} onSubmit={save} aria-labelledby={titleId}>
      <h2 id={titleId} className={s.formTitle}>
        {t("signIn.groups")}
      </h2>
      <p className={s.hint}>{t("signIn.groupsNote")}</p>
      {rows.length === 0 && <Banner tone="warn">{t("signIn.noGroups")}</Banner>}
      {rows.map((row, index) => (
        <div key={index} className={s.grantLine}>
          <label className={s.field}>
            {t("signIn.group")}
            <input
              className={fieldClass}
              spellCheck={false}
              value={row.group}
              placeholder={t("signIn.groupPlaceholder")}
              onChange={(e) => edit(index, { group: e.target.value })}
            />
          </label>
          <label className={s.field}>
            {t("signIn.role")}
            <select className={fieldClass} value={row.role} onChange={(e) => edit(index, { role: e.target.value as Role })}>
              {ROLES.map((role) => (
                <option key={role} value={role}>
                  {t(`common.role.${role}`)}
                </option>
              ))}
            </select>
          </label>
          {/* One customer with one site: no place to pick (ADR-0145). */}
          {severalPlaces && (
            <ScopeSelect
              label={t("signIn.where")}
              names={names ?? { customers: [], sites: [] }}
              value={scopeOption(row)}
              onChange={(value) => edit(index, scopeOf(value))}
              everything={t("signIn.everything")}
            />
          )}
          <Button onClick={() => setRows(rows.filter((_, i) => i !== index))}>{t("signIn.remove")}</Button>
        </div>
      ))}
      {error && (
        <p className={s.error} role="alert">
          {error}
        </p>
      )}
      <div className={s.actions}>
        <Button type="submit" variant="k" disabled={busy}>
          {t("signIn.saveGroups")}
        </Button>
        <Button
          onClick={() => {
            setRows([...rows, { group: "", role: "viewer", customer_id: null, site_id: null }]);
            setSaved(false);
          }}
        >
          {t("signIn.addGroup")}
        </Button>
        {saved && <span role="status">{t("signIn.saved")}</span>}
      </div>
    </form>
  );
}
