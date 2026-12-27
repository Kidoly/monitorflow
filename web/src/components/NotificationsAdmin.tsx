"use client";

import { type FormEvent, type ReactNode, useId, useState } from "react";

import {
  type ChannelTestResult,
  type ChatKind,
  type ChatSettings,
  type Customer,
  type NotificationChannel,
  type NotificationChannelRequest,
  type Site,
  type UsablePlugin,
  api,
  describeError,
} from "@/lib/api";
import { rich, t } from "@/i18n";
import { administersEverything, isAdministrator, multiCustomer, useMe } from "@/lib/me";
import { channelScopes, scopeName, scopeValue } from "@/lib/notifications";
import { usePolledData } from "@/lib/usePolledData";
import { tagsFor, useTags } from "@/lib/useTags";
import { sendErrorText } from "@/lib/sendError";
import { Switch } from "@/components/ui/Switch";
import { Card, RowList } from "@/components/fleetSettings/ui/Card";
import { ChoiceTiles } from "@/components/fleetSettings/ui/ChoiceTiles";
import { Advanced, BackButton, Field, FieldRow, FormCell, FormActions, FormCard } from "@/components/fleetSettings/ui/Form";
import { Dot, Tag } from "@/components/fleetSettings/ui/Pill";
import fleet from "@/components/fleetSettings/Fleet.module.css";

import styles from "./NotificationsAdmin.module.css";
import { Button, fieldClass } from "./ui/Button";
import { cx } from "./ui/cx";
import { InlineConfirm } from "./ui/InlineConfirm";
import { NoPermission, PageHeader } from "./ui/PageState";
import { RelativeTime } from "./ui/RelativeTime";
import { SegmentedControl } from "./ui/SegmentedControl";
import { Label } from "./ui/StatusLabel";
import type { Tone } from "./ui/tone";
import { loadPlaces, showsScope, urlHost } from "./adminParts";
import { apiMessage } from "./apiMessage";
import { TagSelect } from "./TagSelect";
import { LoadState, isForbidden } from "./LoadState";

/** `/settings/notifications/`: administrators, each of what they administer, like the API (ADR-0078). */
export function NotificationsPage() {
  const me = useMe();
  if (!isAdministrator(me)) {
    return (
      <NoPermission title={t("notifications.noPermission.title")}>{t("notifications.noPermission.body")}</NoPermission>
    );
  }
  return <Notifications />;
}

type Kind = NotificationChannel["kind"];

/** What each chat service needs on screen; `chatHelp` says where its URL is. */
export const CHAT: Record<ChatKind, { name: string; placeholder: string }> = {
  slack: { name: "Slack", placeholder: "https://hooks.slack.com/services/…" },
  teams: { name: "Teams", placeholder: "https://….api.powerplatform.com/…" },
  discord: { name: "Discord", placeholder: "https://discord.com/api/webhooks/…" },
};

/** Where a chat service gives its webhook URL, in the active language: the URL lives in that service. */
export function chatHelp(kind: ChatKind): string {
  return t(`notifications.chat.${kind}.help`);
}

function isChat(kind: Kind): kind is ChatKind {
  return kind in CHAT;
}

/**
 * Whether `plugin` may be used for what `scope` covers (ADR-0103): a
 * channel for everything needs it everywhere, a customer's needs that
 * customer, a site's the site or its customer.
 */
export function pluginAllows(
  plugin: UsablePlugin,
  scope: { customer_id: string | null; site_id: string | null },
  sites: Site[],
): boolean {
  if (plugin.everywhere) return true;
  if (scope.site_id) {
    const customer = sites.find((s) => s.id === scope.site_id)?.customer_id;
    return plugin.site_ids.includes(scope.site_id) || (customer !== undefined && plugin.customer_ids.includes(customer));
  }
  return scope.customer_id !== null && plugin.customer_ids.includes(scope.customer_id);
}

/** What a channel sends to, in a few words. */
export function destination(channel: NotificationChannel): string {
  if (channel.kind === "plugin") {
    const { plugin, name } = channel.settings;
    return name ? t("notifications.named", { service: plugin, name }) : plugin;
  }
  if (channel.kind === "email") {
    const { to, host, port } = channel.settings;
    return t("notifications.emailTo", { to: to.join(", "), host, port: String(port) });
  }
  if (channel.kind !== "webhook") {
    const { name, host } = channel.settings;
    return t("notifications.named", { service: CHAT[channel.kind].name, name: name || host });
  }
  return t("notifications.webhookTo", { host: urlHost(channel.settings.origin) });
}

/** A random signing secret: 32 bytes in hex. */
export function newSecret(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(32));
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

interface Editing {
  kind: Kind;
  /** The channel being edited, absent for a new one. */
  channel?: NotificationChannel;
  /** The plugin of a plugin channel. */
  plugin?: UsablePlugin;
}

/** The kinds the "Add a channel" tiles offer, before the plugins' channels. */
const BUILT_IN = ["email", "slack", "teams", "discord", "webhook"] as const;

/** The grey line under a tile: how the channel sends. */
function tileNote(kind: (typeof BUILT_IN)[number]): string {
  return t(kind === "email" ? "notifications.tile.smtp" : kind === "webhook" ? "notifications.tile.json" : "notifications.tile.webhook");
}

function Notifications() {
  const { data, error, refresh } = usePolledData(api.notificationChannels);
  const places = usePolledData(loadPlaces, { intervalMs: 60_000 });
  const usable = usePolledData(api.usablePlugins, { intervalMs: 60_000 });
  const me = useMe();
  const [editing, setEditing] = useState<Editing | null>(null);
  const [tests, setTests] = useState<Record<string, ChannelTestResult | "sending">>({});

  async function test(id: string) {
    setTests((t) => ({ ...t, [id]: "sending" }));
    try {
      const result = await api.testNotificationChannel(id);
      setTests((t) => ({ ...t, [id]: result }));
    } catch (e) {
      setTests((t) => ({ ...t, [id]: { ok: false, error: describeError(e) } }));
    }
    refresh();
  }

  async function remove(id: string) {
    await api.deleteNotificationChannel(id);
    refresh();
  }

  const global = administersEverything(me);
  const header = (
    <PageHeader
      title={t("notifications.title")}
      sub={
        <p className={fleet.description}>
          {global ? t("notifications.description") : t("notifications.descriptionScoped")}
        </p>
      }
    />
  );
  if (!data || isForbidden(error)) {
    return (
      <div className={fleet.page}>
        {header}
        <LoadState
          what={t("notifications.what")}
          error={error}
          onRetry={refresh}
          forbidden={t("notifications.noPermission.title")}
        />
      </div>
    );
  }

  const channelPlugins = (usable.data?.plugins ?? []).filter((p) => p.kind === "channel");
  const allCustomers = places.data?.customers ?? [];
  const allSites = places.data?.sites ?? [];

  // A form is a page of its own, "← Notifications" above it, as in the mockup.
  if (editing) {
    return (
      <div className={fleet.page}>
        <BackButton onClick={() => setEditing(null)}>{t("notifications.title")}</BackButton>
        <ChannelForm
          key={editing.channel?.id ?? editing.kind}
          editing={editing}
          customers={allCustomers}
          sites={allSites}
          onCancel={() => setEditing(null)}
          onSaved={(channel) => {
            setEditing(null);
            refresh();
            void test(channel.id);
          }}
        />
      </div>
    );
  }

  const tiles = [
    ...BUILT_IN.map((kind) => ({ value: kind as string, label: kindTitle(kind), note: tileNote(kind) })),
    ...channelPlugins.map((plugin) => ({
      value: `plugin:${plugin.name}`,
      label: plugin.title,
      note: t("notifications.tile.plugin"),
    })),
  ];
  function open(value: string) {
    const plugin = channelPlugins.find((p) => `plugin:${p.name}` === value);
    setEditing(plugin ? { kind: "plugin", plugin } : { kind: value as Kind });
  }

  return (
    <div className={fleet.page}>
      {header}
      {data.channels.length === 0 ? (
        <Card look="warn" title={t("notifications.empty.title")} description={t("notifications.empty.body")} />
      ) : (
        <Card flush title={t("notifications.channels")} meta={data.channels.length}>
          <Channels
            channels={data.channels}
            tests={tests}
            showScope={showsScope(me, allSites, data.channels)}
            severalCustomers={multiCustomer(me)}
            onTest={(id) => void test(id)}
            onEdit={(channel) =>
              setEditing({
                kind: channel.kind,
                channel,
                plugin:
                  channel.kind === "plugin"
                    ? channelPlugins.find((p) => p.name === channel.settings.plugin)
                    : undefined,
              })
            }
            onDelete={remove}
          />
        </Card>
      )}
      <Card title={t("notifications.addChannel")} level={2}>
        <ChoiceTiles
          label={t("notifications.addChannel")}
          options={tiles}
          value={null}
          onChange={open}
          columns={Math.min(tiles.length, 5)}
        />
      </Card>
    </div>
  );
}

/** "Edit Slack", "Edit email": the kind inside a sentence. */
function kindName(kind: Kind, plugin?: UsablePlugin): string {
  if (kind === "plugin") return plugin?.title ?? t("notifications.kind.plugin");
  return isChat(kind) ? CHAT[kind].name : t(`notifications.kind.${kind}`);
}

/** "Email", "Webhook": the kind alone, on a tile or as a form's title. */
function kindTitle(kind: (typeof BUILT_IN)[number]): string {
  return isChat(kind) ? CHAT[kind].name : t(`notifications.title.${kind}`);
}

/** The dot before a channel: green once it delivered, red while it fails, grey before anything. */
function tone(channel: NotificationChannel, test?: ChannelTestResult | "sending"): Tone {
  if (test === "sending") return "neutral";
  if (test?.ok) return "ok";
  if ((test && !test.ok) || channel.last_error) return "bad";
  return channel.last_sent_at ? "ok" : "neutral";
}

function Status({
  channel,
  test,
}: {
  channel: NotificationChannel;
  test?: ChannelTestResult | "sending";
}) {
  const now = new Date();
  if (test === "sending") return <span className={fleet.muted}>{t("notifications.sending")}</span>;
  if (test?.ok) {
    return (
      <>
        <Label tone="ok">{t("notifications.testSent")}</Label>{" "}
        <span className={fleet.muted}>
          {channel.kind === "email" ? t("notifications.checkEmail") : t("notifications.check")}
        </span>
      </>
    );
  }
  const error = test && !test.ok ? test.error : channel.last_error;
  if (error) {
    return (
      <>
        <Label tone="bad">{t("notifications.failing")}</Label>{" "}
        <span role={test ? "alert" : undefined} className={styles.failure}>
          {sendErrorText(error)}
        </span>
      </>
    );
  }
  if (channel.last_sent_at) {
    return (
      <>
        <Label tone="ok">{t("notifications.working")}</Label>{" "}
        <span className={fleet.muted}>
          {rich("notifications.lastSent", { time: <RelativeTime value={channel.last_sent_at} now={now} /> })}
        </span>
      </>
    );
  }
  return <span className={fleet.muted}>{t("notifications.nothingSent")}</span>;
}

/** The channels, one row each: where it sends, what it covers, how it went, and its buttons. */
function Channels({
  channels,
  tests,
  showScope,
  severalCustomers,
  onTest,
  onEdit,
  onDelete,
}: {
  channels: NotificationChannel[];
  tests: Record<string, ChannelTestResult | "sending">;
  showScope: boolean;
  severalCustomers: boolean;
  onTest: (id: string) => void;
  onEdit: (channel: NotificationChannel) => void;
  onDelete: (id: string) => Promise<void>;
}) {
  return (
    <RowList>
      {channels.map((c) => (
        <li key={c.id} className={styles.channel} aria-label={destination(c)}>
          <Dot tone={tone(c, tests[c.id])} />
          <div className={styles.channelText}>
            <div className={styles.channelTitle}>
              <strong>{destination(c)}</strong>
              {c.follow_up_only && <Tag>{t("notifications.followUpOnlyLabel")}</Tag>}
              {c.tag_id && <Tag>{t("notifications.tagged", { tag: c.tag_name ?? t("tags.select.gone") })}</Tag>}
            </div>
            <div className={styles.channelLine}>
              {showScope && (
                <>
                  <span className={fleet.muted}>{scopeName(c, severalCustomers)}</span>
                  <span className={fleet.muted} aria-hidden="true">
                    {" · "}
                  </span>
                </>
              )}
              <Status channel={c} test={tests[c.id]} />
            </div>
          </div>
          <div className={styles.channelActions}>
            <Button size="small" disabled={tests[c.id] === "sending"} onClick={() => onTest(c.id)}>
              {t("notifications.sendTest")}
            </Button>
            <Button size="small" onClick={() => onEdit(c)}>
              {t("notifications.editButton")}
            </Button>
            <InlineConfirm
              layout="row"
              trigger={t("notifications.delete")}
              triggerName={t("notifications.deleteName", { name: destination(c) })}
              title={t("notifications.delete.title")}
              consequence={t("notifications.delete.consequence")}
              confirmLabel={t("notifications.delete")}
              onConfirm={() => onDelete(c.id)}
              describeError={describeError}
            />
          </div>
        </li>
      ))}
    </RowList>
  );
}

/** A form's title: what is added ("Email", "Slack, Teams, Discord"), or "Edit Slack". */
function formTitle(kind: Kind, channel?: NotificationChannel, plugin?: UsablePlugin): string {
  if (channel) return t("notifications.edit", { kind: kindName(kind, plugin) });
  if (kind === "plugin") return plugin?.title ?? t("notifications.kind.plugin");
  return isChat(kind) ? t("notifications.title.chat") : t(`notifications.title.${kind}`);
}

function ChannelForm({
  editing,
  customers,
  sites,
  onCancel,
  onSaved,
}: {
  editing: Editing;
  customers: Customer[];
  sites: Site[];
  onCancel: () => void;
  onSaved: (channel: NotificationChannel) => void;
}) {
  const { channel, plugin } = editing;
  // A new chat channel picks its service in the form; a saved one keeps its own.
  const [kind, setKind] = useState<Kind>(editing.kind);
  const pluginSettings = channel?.kind === "plugin" ? channel.settings : null;
  const email = channel?.kind === "email" ? channel.settings : null;
  const hook = channel?.kind === "webhook" ? channel.settings : null;
  const chat = channel && isChat(channel.kind) ? (channel.settings as ChatSettings) : null;
  const [to, setTo] = useState(email?.to.join(", ") ?? "");
  const [host, setHost] = useState(email?.host ?? "");
  const [port, setPort] = useState(String(email?.port ?? 587));
  const [username, setUsername] = useState(email?.username ?? "");
  const [from, setFrom] = useState(email?.from ?? "");
  // The stored URL's path is never shown (ADR-0123): empty keeps it.
  const [url, setUrl] = useState("");
  const [name, setName] = useState(chat?.name ?? pluginSettings?.name ?? "");
  const [values, setValues] = useState<Record<string, string>>(
    () =>
      pluginSettings?.values ??
      Object.fromEntries((plugin?.settings ?? []).filter((s) => s.default).map((s) => [s.key, s.default!])),
  );
  const [secrets, setSecrets] = useState<Record<string, string>>({});
  const [secret, setSecret] = useState("");
  const [followUpOnly, setFollowUpOnly] = useState(channel?.follow_up_only ?? false);
  const [tagId, setTagId] = useState(channel?.tag_id ?? "");
  const allTags = useTags();
  const [chosen, setChosen] = useState<string | null>(null);
  const [help, setHelp] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const id = useId();
  const kept = channel?.has_secret ? t("notifications.kept") : undefined;
  const scopes = channelScopes(useMe(), customers, sites, channel).filter(
    (s) => !plugin || pluginAllows(plugin, s, sites),
  );
  const wanted = chosen ?? (channel ? scopeValue(channel) : scopes[0]?.value);
  const scope = scopes.find((s) => s.value === wanted);
  const service = isChat(kind) ? CHAT[kind] : null;
  // A global tag, or one of the customer it covers (ADR-0240).
  const covered = scope?.customer_id ?? sites.find((s) => s.id === scope?.site_id)?.customer_id ?? null;
  const tags = tagsFor(allTags, covered);
  const choose = (value: string) => {
    setChosen(value);
    setTagId("");
  };

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!scope) return;
    setBusy(true);
    setError(null);
    const common = {
      secret: secret || null,
      customer_id: scope.customer_id,
      site_id: scope.site_id,
      follow_up_only: followUpOnly,
      // Absent is none: a change without it takes the tag off.
      ...(tagId && { tag_id: tagId }),
    };
    const typed = Object.entries(secrets).filter(([, v]) => v !== "");
    const body: NotificationChannelRequest =
      kind === "plugin"
        ? {
            kind,
            settings: {
              plugin: plugin?.name ?? pluginSettings?.plugin ?? "",
              name,
              values: Object.fromEntries(Object.entries(values).filter(([, v]) => v !== "")),
            },
            ...common,
            secret: typed.length > 0 ? JSON.stringify(Object.fromEntries(typed)) : null,
          }
        : kind === "email"
          ? {
              kind,
              settings: {
                to: to.split(/[,;\s]+/).filter(Boolean),
                host,
                port: Number(port),
                username,
                from,
              },
              ...common,
            }
          : isChat(kind)
            ? { kind, settings: { name }, ...common }
            : { kind: "webhook", settings: { url }, ...common };
    try {
      const saved = channel
        ? await api.updateNotificationChannel(channel.id, body)
        : await api.createNotificationChannel(body);
      onSaved(saved);
    } catch (e) {
      setError(apiMessage(e, 400));
      setBusy(false);
    }
  }

  let fields: ReactNode;
  if (kind === "plugin") {
    fields = plugin ? (
      <>
        {plugin.description && <p className={styles.hint}>{plugin.description}</p>}
        {plugin.settings.map((setting) => (
          <Field
            key={setting.key}
            label={setting.label}
            optional={setting.required ? undefined : t("notifications.optionalMark")}
            hint={
              setting.type === "secret"
                ? `${setting.help ? `${setting.help} ` : ""}${t("notifications.stored")}`
                : setting.help || undefined
            }
          >
            {setting.type === "secret" ? (
              <input
                className={fieldClass}
                type="password"
                autoComplete="new-password"
                required={setting.required && !channel?.has_secret}
                value={secrets[setting.key] ?? ""}
                onChange={(e) => setSecrets((s) => ({ ...s, [setting.key]: e.target.value }))}
                placeholder={kept}
              />
            ) : (
              <input
                className={fieldClass}
                type={setting.type === "url" ? "url" : setting.type === "number" ? "number" : "text"}
                required={setting.required}
                spellCheck={false}
                value={values[setting.key] ?? ""}
                onChange={(e) => setValues((v) => ({ ...v, [setting.key]: e.target.value }))}
              />
            )}
          </Field>
        ))}
        <Field label={t("notifications.name")} optional={t("notifications.optionalMark")} hint={t("notifications.nameNote")}>
          <input
            className={fieldClass}
            autoComplete="off"
            maxLength={80}
            value={name}
            onChange={(e) => setName(e.target.value)}
          />
        </Field>
      </>
    ) : (
      <p className={fleet.error} role="alert">
        {t("notifications.pluginGone")}
      </p>
    );
  } else if (kind === "email") {
    fields = (
      <>
        <Field label={t("notifications.sendTo")}>
          <input
            className={fieldClass}
            required
            value={to}
            onChange={(e) => setTo(e.target.value)}
            placeholder="ops@example.com, oncall@example.com"
          />
        </Field>
        <FormCell>
          <FieldRow columns="minmax(0, 1fr) 90px">
            <Field label={t("notifications.mailServer")}>
              <input
                className={fieldClass}
                required
                value={host}
                onChange={(e) => setHost(e.target.value)}
                placeholder="smtp.example.com"
              />
            </Field>
            <Field label={t("notifications.port")}>
              <input
                className={fieldClass}
                type="number"
                min={1}
                max={65535}
                required
                value={port}
                onChange={(e) => setPort(e.target.value)}
                aria-describedby={`${id}-port`}
              />
            </Field>
          </FieldRow>
          <p id={`${id}-port`} className={styles.hint}>
            {t("notifications.portNote")}
          </p>
        </FormCell>
        <Advanced
          summary={t("notifications.credentials")}
          note={t("notifications.optionalWord")}
          open={Boolean(email?.username || email?.from || channel?.has_secret)}
        >
          <Field label={t("notifications.username")}>
            <input
              className={fieldClass}
              autoComplete="off"
              value={username}
              onChange={(e) => setUsername(e.target.value)}
              placeholder={t("notifications.usernamePlaceholder")}
            />
          </Field>
          <Field label={t("notifications.password")} hint={t("notifications.storedShort")}>
            <input
              className={fieldClass}
              type="password"
              autoComplete="new-password"
              value={secret}
              onChange={(e) => setSecret(e.target.value)}
              placeholder={kept}
            />
          </Field>
          <Field label={t("notifications.sender")}>
            <input
              className={fieldClass}
              value={from}
              onChange={(e) => setFrom(e.target.value)}
              placeholder={t("notifications.senderPlaceholder")}
            />
          </Field>
        </Advanced>
      </>
    );
  } else if (service) {
    fields = (
      <>
        {!channel && (
          <SegmentedControl<ChatKind>
            label={t("notifications.service")}
            options={(Object.keys(CHAT) as ChatKind[]).map((k) => ({ value: k, label: CHAT[k].name }))}
            value={kind as ChatKind}
            onChange={setKind}
            className={styles.service}
          />
        )}
        <FormCell>
          <Field label={t("notifications.webhookUrl")}>
            {/* The whole URL is the secret (ADR-0077): masked like a password. */}
            <input
              className={fieldClass}
              type="password"
              required={!channel}
              autoComplete="new-password"
              spellCheck={false}
              value={secret}
              onChange={(e) => setSecret(e.target.value)}
              placeholder={kept ?? service.placeholder}
              aria-describedby={help ? `${id}-stored ${id}-help` : `${id}-stored`}
            />
          </Field>
          <div className={styles.noteLine}>
            <p id={`${id}-stored`} className={styles.small}>
              {t("notifications.stored")}
            </p>
            <Button
              size="small"
              aria-expanded={help}
              aria-controls={`${id}-help`}
              onClick={() => setHelp(!help)}
            >
              {t("notifications.whereToFind")}
            </Button>
          </div>
          {help && (
            <p id={`${id}-help`} className={styles.help}>
              {chatHelp(kind as ChatKind)}
            </p>
          )}
        </FormCell>
        <Field label={t("notifications.name")} optional={t("notifications.optionalMark")} hint={t("notifications.nameNote")}>
          <input
            className={fieldClass}
            autoComplete="off"
            maxLength={80}
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="#ops-alerts"
          />
        </Field>
      </>
    );
  } else {
    fields = (
      <>
        <Field label={t("notifications.url")} hint={t("notifications.urlNote")}>
          <input
            className={fieldClass}
            type="url"
            required={!hook}
            spellCheck={false}
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            placeholder={
              hook ? t("notifications.urlKept", { origin: hook.origin }) : "https://hooks.example.com/monitorflow"
            }
          />
        </Field>
        {/* Not a `Field`: the Generate button cannot sit inside the label. */}
        <FormCell>
          <label htmlFor={`${id}-secret`} className={styles.label}>
            {t("notifications.signingSecret")}{" "}
            <span className={styles.optional}>{t("notifications.optionalMark")}</span>
          </label>
          <div className={styles.inline}>
            <input
              id={`${id}-secret`}
              className={fieldClass}
              autoComplete="off"
              spellCheck={false}
              value={secret}
              onChange={(e) => setSecret(e.target.value)}
              placeholder={kept}
              aria-describedby={`${id}-signing`}
            />
            <Button onClick={() => setSecret(newSecret())}>{t("notifications.generate")}</Button>
          </div>
          <p id={`${id}-signing`} className={styles.hint}>
            {t("notifications.signingNote")}
          </p>
        </FormCell>
      </>
    );
  }

  return (
    <FormCard title={formTitle(kind, channel, plugin)} onSubmit={(e) => void submit(e)}>
      {fields}
      <div className={styles.audience}>
        {scopes.length > 1 ? (
          <div className={styles.line}>
            <span id={`${id}-for`} className={fleet.settingLabel}>
              {t("notifications.notifyAbout")}
            </span>
            {scopes.length <= 3 ? (
              <SegmentedControl
                labelledBy={`${id}-for`}
                options={scopes.map((s) => ({ value: s.value, label: s.label }))}
                value={wanted ?? ""}
                onChange={choose}
              />
            ) : (
              <select
                className={cx(fieldClass, styles.scope)}
                value={wanted}
                onChange={(e) => choose(e.target.value)}
                aria-labelledby={`${id}-for`}
                aria-describedby={`${id}-scope`}
              >
                {scopes.map((s) => (
                  <option key={s.value} value={s.value}>
                    {s.label}
                  </option>
                ))}
              </select>
            )}
          </div>
        ) : null}
        {scope && (scopes.length > 1 || scope.value !== "everything") && (
          <p id={`${id}-scope`} className={styles.small}>
            {scope.note}
          </p>
        )}
        {(tags.length > 0 || tagId) && (
          <div className={styles.line}>
            <span id={`${id}-tag`} className={fleet.settingLabel}>
              {t("tags.select.label")}
            </span>
            <TagSelect tags={tags} value={tagId} onChange={setTagId} aria-labelledby={`${id}-tag`} className={cx(fieldClass, styles.scope)} />
          </div>
        )}
        <div className={styles.line}>
          <div className={fleet.settingText}>
            <span id={`${id}-follow`} className={fleet.settingLabel}>
              {t("notifications.followUpOnlyLabel")}
            </span>
            <p id={`${id}-follow-note`} className={fleet.settingNote}>
              {t("notifications.followUpOnlyNote")}
            </p>
          </div>
          <Switch
            checked={followUpOnly}
            onChange={setFollowUpOnly}
            aria-labelledby={`${id}-follow`}
            aria-describedby={`${id}-follow-note`}
          />
        </div>
      </div>
      <FormActions>
        <Button type="submit" variant="k" disabled={busy || !scope}>
          {busy ? t("notifications.saving") : t("notifications.saveAndTest")}
        </Button>
        <Button variant="ghost" onClick={onCancel} disabled={busy}>
          {t("notifications.cancel")}
        </Button>
      </FormActions>
      {error && (
        <p className={fleet.error} role="alert">
          {error}
        </p>
      )}
    </FormCard>
  );
}
