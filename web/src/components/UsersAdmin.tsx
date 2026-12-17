"use client";

import { type FormEvent, type ReactNode, useId, useState } from "react";

import { Button, fieldClass } from "@/components/ui/Button";
import { type PlainKey, t } from "@/i18n";
import { cx } from "@/components/ui/cx";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { Banner, ErrorState, LoadingBlock, PageHeader, StaleBanner } from "@/components/ui/PageState";
import { RowMenu, type RowMenuItem } from "@/components/ui/RowMenu";
import { SecretField } from "@/components/ui/SecretField";
import { SegmentedControl } from "@/components/ui/SegmentedControl";
import { Label } from "@/components/ui/StatusLabel";
import {
  ApiError,
  type Customer,
  type GrantRequest,
  type Me,
  type PasswordLink,
  type Role,
  type RoleGrant,
  type Site,
  type UserAccount,
  api,
  describeError,
  passwordLinkUrl,
} from "@/lib/api";
import { placeLabel } from "@/lib/customers";
import { administersEverything, multiCustomer, useMultiCustomer } from "@/lib/me";
import { usePolledData } from "@/lib/usePolledData";

import { AdminLayout } from "./AdminLayout";
import { loadPlaces } from "./adminParts";
import { apiMessage, sentence } from "./apiMessage";
import s from "./settings/Access.module.css";

/**
 * `/settings/users/` (ADR-0059). Administrators of everything invite users by
 * one-time link, grant and revoke roles, issue password links, and disable
 * or remove accounts. Other administrators see their own account.
 */
export function UsersAdminPage() {
  return (
    <AdminLayout>{(me) => (administersEverything(me) ? <UsersAdmin me={me} /> : <OwnAccount me={me} />)}</AdminLayout>
  );
}

/** The customers and sites to pick from and name. */
export interface Names {
  customers: Customer[];
  sites: Site[];
}

interface Data extends Names {
  users: UserAccount[];
}

async function load(signal: AbortSignal): Promise<Data> {
  const [names, { users }] = await Promise.all([loadPlaces(signal), api.users(signal)]);
  return { ...names, users };
}

/**
 * "administrator · everything", "operator · Acme Hosting", "viewer · Acme ›
 * lyon-office"; without customers (ADR-0104), "operator · all sites" and
 * "viewer · lyon-office".
 */
export function describeGrant(grant: RoleGrant, names: Names | undefined, multiCustomer = true): string {
  return `${t(`common.role.${grant.role}`)} · ${describeScope(grant, names, multiCustomer)}`;
}

function describeScope(
  grant: { customer_id?: string | null; site_id?: string | null },
  names: Names | undefined,
  multiCustomer: boolean,
) {
  if (grant.site_id) {
    const site = names?.sites.find((one) => one.id === grant.site_id);
    return site ? placeLabel(site.customer_name, site.name, multiCustomer) : t("users.aSite");
  }
  if (grant.customer_id) {
    if (!multiCustomer) return t("users.allSites");
    return names?.customers.find((c) => c.id === grant.customer_id)?.name ?? t("users.aCustomer");
  }
  return t("users.everything");
}

const roleReach = (multiCustomer: boolean) =>
  multiCustomer ? t("users.reachCustomers") : t("users.reach");

const ROLES: { role: Role; name: PlainKey; hint: PlainKey }[] = [
  { role: "viewer", name: "users.role.viewer", hint: "users.hint.viewer" },
  { role: "operator", name: "users.role.operator", hint: "users.hint.operator" },
  { role: "approver", name: "users.role.approver", hint: "users.hint.approver" },
  { role: "administrator", name: "users.role.administrator", hint: "users.hint.administrator" },
];

const roleHint = (role: Role) => t(ROLES.find((r) => r.role === role)!.hint);

/** Value of the scope select: `""` for everything, `c:<id>` or `s:<id>`. */
function grantOf(role: Role, scope: string): GrantRequest {
  if (scope.startsWith("c:")) return { role, customer_id: scope.slice(2) };
  if (scope.startsWith("s:")) return { role, site_id: scope.slice(2) };
  return { role };
}

/** The scope select's value for what `grant` covers. */
export function scopeOption(grant: { customer_id?: string | null; site_id?: string | null }): string {
  return grant.site_id ? `s:${grant.site_id}` : grant.customer_id ? `c:${grant.customer_id}` : "";
}

function toRequest(grant: RoleGrant): GrantRequest {
  return grantOf(grant.role, scopeOption(grant));
}

/** The first letter of a name, for its round avatar. */
export function initial(name: string): string {
  return [...name.trim()][0]?.toUpperCase() ?? "?";
}

/** Where a role applies: everything, a customer or a site (only sites for a single company, ADR-0104). */
export function ScopeSelect({
  label,
  names,
  value,
  onChange,
  everything = t("users.everythingOption"),
}: {
  label: string;
  names: Names;
  value: string;
  onChange: (scope: string) => void;
  /** The first choice's words. */
  everything?: string;
}) {
  const multiCustomer = useMultiCustomer();
  const siteOption = (site: Site) => (
    <option key={site.id} value={`s:${site.id}`}>
      {t("users.siteOption", { name: site.name })}
    </option>
  );
  return (
    <label className={s.field}>
      {label}
      <select className={fieldClass} value={value} onChange={(e) => onChange(e.target.value)}>
        <option value="">{everything}</option>
        {!multiCustomer && names.sites.map(siteOption)}
        {multiCustomer &&
          names.customers.map((customer) => (
            <optgroup key={customer.id} label={customer.name}>
              <option value={`c:${customer.id}`}>{t("users.allOf", { name: customer.name })}</option>
              {names.sites.filter((site) => site.customer_id === customer.id).map(siteOption)}
            </optgroup>
          ))}
      </select>
    </label>
  );
}

/** Up to this many sites, a single company picks the scope on a segmented control. */
const FEW_SITES = 4;

/**
 * Role and scope, shared by the invitation and "Add a role": the role on a
 * segmented control with what it allows under it, the scope on one too
 * when there are only a few sites, a select otherwise.
 */
function GrantFields({
  names,
  role,
  scope,
  onRole,
  onScope,
}: {
  names: Names;
  role: Role;
  scope: string;
  onRole: (role: Role) => void;
  onScope: (scope: string) => void;
}) {
  const multiCustomer = useMultiCustomer();
  const few = !multiCustomer && names.sites.length <= FEW_SITES;
  return (
    <>
      <fieldset className={s.field}>
        <legend>{t("users.roleField")}</legend>
        <SegmentedControl
          label={t("users.roleField")}
          options={ROLES.map((r) => ({ value: r.role, label: t(r.name) }))}
          value={role}
          onChange={onRole}
        />
        <p className={s.hint}>{roleHint(role)}</p>
      </fieldset>
      {few ? (
        <fieldset className={s.field}>
          <legend>{t("users.onField")}</legend>
          <SegmentedControl
            label={t("users.onField")}
            options={[
              { value: "all", label: t("users.everythingOption") },
              ...names.sites.map((site) => ({ value: `s:${site.id}`, label: site.name })),
            ]}
            value={scope || "all"}
            onChange={(value) => onScope(value === "all" ? "" : value)}
          />
        </fieldset>
      ) : (
        <ScopeSelect label={t("users.onField")} names={names} value={scope} onChange={onScope} />
      )}
    </>
  );
}

/** A password link just issued, with what to do with it. */
function LinkPanel({ username, link, invite }: { username: string; link: PasswordLink; invite: boolean }) {
  return (
    <>
      <SecretField
        label={invite ? t("users.invitationLink", { username }) : t("users.passwordLink", { username })}
        value={passwordLinkUrl(link)}
        copyName={t("users.copyLink")}
      />
      <p className={s.hint}>
        {invite ? t("users.sendInvitation", { username }) : t("users.sendPasswordLink", { username })}
      </p>
    </>
  );
}

/** A form on its own, under "← Users and roles", as the mockup's full-page forms. */
function FormView({ onBack, children }: { onBack: () => void; children: ReactNode }) {
  return (
    <div className={s.page}>
      <button type="button" className={s.back} onClick={onBack}>
        <span aria-hidden="true">← </span>
        {t("settings.users.label")}
      </button>
      {children}
    </div>
  );
}

function InviteForm({ names, onInvited, onBack }: { names: Names; onInvited: () => void; onBack: () => void }) {
  const titleId = useId();
  const [username, setUsername] = useState("");
  const [role, setRole] = useState<Role>("viewer");
  const [scope, setScope] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [invited, setInvited] = useState<{ username: string; link: PasswordLink } | null>(null);

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const { user, link } = await api.inviteUser(username.trim(), grantOf(role, scope));
      setInvited({ username: user.username, link });
      setUsername("");
      onInvited();
    } catch (e) {
      setError(
        e instanceof ApiError && (e.status === 409 || e.status === 400)
          ? sentence(e.message)
          : t("users.inviteFailed", { error: describeError(e) }),
      );
    } finally {
      setBusy(false);
    }
  }

  if (invited) {
    return (
      <FormView onBack={onBack}>
        <section className={s.form} aria-labelledby={titleId}>
          <h2 id={titleId} className={s.formTitle}>
            {t("users.inviteTitle")}
          </h2>
          <LinkPanel username={invited.username} link={invited.link} invite />
          <div className={s.actions}>
            <Button variant="k" onClick={onBack}>
              {t("users.done")}
            </Button>
            <Button onClick={() => setInvited(null)}>{t("users.inviteAnother")}</Button>
          </div>
        </section>
      </FormView>
    );
  }

  return (
    <FormView onBack={onBack}>
      <form className={s.form} onSubmit={submit} aria-labelledby={titleId}>
        <h2 id={titleId} className={s.formTitle}>
          {t("users.inviteTitle")}
        </h2>
        <label className={s.field}>
          {t("users.username")}
          <input
            className={fieldClass}
            value={username}
            onChange={(e) => setUsername(e.target.value)}
            placeholder={t("users.usernamePlaceholder")}
            autoCapitalize="none"
            spellCheck={false}
            required
          />
        </label>
        <GrantFields names={names} role={role} scope={scope} onRole={setRole} onScope={setScope} />
        {error && (
          <p className={s.error} role="alert">
            {error}
          </p>
        )}
        <div className={s.actions}>
          <Button variant="k" type="submit" disabled={busy || username.trim() === ""}>
            {busy ? t("users.creating") : t("users.createLink")}
          </Button>
          <Button onClick={onBack}>{t("users.cancel")}</Button>
        </div>
      </form>
    </FormView>
  );
}

function AddRole({ user, names, onDone, onBack }: { user: UserAccount; names: Names; onDone: () => void; onBack: () => void }) {
  const titleId = useId();
  const [role, setRole] = useState<Role>("viewer");
  const [scope, setScope] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await api.grantRole(user.id, grantOf(role, scope));
      onDone();
    } catch (e) {
      setError(describeError(e));
      setBusy(false);
    }
  }

  return (
    <FormView onBack={onBack}>
      <form className={s.form} onSubmit={submit} aria-labelledby={titleId}>
        <h2 id={titleId} className={s.formTitle}>
          {t("users.addRoleTo", { username: user.username })}
        </h2>
        <GrantFields names={names} role={role} scope={scope} onRole={setRole} onScope={setScope} />
        {error && (
          <p className={s.error} role="alert">
            {error}
          </p>
        )}
        <div className={s.actions}>
          <Button variant="k" type="submit" disabled={busy}>
            {t("users.add")}
          </Button>
          <Button onClick={onBack}>{t("users.cancel")}</Button>
        </div>
      </form>
    </FormView>
  );
}

/** The page shown: the list, or one of its forms on its own. */
type View = { kind: "list" } | { kind: "invite" } | { kind: "role"; userId: string };

/** What is open under a row. */
type Open = { id: string; kind: "link"; link: PasswordLink } | { id: string; kind: "remove" };

/** The grey line under a name: how the person signs in, or where their invitation stands. */
function accountLine(user: UserAccount, me: Me): string {
  if (user.provider) return t("users.rolesByGroups", { name: user.provider.name });
  if (user.state === "invited") return user.link_expires_at ? t("users.notOpened") : t("users.expired");
  return user.id === me.id ? t("users.signedInNow") : t("users.localAccount");
}

/** The roles at the right of a row, one pill each. */
function RolePills({ roles, names, me }: { roles: RoleGrant[]; names: Names | undefined; me: Me }) {
  if (roles.length === 0) return <span className={s.rowSub}>{t("users.noRoleSeesNothing")}</span>;
  return (
    <>
      {roles.map((grant) => {
        const text = describeGrant(grant, names, multiCustomer(me));
        return (
          <span key={text} className={s.pill}>
            {text.charAt(0).toUpperCase() + text.slice(1)}
          </span>
        );
      })}
    </>
  );
}

export function UsersAdmin({ me }: { me: Me }) {
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(load);
  const [view, setView] = useState<View>({ kind: "list" });
  const [open, setOpen] = useState<Open | null>(null);
  const [rowError, setRowError] = useState<{ id: string; text: string } | null>(null);
  const back = () => setView({ kind: "list" });

  async function act(user: UserAccount, action: () => Promise<unknown>) {
    setRowError(null);
    try {
      await action();
      refresh();
    } catch (e) {
      setRowError({
        id: user.id,
        text: e instanceof ApiError && e.status === 409 ? sentence(e.message) : describeError(e),
      });
    }
  }

  async function issueLink(user: UserAccount) {
    await act(user, async () => setOpen({ id: user.id, kind: "link", link: await api.passwordLink(user.id) }));
  }

  if (data && view.kind === "invite") {
    return <InviteForm names={data} onInvited={refresh} onBack={back} />;
  }
  const roleFor = view.kind === "role" ? data?.users.find((u) => u.id === view.userId) : undefined;
  if (data && roleFor) {
    return (
      <AddRole
        user={roleFor}
        names={data}
        onBack={back}
        onDone={() => {
          back();
          refresh();
        }}
      />
    );
  }

  function menu(user: UserAccount): RowMenuItem[] {
    const items: RowMenuItem[] = [];
    // A provider's account follows its groups (ADR-0145).
    if (!user.provider) {
      items.push({ label: t("users.addRole"), onSelect: () => setView({ kind: "role", userId: user.id }) });
      for (const grant of user.roles) {
        const text = describeGrant(grant, data, multiCustomer(me));
        items.push({
          label: t("users.revokeItem", { grant: text }),
          onSelect: () => void act(user, () => api.revokeRole(user.id, toRequest(grant))),
        });
      }
    }
    if (user.state !== "disabled" && user.id !== me.id && !user.provider) {
      items.push({
        label: user.state === "invited" ? t("users.newInvitation") : t("users.resetPassword"),
        onSelect: () => void issueLink(user),
      });
    }
    if (user.id !== me.id) {
      items.push(
        user.state === "disabled"
          ? { label: t("users.enable"), onSelect: () => void act(user, () => api.setUserDisabled(user.id, false)) }
          : { label: t("users.disable"), onSelect: () => void act(user, () => api.setUserDisabled(user.id, true)) },
        { label: t("users.remove"), danger: true, onSelect: () => setOpen({ id: user.id, kind: "remove" }) },
      );
    }
    return items;
  }

  return (
    <div className={s.page}>
      <PageHeader
        title={t("users.title")}
        sub={<p className={s.lead}>{roleReach(multiCustomer(me))}</p>}
        actions={
          data && (
            <Button variant="k" onClick={() => setView({ kind: "invite" })}>
              {t("users.inviteButton")}
            </Button>
          )
        }
      />
      {stale && updatedAt && (
        <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />
      )}
      {!data && error ? <ErrorState what={t("users.what")} error={describeError(error)} onRetry={refresh} /> : null}
      {!data && !error && <LoadingBlock label={t("users.loading")} />}
      {data && (
        <ul className={s.list} aria-label={t("users.tableLabel")}>
          {data.users.map((user) => {
            const items = menu(user);
            const opened = open?.id === user.id ? open : null;
            return (
              <li key={user.id}>
                <div className={cx(s.row, user.state === "disabled" && s.rowMuted)}>
                  <span className={s.avatar} aria-hidden="true">
                    {initial(user.username)}
                  </span>
                  <div className={s.rowMain}>
                    <div className={s.rowName}>
                      {user.username}
                      {user.id === me.id && <span className={s.tag}>{t("users.you")}</span>}
                      {user.state === "invited" && <Label tone="warn">{t("users.invited")}</Label>}
                      {user.state === "disabled" && <Label tone="neutral">{t("users.disabled")}</Label>}
                    </div>
                    <div className={s.rowSub}>{accountLine(user, me)}</div>
                  </div>
                  <div className={s.rowEnd}>
                    <RolePills roles={user.roles} names={data} me={me} />
                    {items.length > 0 && (
                      <RowMenu label={t("users.actionsFor", { username: user.username })} items={items} size="default" />
                    )}
                  </div>
                </div>
                {(opened || rowError?.id === user.id) && (
                  <div className={s.rowDetail}>
                    {opened?.kind === "link" && (
                      <LinkPanel username={user.username} link={opened.link} invite={user.state === "invited"} />
                    )}
                    {opened?.kind === "remove" && (
                      <InlineConfirm
                        trigger={t("users.remove")}
                        title={t("users.removeTitle", { username: user.username })}
                        consequence={t("users.removeConsequence")}
                        confirmLabel={t("users.removeConfirm")}
                        pendingLabel={t("users.removing")}
                        describeError={(e) => apiMessage(e, 409)}
                        onClose={() => setOpen(null)}
                        onConfirm={async () => {
                          await api.removeUser(user.id);
                          refresh();
                        }}
                      />
                    )}
                    {rowError?.id === user.id && (
                      <p className={s.rowError} role="alert">
                        {rowError.text}
                      </p>
                    )}
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

/** What an administrator of a customer or site sees: their own account. */
function OwnAccount({ me }: { me: Me }) {
  const { data } = usePolledData(loadPlaces);
  return (
    <div className={s.page}>
      <PageHeader title={t("users.title")} sub={<p className={s.lead}>{roleReach(multiCustomer(me))}</p>} />
      <ul className={s.list} aria-label={t("users.tableLabel")}>
        <li>
          <div className={s.row}>
            <span className={s.avatar} aria-hidden="true">
              {initial(me.username)}
            </span>
            <div className={s.rowMain}>
              <div className={s.rowName}>
                {me.username}
                <span className={s.tag}>{t("users.you")}</span>
              </div>
              <div className={s.rowSub}>{t("users.signedInNow")}</div>
            </div>
            <div className={s.rowEnd}>
              {me.roles.length === 0 ? (
                <span className={s.rowSub}>{t("users.noRole")}</span>
              ) : (
                <RolePills roles={me.roles} names={data} me={me} />
              )}
            </div>
          </div>
        </li>
      </ul>
      <Banner tone="info">{t("users.onlyGlobal")}</Banner>
    </div>
  );
}
