"use client";

import Link from "next/link";
import { type FormEvent, type ReactNode, type RefObject, useEffect, useId, useRef, useState } from "react";

import { Button, ButtonLink, fieldClass } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { type Column, DataTable } from "@/components/ui/DataTable";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { Banner, EmptyState, ErrorState, NoPermission, PageHeader, StaleBanner } from "@/components/ui/PageState";
import { CopyButton, SecretField } from "@/components/ui/SecretField";
import { Label, StatusLabel } from "@/components/ui/StatusLabel";
import { Switch } from "@/components/ui/Switch";
import { SegmentedControl } from "@/components/ui/SegmentedControl";
import { rich, t } from "@/i18n";
import {
  type AgentInstall,
  type CreatedInstallKey,
  type CreatedToken,
  type EnrollmentToken,
  type InstallKey,
  type InstallSource,
  type Me,
  type PublicAddress,
  type Site,
  type TokenRole,
  api,
  describeError,
} from "@/lib/api";
import { formatWhen } from "@/lib/clock";
import {
  type Command,
  type InstallTarget,
  NO_TOOLS,
  SOURCES,
  type ToolAccess,
  type ToolChoices,
  isSafeUrl,
  isServerAddress,
  sourceWord,
  linuxInstallCommand,
  relayInstallCommand,
  windowsInstallCommand,
} from "@/lib/install";
import { placeLabel } from "@/lib/customers";
import { administersCustomer, administersEverything, multiCustomer } from "@/lib/me";
import { usePolledData } from "@/lib/usePolledData";

import { AdminLayout } from "./AdminLayout";
import { SERVER_UPDATE_PATH, SITES_PATH } from "@/lib/routes";
import styles from "./AdminPages.module.css";
import { CopySnippet } from "./adminParts";
import { DAY, InstallKeyTable, PendingHosts, VALIDITY, createdCell, expiresCell } from "./InstallKeys";
import o from "./Onboarding.module.css";

/** Validity choices; the API takes 60 s to 7 days. */
const TTLS = [
  [900, "install.ttl.15m"],
  [3600, "install.ttl.1h"],
  [86_400, "install.ttl.1d"],
  [604_800, "install.ttl.7d"],
] as const;

const roleWord = (role: TokenRole) => t(`install.role.${role}`);

type Os = "linux" | "windows";

const OS_NAMES: Record<Os, string> = { linux: "Linux", windows: "Windows" };

/**
 * `/settings/add-servers/`: the site's reusable install command first, with hosts
 * waiting for approval (ADR-0073) and the commands still working; single-use
 * tokens and the default source under Advanced options (ADR-0029).
 */
export function TokensAdminPage() {
  return <AdminLayout>{(me) => <TokensAdmin me={me} />}</AdminLayout>;
}

async function load(signal: AbortSignal) {
  const [list, keys, { sites }] = await Promise.all([api.tokens(signal), api.installKeys(signal), api.sites(signal)]);
  return { tokens: list.tokens, more: list.next_cursor !== null, sites, ...keys };
}

export function TokensAdmin({ me }: { me: Me }) {
  const allowed = administersCustomer(me);
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(load, { enabled: allowed });

  if (!allowed) {
    return (
      multiCustomer(me) ? (
        <NoPermission title={t("install.noPermission.customer")}>{t("install.noPermission.customerNote")}</NoPermission>
      ) : (
        <NoPermission title={t("install.noPermission.allSites")}>{t("install.noPermission.allSitesNote")}</NoPermission>
      )
    );
  }
  const administered = data?.sites.filter((site) => administersCustomer(me, site.customer_id)) ?? [];
  return (
    <div className={o.column}>
      <div className={o.head}>
        <PageHeader title={t("install.title")} />
        <p className={o.lead}>{t("install.lead")}</p>
      </div>
      {stale && updatedAt && (
        <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />
      )}
      {!data && error ? (
        <ErrorState what={t("install.what")} error={describeError(error)} onRetry={refresh} />
      ) : (
        <>
          {data && administered.length === 0 ? (
            <EmptyState
              title={t("install.noSite.title")}
              actions={
                <ButtonLink variant="k" href={SITES_PATH}>
                  {t("install.noSite.create")}
                </ButtonLink>
              }
            >
              {t("install.noSite.note")}
            </EmptyState>
          ) : (
            <CommandCard me={me} sites={administered} onCreated={refresh} />
          )}
          <PendingHosts hosts={data?.pending_hosts ?? []} now={updatedAt ?? new Date()} onChange={refresh} />
          <InstallKeyTable keys={data?.keys} now={updatedAt ?? new Date()} onChange={refresh} />
          <AdvancedOptions
            me={me}
            sites={data ? administered : null}
            tokens={data?.tokens}
            more={data?.more ?? false}
            now={updatedAt ?? new Date()}
            onChange={refresh}
          />
        </>
      )}
    </div>
  );
}

/** "Valid for 30 days · any number of servers · without approval": what a command allows, in one line. */
function allowsWords(validity: string, key: Pick<InstallKey, "max_hosts" | "require_approval">): string {
  return [
    validity,
    key.max_hosts === null ? t("install.card.anyNumber") : t("install.card.upTo", { count: key.max_hosts }),
    key.require_approval ? t("install.card.approval") : t("install.card.noApproval"),
  ].join(" · ");
}

/** Linux or Windows: which command the card shows. */
function OsChoice({ value, onChange }: { value: Os; onChange: (os: Os) => void }) {
  return (
    <SegmentedControl
      label={t("install.card.system")}
      options={(["linux", "windows"] as const).map((os) => ({ value: os, label: OS_NAMES[os] }))}
      value={value}
      onChange={onChange}
    />
  );
}

/**
 * The install command of a site, as the mockup's first card: the system and
 * the site, the command with Copy, then what it allows. A command is created
 * on demand, since its key is shown once; before that, the box says so and
 * holds the button that creates it, and Change opens its validity, host limit
 * and approval (ADR-0073).
 */
function CommandCard({ me, sites, onCreated }: { me: Me; sites: Site[]; onCreated: () => void }) {
  const formId = useId();
  const [os, setOs] = useState<Os>("linux");
  const [siteId, setSiteId] = useState("");
  const [ttl, setTtl] = useState(30 * DAY);
  const [limit, setLimit] = useState("");
  const [approval, setApproval] = useState(false);
  const [editing, setEditing] = useState(false);
  // Held in memory only, until Done or the page is left: the API never returns it again.
  const [created, setCreated] = useState<CreatedInstallKey | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (created) {
    return (
      <CreatedCommand
        installKey={created}
        editable={administersEverything(me)}
        os={os}
        onOs={setOs}
        onDone={() => setCreated(null)}
      />
    );
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const max = Number.parseInt(limit, 10);
      setCreated(
        await api.createInstallKey({
          site_id: siteId || (sites[0]?.id ?? ""),
          ttl_s: ttl,
          ...(max > 0 ? { max_hosts: max } : {}),
          require_approval: approval,
        }),
      );
      setLimit("");
      setEditing(false);
      onCreated();
    } catch (e) {
      setError(t("install.key.createFailed", { error: describeError(e) }));
    } finally {
      setBusy(false);
    }
  }

  const max = Number.parseInt(limit, 10);
  const validity = t(VALIDITY.find(([seconds]) => seconds === ttl)?.[1] ?? "install.validity.30d");
  return (
    <form className={o.card} onSubmit={(e) => void submit(e)} aria-label={t("install.key.title")}>
      <div className={o.row}>
        <OsChoice value={os} onChange={setOs} />
        <label className={o.inline}>
          {t("install.key.site")}
          <select className={fieldClass} value={siteId || sites[0]?.id} onChange={(e) => setSiteId(e.target.value)}>
            {sites.map((site) => (
              <option key={site.id} value={site.id}>
                {placeLabel(site.customer_name, site.name, multiCustomer(me))}
              </option>
            ))}
          </select>
        </label>
      </div>
      <div className={o.command}>
        <p className={cx(o.commandText, o.commandEmpty)}>{t("install.card.empty", { system: OS_NAMES[os] })}</p>
        <Button variant="k" type="submit" className={o.commandButton} disabled={busy || sites.length === 0}>
          {busy ? t("install.card.creating") : t("install.key.create")}
        </Button>
      </div>
      <div className={o.row}>
        <span className={o.muted}>
          {allowsWords(t("install.card.validFor", { validity }), {
            max_hosts: max > 0 ? max : null,
            require_approval: approval,
          })}
        </span>
        <Button size="small" aria-expanded={editing} aria-controls={`${formId}-options`} onClick={() => setEditing(!editing)}>
          {t("install.card.change")}
        </Button>
      </div>
      {editing && (
        <div id={`${formId}-options`} className={o.options}>
          <div className={o.grid}>
            <label className={o.field}>
              <span className={o.label}>{t("install.key.worksFor")}</span>
              <select className={cx(fieldClass, o.input)} value={ttl} onChange={(e) => setTtl(Number(e.target.value))}>
                {VALIDITY.map(([seconds, label]) => (
                  <option key={seconds} value={seconds}>
                    {t(label)}
                  </option>
                ))}
              </select>
            </label>
            <label className={o.field}>
              <span className={o.label}>
                {t("install.key.upTo")} <span className={o.count}>{t("install.key.upToNote")}</span>
              </span>
              <input
                className={cx(fieldClass, o.input)}
                type="number"
                min={1}
                max={100_000}
                value={limit}
                onChange={(e) => setLimit(e.target.value)}
                placeholder={t("install.key.anyNumber")}
              />
            </label>
          </div>
          <Switch checked={approval} onChange={setApproval} label={t("install.key.approval")} />
        </div>
      )}
      {error && (
        <p className={o.error} role="alert">
          {error}
        </p>
      )}
    </form>
  );
}

/** The command for `command`'s system, with Copy, or why there is none. */
function CommandBox({ os, command }: { os: Os; command: Command }) {
  const name = OS_NAMES[os];
  if ("unavailable" in command) {
    return <Banner tone="warn">{t("install.command.unavailable", { name, reason: command.unavailable })}</Banner>;
  }
  return (
    <div className={o.command}>
      <pre className={o.commandText} aria-label={`${name} (${t(`install.${os}.note`)})`}>
        {command.text}
      </pre>
      <CopyButton
        text={command.text}
        name={t("install.command.copy", { name })}
        className={cx(o.commandButton, o.quiet)}
      />
    </div>
  );
}

/**
 * A command just created, shown once in the same card: the system to show it
 * for, the command, what it allows, and its options (the address agents
 * reach, where they download from, a relay and what the host allows).
 */
function CreatedCommand({
  installKey: created,
  editable,
  os,
  onOs,
  onDone,
}: {
  installKey: CreatedInstallKey;
  editable: boolean;
  os: Os;
  onOs: (os: Os) => void;
  onDone: () => void;
}) {
  const optionsId = useId();
  const [key, address, setAddress] = useChosenAddress(created);
  const agent = useAgentCommands(key);
  // Open at once when agents would refuse the address, so the warning shows.
  const [options, setOptions] = useState(!created.address.certified);
  const until = formatWhen(new Date(key.expires_at), new Date());
  return (
    <section
      className={o.card}
      aria-label={t("install.newKey.title", { site: key.site_name, when: until })}
      aria-live="polite"
    >
      <Banner tone="warn" role="alert">
        <strong>{t("install.newKey.once")}</strong>{" "}
        {key.max_hosts === null
          ? key.require_approval
            ? t("install.newKey.anyApproval")
            : t("install.newKey.any")
          : key.require_approval
            ? t("install.newKey.upToApproval", { count: key.max_hosts })
            : t("install.newKey.upTo", { count: key.max_hosts })}
      </Banner>
      <div className={o.row}>
        <OsChoice value={os} onChange={onOs} />
        <span className={o.inline}>
          {t("install.key.site")} <span className={o.strong}>{key.site_name}</span>
        </span>
      </div>
      {agent.shared ? <Banner tone="warn">{agent.shared}</Banner> : <CommandBox os={os} command={agent.commands[os]} />}
      <div className={o.row}>
        <span className={o.muted}>{allowsWords(t("install.card.validUntil", { when: until }), key)}</span>
        <div className={o.actions}>
          <Button size="small" aria-expanded={options} aria-controls={optionsId} onClick={() => setOptions(!options)}>
            {t("install.card.options")}
          </Button>
          <Button size="small" onClick={onDone}>
            {t("install.done")}
          </Button>
        </div>
      </div>
      {options && (
        <div id={optionsId} className={o.options} role="group" aria-label={t("install.card.options")}>
          <ServerAddress value={address} editable={editable} onChange={setAddress} />
          <AgentOptions agent={agent} os={os} central={key.install.central} />
        </div>
      )}
    </section>
  );
}

/**
 * The quiet box at the end: single-use tokens and the server-wide default
 * source, closed until asked; its line says what it holds.
 */
function AdvancedOptions({
  me,
  sites,
  tokens,
  more,
  now,
  onChange,
}: {
  me: Me;
  sites: Site[] | null;
  tokens: EnrollmentToken[] | undefined;
  more: boolean;
  now: Date;
  onChange: () => void;
}) {
  const titleId = useId();
  const bodyId = useId();
  const [open, setOpen] = useState(false);
  // Held in memory only, until dismissed or the page is left: the API never returns them again.
  const [created, setCreated] = useState<CreatedToken | null>(null);
  const peerRef = useRef<HTMLInputElement>(null);
  const [install, setInstall, installError] = useAgentInstall();
  const source = install
    ? install.source === "central" && install.central
      ? t("install.advancedSource.central", { version: install.central.version })
      : sourceWord(install.source)
    : null;
  return (
    <section className={cx(o.card, o.dashed)} aria-labelledby={titleId}>
      <div className={o.row}>
        <div>
          <h2 id={titleId} className={o.cardTitle}>
            {t("install.advanced")}
          </h2>
          <p className={o.muted}>
            {source ? t("install.advancedNote", { source }) : t("install.advancedNoteShort")}
          </p>
        </div>
        <Button size="small" aria-expanded={open} aria-controls={bodyId} onClick={() => setOpen(!open)}>
          {open ? t("install.advancedHide") : t("install.advancedShow")}
        </Button>
      </div>
      {open && (
        <div id={bodyId} className={o.options}>
          <p className={o.muted}>{t("install.tokens.note")}</p>
          {sites && sites.length > 0 && (
            <CreateToken
              me={me}
              sites={sites}
              peerRef={peerRef}
              onCreated={(token) => {
                setCreated(token);
                onChange();
              }}
            />
          )}
          {created && (
            <NewToken
              token={created}
              editable={administersEverything(me)}
              onDone={() => setCreated(null)}
              onAnother={() => {
                setCreated(null);
                peerRef.current?.focus();
              }}
            />
          )}
          <TokenTable tokens={tokens} more={more} now={now} onChange={onChange} />
          <DefaultInstallSource
            editable={administersEverything(me)}
            current={install}
            loadError={installError}
            onSaved={setInstall}
          />
        </div>
      )}
    </section>
  );
}

/** The server-wide install settings, read once; `null` while loading. */
function useAgentInstall() {
  const [install, setInstall] = useState<AgentInstall | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    api
      .agentInstall(controller.signal)
      .then(setInstall)
      .catch((e: unknown) => {
        if (!controller.signal.aborted) setError(t("install.source.loadFailed", { error: describeError(e) }));
      });
    return () => controller.abort();
  }, []);
  return [install, setInstall, error] as const;
}

function CreateToken({
  me,
  sites,
  peerRef,
  onCreated,
}: {
  me: Me;
  sites: Site[];
  peerRef: RefObject<HTMLInputElement | null>;
  onCreated: (token: CreatedToken) => void;
}) {
  const titleId = useId();
  const [role, setRole] = useState<TokenRole>("agent");
  const [peerId, setPeerId] = useState("");
  const [siteId, setSiteId] = useState("");
  const [ttl, setTtl] = useState(3600);
  const [names, setNames] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const token = await api.createToken({
        role,
        peer_id: peerId.trim(),
        site_id: siteId || (sites[0]?.id ?? ""),
        ttl_s: ttl,
        server_names: role === "relay" ? names.split(/[\s,]+/).filter(Boolean) : [],
      });
      setPeerId("");
      setNames("");
      onCreated(token);
    } catch (e) {
      setError(t("install.token.createFailed", { error: describeError(e) }));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className={o.subsection} onSubmit={submit} aria-labelledby={titleId}>
      <h3 id={titleId} className={o.cardTitle}>
        {t("install.token.new")}
      </h3>
      <div className={o.grid}>
        <fieldset className={styles.fieldset}>
          <legend className={styles.legend}>{t("install.token.role")}</legend>
          <SegmentedControl
            label={t("install.token.role")}
            options={(["agent", "relay"] as const).map((value) => ({ value, label: roleWord(value) }))}
            value={role}
            onChange={setRole}
          />
        </fieldset>
        <label className={o.field}>
          <span className={o.label}>{t("install.token.name")}</span>
          <input
            ref={peerRef}
            className={cx(fieldClass, o.input)}
            value={peerId}
            onChange={(e) => setPeerId(e.target.value)}
            placeholder={t("install.token.namePlaceholder")}
            required
            pattern="[A-Za-z0-9._\-]{1,64}"
            title={t("install.token.nameRule")}
            spellCheck={false}
            autoCapitalize="none"
          />
        </label>
        <label className={o.field}>
          <span className={o.label}>{t("install.token.site")}</span>
          <select className={cx(fieldClass, o.input)} value={siteId || sites[0]?.id} onChange={(e) => setSiteId(e.target.value)}>
            {sites.map((site) => (
              <option key={site.id} value={site.id}>
                {placeLabel(site.customer_name, site.name, multiCustomer(me))}
              </option>
            ))}
          </select>
        </label>
        <label className={o.field}>
          <span className={o.label}>{t("install.token.expiresIn")}</span>
          <select className={cx(fieldClass, o.input)} value={ttl} onChange={(e) => setTtl(Number(e.target.value))}>
            {TTLS.map(([seconds, label]) => (
              <option key={seconds} value={seconds}>
                {t(label)}
              </option>
            ))}
          </select>
        </label>
      </div>
      <label className={o.field}>
        <span className={o.label}>
          {t("install.token.addresses")} <span className={o.count}>{t("install.token.addressesNote")}</span>
        </span>
        <input
          className={cx(fieldClass, o.input)}
          value={role === "relay" ? names : ""}
          onChange={(e) => setNames(e.target.value)}
          placeholder="relay1.paris.example 10.0.0.5"
          required={role === "relay"}
          disabled={role !== "relay"}
          spellCheck={false}
          autoCapitalize="none"
        />
      </label>
      <div className={o.actions}>
        <Button variant="k" type="submit" disabled={busy || sites.length === 0}>
          {t("install.token.create")}
        </Button>
      </div>
      {error && (
        <p className={o.error} role="alert">
          {error}
        </p>
      )}
    </form>
  );
}

/**
 * A TOML basic string holding `value`: JSON's escapes are TOML's, so a quote,
 * a backslash or a line break in an address stays inside the string instead
 * of ending it and adding keys to the pasted file.
 */
const tomlString = (value: string) => JSON.stringify(value);

/**
 * `created` with the address chosen on its panel: changing the address
 * rewrites the snippet and every command at once.
 */
function useChosenAddress<T extends { address: PublicAddress }>(created: T) {
  const [address, setAddress] = useState(created.address);
  const target = { ...created, upstream_url: address.upstream_url, enroll_url: address.enroll_url };
  return [target, address, setAddress] as const;
}

/** A secret just created, shown once: its title, why, the address it connects to, then `children`. */
function CreatedPanel({
  title,
  once,
  address,
  editable,
  onAddress,
  onDone,
  children,
}: {
  title: string;
  once: ReactNode;
  address: PublicAddress;
  editable: boolean;
  onAddress: (address: PublicAddress) => void;
  /** Ends the panel with Done, when it has no buttons of its own. */
  onDone?: () => void;
  children: ReactNode;
}) {
  const titleId = useId();
  return (
    <section className={cx(styles.panel, styles.created)} aria-labelledby={titleId} aria-live="polite">
      <div className={styles.panelTitle}>
        <Label tone="ok">{t("install.created")}</Label>
        <h2 id={titleId} className={styles.sectionTitle}>
          {title}
        </h2>
      </div>
      <Banner tone="warn" role="alert">
        {once}
      </Banner>
      <ServerAddress value={address} editable={editable} onChange={onAddress} />
      {children}
      {onDone && (
        <div className={styles.buttons}>
          <Button variant="k" onClick={onDone}>
            {t("install.done")}
          </Button>
        </div>
      )}
    </section>
  );
}

/** The configuration a peer needs, as in `deploy/config/{agent,relay}.example.toml`. */
export function configSnippet(token: CreatedToken): string {
  return [
    `upstream_url = ${tomlString(token.upstream_url)}`,
    `enroll_url = ${tomlString(token.enroll_url)}`,
    `enrollment_token = ${tomlString(token.token)}`,
  ].join("\n");
}

export function NewToken({
  token: created,
  editable,
  onDone,
  onAnother,
}: {
  token: CreatedToken;
  editable: boolean;
  onDone: () => void;
  onAnother: () => void;
}) {
  const snippetId = useId();
  const [token, address, setAddress] = useChosenAddress(created);
  const snippet = configSnippet(token);
  const file = token.role === "relay" ? "/etc/monitorflow/relay.toml" : "/etc/monitorflow/agent.toml";
  return (
    <CreatedPanel
      title={t("install.newToken.title", { name: token.peer_id, when: formatWhen(new Date(token.expires_at), new Date()) })}
      once={
        <>
          <strong>{t("install.newToken.once")}</strong>{" "}
          {token.role === "relay" ? t("install.newToken.onceRelay") : t("install.newToken.onceAgent")}
        </>
      }
      address={address}
      editable={editable}
      onAddress={setAddress}
    >
      <div className={styles.createdGrid}>
        <div className={styles.stack}>
          <SecretField label={t("install.newToken.token")} value={token.token} copyName={t("install.newToken.copy")} />
          <div className={styles.buttons}>
            <Button variant="k" onClick={onDone}>
              {t("install.done")}
            </Button>
            <Button onClick={onAnother}>{t("install.newToken.another")}</Button>
          </div>
        </div>
        <div className={styles.field}>
          <span id={snippetId}>
            {t("install.newToken.snippet")} <span className={styles.fieldNote}>({file})</span>
          </span>
          <CopySnippet text={snippet} copyName={t("install.newToken.copySnippet")} labelledBy={snippetId} />
          {token.role === "agent" && (
            <span className={styles.fieldNote}>
              {rich("install.newToken.env", {
                variable: <code>MONITORFLOW_ENROLLMENT_TOKEN</code>,
                key: <code>upstream_url</code>,
              })}
            </span>
          )}
        </div>
      </div>
      {token.role === "agent" ? <InstallCommands token={token} /> : <RelayInstallCommand target={token} />}
    </CreatedPanel>
  );
}

/** A new install command, shown once with the address it connects to, through `relay` if given. */
export function NewInstallKey({
  installKey: created,
  editable,
  relay = "",
  onDone,
}: {
  installKey: CreatedInstallKey;
  editable: boolean;
  relay?: string;
  onDone: () => void;
}) {
  const [key, address, setAddress] = useChosenAddress(created);
  return (
    <CreatedPanel
      title={t("install.newKey.title", { site: key.site_name, when: formatWhen(new Date(key.expires_at), new Date()) })}
      once={
        <>
          <strong>{t("install.newKey.once")}</strong>{" "}
          {key.max_hosts === null
            ? key.require_approval
              ? t("install.newKey.anyApproval")
              : t("install.newKey.any")
            : key.require_approval
              ? t("install.newKey.upToApproval", { count: key.max_hosts })
              : t("install.newKey.upTo", { count: key.max_hosts })}
        </>
      }
      address={address}
      editable={editable}
      onAddress={setAddress}
      onDone={onDone}
    >
      <InstallCommands token={key} relay={relay} />
    </CreatedPanel>
  );
}

/** A new relay's command, shown once: the key works on one host, and the relay then waits to be confirmed. */
export function NewRelayKey({
  installKey: created,
  editable,
  onDone,
}: {
  installKey: CreatedInstallKey;
  editable: boolean;
  onDone: () => void;
}) {
  const [key, address, setAddress] = useChosenAddress(created);
  return (
    <CreatedPanel
      title={t("install.newRelay.title", { site: key.site_name, when: formatWhen(new Date(key.expires_at), new Date()) })}
      once={
        <>
          <strong>{t("install.newRelay.once")}</strong> {t("install.newRelay.note")}
        </>
      }
      address={address}
      editable={editable}
      onAddress={setAddress}
      onDone={onDone}
    >
      <RelayInstallCommand target={key} />
    </CreatedPanel>
  );
}

const OTHER_ADDRESS = "other";

/** This page's host name, which hosts often reach the server at too; loopback names are left out. */
function pageHost(): string | null {
  if (typeof window === "undefined") return null;
  const host = window.location.hostname.replace(/^\[(.*)\]$/, "$1");
  return host && !/^(localhost|127\.[\d.]+|::1)$/i.test(host) ? host : null;
}

/**
 * The address the snippet and commands connect to: one of the certificate's
 * names, this page's host or a typed one. Choosing a name applies it at once.
 */
export function ServerAddress({
  value,
  editable,
  onChange,
  note = t("install.address.note"),
}: {
  value: PublicAddress;
  editable: boolean;
  onChange: (address: PublicAddress) => void;
  note?: string;
}) {
  const labelId = useId();
  const [typing, setTyping] = useState(false);
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const certified = (name: string) => value.names.some((n) => n.toLowerCase() === name.toLowerCase());
  const choices = [value.address, ...value.names.filter((n) => !n.startsWith("*.")), pageHost() ?? ""].filter(
    (name, i, all) => name && all.findIndex((n) => n.toLowerCase() === name.toLowerCase()) === i,
  );

  async function save(address: string) {
    setBusy(true);
    setError(null);
    try {
      onChange(await api.setPublicAddress({ address }));
      setTyping(false);
      setDraft("");
    } catch (e) {
      setError(t("install.address.failed", { error: describeError(e) }));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className={styles.field}>
      <span id={labelId}>
        {t("install.address.label")} <span className={styles.fieldNote}>{note}</span>
      </span>
      {editable ? (
        <div className={styles.buttons}>
          <select
            className={fieldClass}
            aria-labelledby={labelId}
            value={typing ? OTHER_ADDRESS : value.address}
            disabled={busy}
            onChange={(e) => {
              if (e.target.value === OTHER_ADDRESS) setTyping(true);
              else void save(e.target.value);
            }}
          >
            {choices.map((name) => (
              <option key={name} value={name}>
                {name}
                {name === value.default
                  ? t("install.address.default")
                  : certified(name)
                    ? ""
                    : t("install.address.notCertified")}
              </option>
            ))}
            <option value={OTHER_ADDRESS}>{t("install.address.other")}</option>
          </select>
          {typing && (
            <form
              className={styles.buttons}
              onSubmit={(e) => {
                e.preventDefault();
                void save(draft);
              }}
            >
              <input
                className={fieldClass}
                aria-label={t("install.address.otherLabel")}
                value={draft}
                onChange={(e) => setDraft(e.target.value)}
                placeholder="monitor.example.com or 10.0.0.2"
                spellCheck={false}
                autoCapitalize="none"
                autoFocus
              />
              <Button variant="k" type="submit" disabled={busy || draft.trim() === ""}>
                {t("install.address.use")}
              </Button>
            </form>
          )}
        </div>
      ) : (
        <span className={styles.fieldNote}>
          {rich("install.address.readOnly", { address: <code>{value.address}</code> })}
        </span>
      )}
      {error && (
        <p className={styles.formError} role="alert">
          {error}
        </p>
      )}
      {!value.certified && (
        <Banner tone="warn">
          <strong>{t("install.address.refused", { address: value.address })}</strong>{" "}
          {rich(value.names.length > 0 ? "install.address.refusedWhyNames" : "install.address.refusedWhy", {
            list: value.names.join(", "),
            address: value.address,
            names: <code>SERVER_NAMES</code>,
            env: <code>.env</code>,
            key: <code>server_names</code>,
            file: <code>server.toml</code>,
          })}
        </Banner>
      )}
    </div>
  );
}

/** This page's origin, where the server's own release files are (ADR-0054). */
function pageOrigin(): string {
  return typeof window === "undefined" ? "" : window.location.origin;
}

function SourceChoice({
  label,
  value,
  onChange,
  disabled = false,
}: {
  label: string;
  value: InstallSource;
  onChange: (source: InstallSource) => void;
  disabled?: boolean;
}) {
  return (
    <SegmentedControl
      label={label}
      options={SOURCES.map((source) => ({ value: source, label: sourceWord(source) }))}
      value={value}
      onChange={onChange}
      disabled={disabled}
    />
  );
}

/**
 * The choices that shape an agent's commands (ADR-0052, ADR-0073), from a
 * chosen source (ADR-0054), through `initialRelay` if given, and the Linux
 * and Windows commands they give.
 */
function useAgentCommands(token: InstallTarget, initialRelay = "") {
  const [source, setSource] = useState<InstallSource>(token.install.source);
  const [relay, setRelay] = useState(initialRelay);
  // Ticked by default (ADR-0175): the server's page can then turn AI
  // commands on; nothing runs until someone does.
  const [aiFromWeb, setAiFromWeb] = useState(true);
  // Off by default (ADR-0189): scripts run code of the central server's
  // people on the host, which its administrator must choose.
  const [scripts, setScripts] = useState(false);
  // Off by default (ADR-0182): a major upgrade is the change most likely
  // to leave a server that does not boot.
  const [majorFromWeb, setMajorFromWeb] = useState(false);
  // Unticked (ADR-0190): a terminal runs whatever is typed, so each host opts in.
  const [remoteTerminal, setRemoteTerminal] = useState(false);
  // Unticked too (ADR-0190): a desktop gives a whole Windows session, its own consent.
  const [remoteDesktop, setRemoteDesktop] = useState(false);
  // Unticked (ADR-0198): files are a consent of their own, beside terminals.
  const [remoteFiles, setRemoteFiles] = useState(false);
  // Off by default (ADR-0188): software from the catalogue, with winget, apt or dnf.
  const [softwareFromWeb, setSoftwareFromWeb] = useState(false);
  // Not allowed by default (ADR-0241): each tool, reading apart from changing.
  const [tools, setTools] = useState<ToolChoices>(NO_TOOLS);
  const valid = relay.trim() === "" || isServerAddress(relay);
  const through = valid ? relay : "";
  const origin = pageOrigin();
  const commands: Record<Os, Command> = {
    linux: linuxInstallCommand(
      token,
      source,
      origin,
      through,
      aiFromWeb,
      scripts,
      majorFromWeb,
      remoteTerminal,
      softwareFromWeb,
      remoteFiles,
      tools,
    ),
    windows: windowsInstallCommand(
      token,
      source,
      origin,
      through,
      aiFromWeb,
      scripts,
      remoteTerminal,
      softwareFromWeb,
      remoteDesktop,
      remoteFiles,
      tools,
    ),
  };
  // One note when both commands are missing for the same reason.
  const reasons = Object.values(commands).flatMap((command) => ("unavailable" in command ? [command.unavailable] : []));
  const shared = reasons.length === 2 && reasons[0] === reasons[1] ? reasons[0]! : null;
  const switches = [
    { os: null, checked: aiFromWeb, onChange: setAiFromWeb, label: "agent.aiFromWeb", note: "agent.aiFromWebNote" },
    { os: null, checked: scripts, onChange: setScripts, label: "agent.scripts", note: "agent.scriptsNote" },
    { os: "linux", checked: majorFromWeb, onChange: setMajorFromWeb, label: "agent.majorFromWeb", note: "agent.majorFromWebNote" },
    { os: null, checked: remoteTerminal, onChange: setRemoteTerminal, label: "agent.remoteTerminal", note: "agent.remoteTerminalNote" },
    { os: null, checked: remoteFiles, onChange: setRemoteFiles, label: "agent.remoteFiles", note: "agent.remoteFilesNote" },
    { os: "windows", checked: remoteDesktop, onChange: setRemoteDesktop, label: "agent.remoteDesktop", note: "agent.remoteDesktopNote" },
    { os: null, checked: softwareFromWeb, onChange: setSoftwareFromWeb, label: "agent.softwareFromWeb", note: "agent.softwareFromWebNote" },
  ] as const;
  return { source, setSource, relay, setRelay, valid, switches, tools, setTools, commands, shared };
}

type AgentCommands = ReturnType<typeof useAgentCommands>;

/**
 * Where agents download from, a relay, and what the host allows; with `os`,
 * only the switches that apply to that system.
 */
function AgentOptions({
  agent,
  os,
  central,
}: {
  agent: AgentCommands;
  os?: Os;
  central: InstallTarget["install"]["central"];
}) {
  return (
    <>
      <fieldset className={styles.fieldset}>
        <legend className={styles.legend}>{t("install.downloadFrom")}</legend>
        <SourceChoice label={t("install.downloadFrom")} value={agent.source} onChange={agent.setSource} />
      </fieldset>
      {agent.source === "central" && central && !agent.shared && (
        <p className={styles.fieldNote}>{t("install.agent.central", { version: central.version })}</p>
      )}
      <label className={styles.field}>
        <span>
          {t("install.agent.relay")} <span className={styles.fieldNote}>{t("install.agent.relayNote")}</span>
        </span>
        <input
          className={fieldClass}
          value={agent.relay}
          onChange={(e) => agent.setRelay(e.target.value)}
          placeholder="relay1.paris.example:7443"
          aria-invalid={!agent.valid}
          spellCheck={false}
          autoCapitalize="none"
        />
      </label>
      {!agent.valid && (
        <p className={styles.formError} role="alert">
          {t("install.agent.relayInvalid")}
        </p>
      )}
      {agent.switches
        .filter((s) => !os || s.os === null || s.os === os)
        .map((s) => (
          <Switch
            key={s.label}
            checked={s.checked}
            onChange={s.onChange}
            label={t(`install.${s.label}`)}
            note={t(`install.${s.note}`)}
          />
        ))}
      {TOOLS.filter((tool) => !os || tool.os === null || tool.os === os).map((tool) => (
        <ToolChoice
          key={tool.name}
          name={tool.name}
          value={agent.tools[tool.name]}
          onChange={(access) => agent.setTools((tools) => ({ ...tools, [tool.name]: access }))}
        />
      ))}
    </>
  );
}

/** The tools of a server's page with a consent of their own (ADR-0241). */
const TOOLS = [
  { name: "processes", os: null },
  { name: "services", os: null },
  { name: "registry", os: "windows" },
] as const satisfies readonly { name: keyof ToolChoices; os: Os | null }[];

const ACCESS: readonly ToolAccess[] = ["off", "read", "change"];

/** What one tool may do on the host: not allowed, read only, or read and change. */
function ToolChoice({
  name,
  value,
  onChange,
}: {
  name: keyof ToolChoices;
  value: ToolAccess;
  onChange: (access: ToolAccess) => void;
}) {
  const id = useId();
  return (
    <div className={styles.field}>
      <label htmlFor={id}>
        {t(`install.agent.tool.${name}`)}{" "}
        <span className={styles.fieldNote}>{t(`install.agent.tool.${name}Note`)}</span>
      </label>
      <select id={id} className={fieldClass} value={value} onChange={(e) => onChange(e.target.value as ToolAccess)}>
        {ACCESS.map((access) => (
          <option key={access} value={access}>
            {t(`install.agent.tool.${access}`)}
          </option>
        ))}
      </select>
    </div>
  );
}

/**
 * Ready-to-paste install commands for an agent token or install key, both
 * systems one under the other, through `initialRelay` if given.
 */
function InstallCommands({ token, relay: initialRelay = "" }: { token: InstallTarget; relay?: string }) {
  const titleId = useId();
  const agent = useAgentCommands(token, initialRelay);
  return (
    <div className={styles.stack} role="group" aria-labelledby={titleId}>
      <h3 id={titleId} className={styles.sectionTitle}>
        {t("install.agent.title")}
      </h3>
      <AgentOptions agent={agent} central={token.install.central} />
      {agent.shared ? (
        <Banner tone="warn">{agent.shared}</Banner>
      ) : (
        (["linux", "windows"] as const).map((os) => {
          const command = agent.commands[os];
          const name = OS_NAMES[os];
          return "text" in command ? (
            <InstallCommand key={os} name={name} note={t(`install.${os}.note`)} text={command.text} />
          ) : (
            <Banner key={os} tone="warn">
              {t("install.command.unavailable", { name, reason: command.unavailable })}
            </Banner>
          );
        })
      )}
    </div>
  );
}

/**
 * The relay's ready-to-paste install command (ADR-0055), from the chosen
 * source like the agent's, with mirroring as a checkbox (ADR-0066).
 */
function RelayInstallCommand({ target }: { target: InstallTarget }) {
  const titleId = useId();
  const [source, setSource] = useState<InstallSource>(target.install.source);
  const [mirror, setMirror] = useState(false);
  const command = relayInstallCommand(target, source, pageOrigin(), mirror);
  const central = target.install.central;
  return (
    <div className={styles.stack} role="group" aria-labelledby={titleId}>
      <h3 id={titleId} className={styles.sectionTitle}>
        {t("install.relay.title")}
      </h3>
      <fieldset className={styles.fieldset}>
        <legend className={styles.legend}>{t("install.downloadFrom")}</legend>
        <SourceChoice label={t("install.downloadFrom")} value={source} onChange={setSource} />
      </fieldset>
      {source === "central" && central && "text" in command && (
        <p className={styles.fieldNote}>
          {t("install.relay.central", { version: central.version })}
        </p>
      )}
      <Switch checked={mirror} onChange={setMirror} label={t("install.relay.mirror")} note={t("install.relay.mirrorNote")} />
      {"text" in command ? (
        <InstallCommand name="Linux" note={t("install.linux.note")} text={command.text} />
      ) : (
        <Banner tone="warn">{command.unavailable}</Banner>
      )}
      <p className={styles.fieldNote}>{t("install.relay.after")}</p>
    </div>
  );
}

/** The server-wide default source (ADR-0054); global administrators change it. */
function DefaultInstallSource({
  editable,
  current,
  loadError,
  onSaved,
}: {
  editable: boolean;
  current: AgentInstall | null;
  loadError: string | null;
  onSaved: (install: AgentInstall) => void;
}) {
  const titleId = useId();
  const [source, setSource] = useState<InstallSource>(current?.source ?? "github");
  const [customUrl, setCustomUrl] = useState(current?.custom_url ?? "");
  const [shown, setShown] = useState(current);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);

  // The settings once read, or as saved: the form starts from them.
  if (current !== shown) {
    setShown(current);
    setSource(current?.source ?? "github");
    setCustomUrl(current?.custom_url ?? "");
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    setSaved(false);
    try {
      onSaved(await api.setAgentInstall({ source, custom_url: customUrl.trim() || null }));
      setSaved(true);
    } catch (e) {
      setError(t("install.source.saveFailed", { error: describeError(e) }));
    } finally {
      setBusy(false);
    }
  }

  const url = customUrl.trim();
  const urlValid = url === "" || isSafeUrl(url);
  const shownError = error ?? loadError;
  return (
    <form className={o.subsection} onSubmit={submit} aria-labelledby={titleId}>
      <h3 id={titleId} className={o.cardTitle}>
        {t("install.source.title")}
      </h3>
      {!editable && <p className={o.muted}>{t("install.source.readOnly")}</p>}
      <div className={o.stack}>
        {current && (
          <>
            <fieldset className={styles.fieldset} disabled={!editable || current.source_from_config}>
              <legend className={styles.legend}>
                {t("install.source.label")}{" "}
                {current.source_from_config && <span className={styles.fieldNote}>{t("install.source.fromConfig")}</span>}
              </legend>
              <SourceChoice label={t("install.source.label")} value={source} onChange={setSource} />
            </fieldset>
            <p className={styles.fieldNote}>
              {current.central
                ? t("install.source.holds", { version: current.central.version })
                : rich("install.source.holdsNone", {
                    link: <Link href={SERVER_UPDATE_PATH}>{t("install.source.importOne")}</Link>,
                  })}
            </p>
            {/* The URL is asked only for a custom source; one already set stays visible, as commands can choose it. */}
            {(source === "custom" || url !== "" || current.custom_url_from_config) && (
              <label className={styles.field}>
                <span>
                  {t("install.source.custom.label")}{" "}
                  <span className={styles.fieldNote}>
                    {current.custom_url_from_config ? t("install.source.custom.fromConfig") : t("install.source.custom.note")}
                  </span>
                </span>
                <input
                  className={fieldClass}
                  value={customUrl}
                  onChange={(e) => setCustomUrl(e.target.value)}
                  placeholder="https://files.example.com/monitorflow/"
                  disabled={!editable || current.custom_url_from_config}
                  aria-invalid={!urlValid}
                  spellCheck={false}
                  autoCapitalize="none"
                />
              </label>
            )}
            {editable && (
              <div className={styles.formFoot}>
                <Button
                  variant="k"
                  type="submit"
                  disabled={busy || !urlValid || (source === "custom" && url === "")}
                >
                  {t("install.save")}
                </Button>
                {saved && <span className={styles.footnote}>{t("install.saved")}</span>}
              </div>
            )}
          </>
        )}
        {shownError && (
          <p className={styles.formError} role="alert">
            {shownError}
          </p>
        )}
      </div>
    </form>
  );
}

function InstallCommand({ name, note, text }: { name: string; note: string; text: string }) {
  const labelId = useId();
  return (
    <div className={styles.field}>
      <span id={labelId}>
        {name} <span className={styles.fieldNote}>({note})</span>
      </span>
      <CopySnippet text={text} copyName={t("install.command.copy", { name })} labelledBy={labelId} />
    </div>
  );
}

function TokenTable({
  tokens,
  more,
  now,
  onChange,
}: {
  tokens: EnrollmentToken[] | undefined;
  more: boolean;
  now: Date;
  onChange: () => void;
}) {
  const titleId = useId();
  const [hideDone, setHideDone] = useState(true);
  const pending = tokens?.filter((token) => token.state === "pending").length ?? 0;
  const rows = (hideDone ? tokens?.filter((token) => token.state === "pending") : tokens) ?? [];

  const columns: Column<EnrollmentToken>[] = [
    {
      key: "peer",
      header: t("install.tokens.column.name"),
      cell: (token) => <span className={token.state === "pending" ? styles.peer : styles.mono}>{token.peer_id}</span>,
    },
    { key: "role", header: t("install.tokens.column.role"), cell: (token) => roleWord(token.role) },
    { key: "site", header: t("install.tokens.column.site"), cell: (token) => token.site_name },
    { key: "state", header: t("install.tokens.column.state"), cell: (token) => <StatusLabel kind="token" value={token.state} /> },
    { key: "created", header: t("install.tokens.column.created"), cell: (token) => createdCell(token, now) },
    {
      key: "expires",
      header: t("install.tokens.column.expires"),
      cell: (token) =>
        token.state === "used" && token.used_at
          ? t("install.tokens.used", { when: formatWhen(new Date(token.used_at), now) })
          : expiresCell(token.expires_at, token.state === "pending", now),
    },
  ];

  return (
    <section className={o.subsection} aria-labelledby={titleId}>
      <div className={o.row}>
        <h3 className={o.cardTitle}>
          <span id={titleId}>{t("install.tokens.title")}</span>{" "}
          <span className={o.count}>{t("install.tokens.pending", { count: pending })}</span>
        </h3>
        <Switch checked={hideDone} onChange={setHideDone} label={t("install.tokens.hideDone")} />
      </div>
      {tokens && rows.length === 0 ? (
        <p className={o.note}>{tokens.length === 0 ? t("install.tokens.none") : t("install.tokens.nonePending")}</p>
      ) : (
        <DataTable
          bare
          label={t("install.tokens.label")}
          columns={columns}
          rows={rows}
          rowKey={(token) => token.id}
          rowMuted={(token) => token.state !== "pending"}
          loading={!tokens}
          rowActions={(token) =>
            token.state === "pending" ? (
              <InlineConfirm
                layout="row"
                trigger={t("install.tokens.revoke")}
                triggerVariant="default"
                triggerName={t("install.tokens.revokeName", { name: token.peer_id })}
                title={t("install.tokens.revokeTitle")}
                consequence={t("install.tokens.revokeConsequence", { name: token.peer_id })}
                confirmLabel={t("install.tokens.revokeConfirm")}
                pendingLabel={t("install.revoking")}
                onConfirm={async () => {
                  await api.revokeToken(token.id);
                  onChange();
                }}
                describeError={(e) => t("install.tokens.revokeFailed", { error: describeError(e) })}
              />
            ) : null
          }
        />
      )}
      {more && <p className={o.note}>{t("install.tokens.newest", { count: tokens?.length ?? 0 })}</p>}
    </section>
  );
}
