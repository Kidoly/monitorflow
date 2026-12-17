import type {
  AiSettings,
  ApiKey,
  BackupsView,
  CertificateAuthorityView,
  InstallKeyList,
  IntegrationList,
  LicenseView,
  NotificationChannel,
  Relay,
  ServerUpdateView,
  Site,
  UserAccount,
} from "@/lib/api";
import { t } from "@/i18n";
import { authorityNotice, authorityStatus } from "@/lib/certificateAuthority";
import { formatDay as formatLicenseDay, licenseNotice, tierName, tierOf } from "@/lib/license";
import { inProgress } from "@/lib/serverUpdate";
import { formatDay } from "@/components/ui/time";
import type { Tone } from "@/components/ui/tone";

import type { SettingsId } from "./catalogue";

/**
 * What the Settings page says above its list of a page that needs
 * someone: what goes wrong, what to do, and the button that leads there.
 */
export interface SettingsAlert {
  /** What happens, or does not, because of it: "Nobody is told about critical incidents". */
  title: string;
  /** What is wrong and what to do. */
  detail?: string;
  /** The words of the button to the page: "Add a channel". */
  action: string;
}

/**
 * Where a settings page stands, from what the web interface already reads:
 * a few words at the right of its row ("2 sites", "Up to date"), the value
 * of its tile for the pages the top of Settings sums up, and what to do
 * when it needs someone. `warn` and `bad` need someone, and put a badge on
 * Settings.
 */
export interface SettingsStatus {
  text: string;
  tone: Tone;
  /** The value of its tile, in the same tone: "0.15.0 · up to date". */
  tile?: string;
  /** Set with `warn` and `bad`. */
  alert?: SettingsAlert;
}

export type SettingsStatuses = Partial<Record<SettingsId, SettingsStatus>>;

/** Whether a status asks for someone. */
export const needsAttention = (status: SettingsStatus | undefined): boolean =>
  status?.tone === "warn" || status?.tone === "bad";

/** The worst tone among statuses that need someone, or null. */
export function attention(statuses: SettingsStatuses): { count: number; tone: "warn" | "bad" } | null {
  const pressing = Object.values(statuses).filter(needsAttention);
  if (pressing.length === 0) return null;
  return { count: pressing.length, tone: pressing.some((s) => s.tone === "bad") ? "bad" : "warn" };
}

/** The pages among `ids` that need someone: critical ones first, each tone in the order of `ids`. */
export function pressingFirst(statuses: SettingsStatuses, ids: SettingsId[]): SettingsId[] {
  const toned = (tone: Tone) => ids.filter((id) => statuses[id]?.tone === tone);
  return [...toned("bad"), ...toned("warn")];
}

/** "Aujourd’hui 08:44" at the start of a tile, where "aujourd’hui 08:44" reads inside a sentence. */
const capitalized = (text: string) => text.charAt(0).toLocaleUpperCase() + text.slice(1);

/** "3 sites", or "2 customers · 5 sites" for someone who sees several customers (`multiCustomer`). */
export function sitesStatus(sites: Site[], multiCustomer: boolean): SettingsStatus {
  const text = t("settings.status.sites", { count: sites.length });
  if (!multiCustomer) return { text, tone: "neutral" };
  const customers = new Set(sites.map((s) => s.customer_id)).size;
  return { text: `${t("settings.status.customers", { count: customers })} · ${text}`, tone: "neutral" };
}

/** Relays waiting for confirmation first, then those offline, then "3 connected". */
export function relaysStatus(relays: Relay[]): SettingsStatus {
  const current = relays.filter((r) => !r.revoked_at);
  if (current.length === 0) return { text: t("settings.status.noRelay"), tone: "neutral" };
  const action = t("settings.alert.seeRelays");
  const waiting = current.filter((r) => r.pending_names).length;
  if (waiting > 0) {
    return {
      text: t("settings.status.relaysWaiting", { count: waiting }),
      tone: "warn",
      alert: {
        title: t("settings.alert.relaysWaiting", { count: waiting }),
        detail: t("settings.alert.relaysWaitingDetail", { count: waiting }),
        action,
      },
    };
  }
  const online = current.filter((r) => r.status === "online").length;
  if (online < current.length) {
    const offline = current.length - online;
    return {
      text: t("settings.status.relaysSomeConnected", { online, count: current.length }),
      tone: "warn",
      alert: {
        title: t("settings.alert.relaysOffline", { count: offline }),
        detail: t("settings.alert.relaysOfflineDetail", { count: offline }),
        action,
      },
    };
  }
  return { text: t("settings.status.relaysConnected", { count: online }), tone: "ok" };
}

/** Servers waiting for approval first, then the install commands that work. */
export function addServersStatus(list: InstallKeyList): SettingsStatus {
  const waiting = list.pending_hosts.length;
  if (waiting > 0) {
    return {
      text: t("settings.status.serversWaiting", { count: waiting }),
      tone: "warn",
      alert: {
        title: t("settings.alert.serversWaiting", { count: waiting }),
        detail: t("settings.alert.serversWaitingDetail", { count: waiting }),
        action: t("settings.alert.review"),
      },
    };
  }
  const active = list.keys.filter((k) => k.state === "active").length;
  return {
    text: active === 0 ? t("settings.status.noInstallCommand") : t("settings.status.installCommands", { count: active }),
    tone: "neutral",
  };
}

/** The authority page's headline, shorter when all is well; machines that need a new install come first. */
export function authorityLine(view: CertificateAuthorityView): SettingsStatus {
  const notice = authorityNotice(view);
  const alert = notice
    ? { title: t("settings.alert.authority"), detail: notice, action: t("shell.authority.see") }
    : undefined;
  if (view.cut_off.length > 0) {
    const text = t("settings.status.newInstall", { count: view.cut_off.length });
    return { text, tone: "bad", tile: text, alert };
  }
  const [text, tone] = authorityStatus(view);
  if (tone === "ok") {
    // A string: the year is not a number to group by thousands.
    const year = String(new Date(view.expires_at).getFullYear());
    return { text: t("settings.status.valid"), tone, tile: t("settings.status.validUntil", { year }) };
  }
  return { text, tone, tile: text, alert: tone === "warn" || tone === "bad" ? alert : undefined };
}

/** Channels whose last delivery failed, else how many there are. */
export function notificationsStatus(channels: NotificationChannel[]): SettingsStatus {
  const failing = channels.filter((c) => c.last_error).length;
  if (failing > 0) {
    return {
      text: t("settings.status.channelsFailing", { count: failing }),
      tone: "warn",
      alert: {
        title: t("settings.alert.channelsFailing", { count: failing }),
        detail: t("settings.alert.channelsFailingDetail", { count: failing }),
        action: t("settings.alert.seeChannels"),
      },
    };
  }
  // Nobody hears about incidents without a channel: a problem, not a count.
  if (channels.length === 0) {
    return {
      text: t("settings.status.noChannel"),
      tone: "bad",
      alert: {
        title: t("settings.alert.noChannel"),
        detail: t("settings.alert.noChannelDetail"),
        action: t("settings.alert.addChannel"),
      },
    };
  }
  return { text: t("settings.status.channels", { count: channels.length }), tone: "neutral" };
}

/** Turned-off integrations, then failing ones, else how many there are. */
export function integrationsStatus(list: IntegrationList): SettingsStatus | undefined {
  const { endpoints } = list;
  if (endpoints.length === 0) return undefined;
  const action = t("settings.alert.seeIntegrations");
  const off = endpoints.filter((e) => e.state === "disabled").length;
  if (off > 0) {
    return {
      text: t("settings.status.integrationsOff", { count: off }),
      tone: "bad",
      alert: {
        title: t("settings.alert.integrationsOff", { count: off }),
        detail: t("settings.alert.integrationsOffDetail", { count: off }),
        action,
      },
    };
  }
  const failing = endpoints.filter((e) => e.failing_since).length;
  if (failing > 0) {
    return {
      text: t("settings.status.integrationsFailing", { count: failing }),
      tone: "warn",
      alert: {
        title: t("settings.alert.integrationsFailing", { count: failing }),
        detail: t("settings.alert.integrationsFailingDetail", { count: failing }),
        action,
      },
    };
  }
  return { text: t("settings.status.integrations", { count: endpoints.length }), tone: "neutral" };
}

/** "5 users · 1 invited". */
export function usersStatus(users: UserAccount[]): SettingsStatus {
  const active = users.filter((u) => u.state === "active").length;
  const invited = users.filter((u) => u.state === "invited").length;
  const parts = [t("settings.status.users", { count: active }), invited > 0 && t("settings.status.invited", { count: invited })];
  return { text: parts.filter(Boolean).join(" · "), tone: "neutral" };
}

/** Keys that still work. */
export function apiKeysStatus(keys: ApiKey[], now: Date): SettingsStatus {
  const working = keys.filter((k) => k.expires_at === null || Date.parse(k.expires_at) > now.getTime()).length;
  return { text: working === 0 ? t("settings.status.noApiKey") : t("settings.status.apiKeys", { count: working }), tone: "neutral" };
}

/** "On", its tile the model; or "Off". */
export function aiStatus(ai: AiSettings): SettingsStatus {
  return ai.enabled
    ? { text: t("settings.status.aiOn"), tone: "ok", tile: ai.model }
    : { text: t("settings.status.aiOff"), tone: "neutral", tile: t("settings.status.aiOff") };
}

/** Installed plugins, and those turned off. */
export function pluginsStatus(plugins: { enabled: boolean }[]): SettingsStatus {
  if (plugins.length === 0) return { text: t("settings.status.noPlugin"), tone: "neutral" };
  const off = plugins.filter((p) => !p.enabled).length;
  const parts = [
    t("settings.status.pluginsInstalled", { count: plugins.length }),
    off > 0 && t("settings.status.pluginsOff", { count: off }),
  ];
  return { text: parts.filter(Boolean).join(" · "), tone: "neutral" };
}

/** A failed update, one under way, a newer release, or up to date; the tile names the version it runs. */
export function serverUpdateStatus(view: ServerUpdateView): SettingsStatus {
  const run = view.update;
  const running = view.running_version;
  if (inProgress(run, view.requested)) {
    const text = run ? t("settings.status.updatingTo", { version: run.to }) : t("settings.status.updating");
    return { text: t("settings.status.updating"), tone: "info", tile: text };
  }
  if (run && (run.state === "failed" || run.state === "rolled_back")) {
    return {
      text: t("settings.status.updateFailed"),
      tone: "bad",
      tile: `${running} · ${t("settings.status.updateFailedShort")}`,
      alert: {
        title: t("settings.alert.updateFailed", { version: run.to }),
        detail: t("shell.update.running", { version: running }),
        action: t("settings.alert.seeUpdate"),
      },
    };
  }
  if (view.available) {
    const available = t("settings.status.updateAvailable", { version: view.available.version });
    return {
      text: available,
      tone: "warn",
      tile: `${running} · ${available}`,
      alert: {
        title: t("settings.alert.updateAvailable", { version: view.available.version }),
        detail: t("shell.update.running", { version: running }),
        action: t("shell.update.review"),
      },
    };
  }
  return { text: t("settings.status.upToDate"), tone: "ok", tile: `${running} · ${t("settings.status.upToDateShort")}` };
}

/** A daily backup older than this is late. */
const LATE_MS = 36 * 60 * 60 * 1000;

/** "OK", its tile when the last one ran; or what went wrong. */
export function backupsStatus(view: BackupsView, now: Date): SettingsStatus {
  const action = t("settings.alert.seeBackups");
  if (!view.enabled) {
    const text = t("settings.status.backupsOff");
    return { text, tone: "neutral", tile: text };
  }
  if (view.last?.state === "running") {
    const text = t("settings.status.backingUp");
    return { text, tone: "info", tile: text };
  }
  if (view.last?.state === "failed") {
    const text = t("settings.status.backupFailed");
    return {
      text,
      tone: "bad",
      tile: text,
      alert: { title: t("settings.alert.backupFailed"), detail: t("settings.alert.backupFailedDetail"), action },
    };
  }
  if (!view.last_success_at) {
    const text = t("settings.status.noBackup");
    return {
      text,
      tone: "warn",
      tile: text,
      alert: { title: t("settings.alert.noBackup"), detail: t("settings.alert.noBackupDetail"), action },
    };
  }
  const at = new Date(view.last_success_at);
  const day = formatDay(at, now);
  if (now.getTime() - at.getTime() > LATE_MS) {
    return {
      text: t("settings.status.lastBackupLate", { day }),
      tone: "warn",
      tile: capitalized(day),
      alert: { title: t("settings.alert.backupLate", { day }), detail: t("settings.alert.backupLateDetail"), action },
    };
  }
  return { text: t("settings.status.backupOk"), tone: "ok", tile: capitalized(day) };
}

/**
 * Where the license key stands. Without central servers added, an expired
 * key changes nothing, so it does not ask for anyone.
 */
export function licenseStatus(view: LicenseView): SettingsStatus | undefined {
  if (!view.available) return undefined;
  const added = (view.added?.length ?? 0) > 0;
  const expires = view.license ? formatLicenseDay(view.license.expires) : null;
  // What the notice above every other page says, once central servers were added (ADR-0100).
  const notice = licenseNotice(view);
  const enterprise = !view.license || tierOf(view.license) === "enterprise";
  const alert = notice
    ? {
        title: view.state === "expires_soon" && enterprise ? t("settings.alert.licenseExpires") : t("settings.alert.license"),
        detail: notice,
        action: t("shell.license.see"),
      }
    : undefined;
  switch (view.state) {
    case "valid":
      return {
        text:
          view.license && expires
            ? t("settings.status.planUntil", { plan: tierName(tierOf(view.license)), day: expires })
            : t("settings.status.valid"),
        // A plan without the Enterprise edition does not cover the central servers added.
        tone: alert ? "bad" : "ok",
        alert,
      };
    case "expires_soon":
      return {
        text: expires ? t("settings.status.expiresOn", { day: expires }) : t("settings.status.expiresSoon"),
        tone: added ? "warn" : "neutral",
        alert,
      };
    case "expired":
      return {
        text: expires ? t("settings.status.expiredOn", { day: expires }) : t("settings.status.expired"),
        tone: added ? "bad" : "neutral",
        alert,
      };
    case "invalid":
      return { text: t("settings.status.keyInvalid"), tone: added ? "bad" : "neutral", alert };
    default:
      // Without a key and nothing added: the free edition, said calmly (ADR-0147).
      return added
        ? { text: t("settings.status.noLicense"), tone: "bad", alert }
        : { text: t("settings.status.community"), tone: "neutral" };
  }
}
