import { type PlainKey, t } from "@/i18n";
import type { Me } from "@/lib/api";
import { administersEverything, isAdministrator, multiCustomer } from "@/lib/me";
import {
  AI_SETTINGS_PATH,
  API_KEYS_PATH,
  BACKUPS_PATH,
  CERTIFICATE_AUTHORITY_PATH,
  GENERAL_SETTINGS_PATH,
  IMPORT_PATH,
  INTEGRATIONS_PATH,
  LICENSE_PATH,
  NOTIFICATIONS_PATH,
  PLUGINS_PATH,
  PREFERENCES_PATH,
  RELAYS_PATH,
  SERVER_UPDATE_PATH,
  SETTINGS_PATH,
  SIGN_IN_PATH,
  SITES_PATH,
  SNMP_LIBRARY_PATH,
  TAGS_PATH,
  TOKENS_PATH,
  USERS_PATH,
} from "@/lib/routes";

import type { IconName } from "../shell/icons";

export type SettingsId =
  | "preferences"
  | "sites"
  | "tags"
  | "relays"
  | "add-servers"
  | "import"
  | "certificate-authority"
  | "notifications"
  | "integrations"
  | "snmp"
  | "users"
  | "sign-in"
  | "api-keys"
  | "ai"
  | "plugins"
  | "general"
  | "server-update"
  | "backups"
  | "license";

export interface SettingsEntry {
  id: SettingsId;
  label: PlainKey;
  /** One line under the name, six words at most; `me` changes it where the words depend on what they see. */
  description?: (me: Me) => string;
  href: string;
  icon: IconName;
  /** More words the search finds it by, not shown. */
  keywords?: PlainKey;
  /** UX only, like the sidebar's: the API refuses what the roles do not allow. */
  visible?: (me: Me) => boolean;
  /** The person's own, for everyone; the others need an administrator role. */
  personal?: boolean;
}

export interface SettingsGroup {
  heading: PlainKey;
  /** The column of the Settings page it sits in on a wide screen. */
  column: 1 | 2;
  entries: SettingsEntry[];
}

const text = (key: PlainKey) => () => t(key);

/**
 * Every settings page, in groups, in the order the Settings page and its
 * sidebar show them: the left column's groups first, then the right one's,
 * which is also the order of the single column on a narrow screen.
 */
export const SETTINGS_GROUPS: SettingsGroup[] = [
  {
    heading: "settings.group.fleet",
    column: 1,
    entries: [
      {
        id: "sites",
        label: "settings.sites.label",
        description: (me) =>
          multiCustomer(me) ? t("settings.sites.descriptionCustomers") : t("settings.sites.description"),
        href: SITES_PATH,
        icon: "sites",
        keywords: "settings.sites.keywords",
      },
      {
        id: "tags",
        label: "settings.tags.label",
        description: text("settings.tags.description"),
        href: TAGS_PATH,
        icon: "tag",
        keywords: "settings.tags.keywords",
      },
      {
        id: "add-servers",
        label: "settings.addServers.label",
        description: text("settings.addServers.description"),
        href: TOKENS_PATH,
        icon: "tokens",
        keywords: "settings.addServers.keywords",
      },
      {
        id: "relays",
        label: "settings.relays.label",
        description: text("settings.relays.description"),
        href: RELAYS_PATH,
        icon: "relays",
      },
      {
        id: "import",
        label: "settings.import.label",
        description: text("settings.import.description"),
        href: IMPORT_PATH,
        icon: "tokens",
        keywords: "settings.import.keywords",
      },
    ],
  },
  {
    heading: "settings.group.alerting",
    column: 1,
    entries: [
      {
        id: "notifications",
        label: "settings.notifications.label",
        description: text("settings.notifications.description"),
        href: NOTIFICATIONS_PATH,
        icon: "bell",
        keywords: "settings.notifications.keywords",
      },
      {
        id: "snmp",
        label: "settings.snmp.label",
        description: text("settings.snmp.description"),
        href: SNMP_LIBRARY_PATH,
        icon: "reports",
        keywords: "settings.snmp.keywords",
      },
      {
        id: "integrations",
        label: "settings.integrations.label",
        description: text("settings.integrations.description"),
        href: INTEGRATIONS_PATH,
        icon: "integrations",
        keywords: "settings.integrations.keywords",
      },
    ],
  },
  {
    heading: "settings.group.extensions",
    column: 1,
    entries: [
      {
        id: "ai",
        label: "settings.ai.label",
        description: text("settings.ai.description"),
        href: AI_SETTINGS_PATH,
        icon: "ai",
        keywords: "settings.ai.keywords",
        visible: administersEverything,
      },
      {
        id: "plugins",
        label: "settings.plugins.label",
        description: text("settings.plugins.description"),
        href: PLUGINS_PATH,
        icon: "plugin",
        keywords: "settings.plugins.keywords",
        visible: administersEverything,
      },
    ],
  },
  {
    heading: "settings.group.access",
    column: 2,
    entries: [
      {
        id: "users",
        label: "settings.users.label",
        description: text("settings.users.description"),
        href: USERS_PATH,
        icon: "users",
        keywords: "settings.users.keywords",
      },
      {
        id: "sign-in",
        label: "settings.signIn.label",
        description: text("settings.signIn.description"),
        href: SIGN_IN_PATH,
        icon: "signIn",
        keywords: "settings.signIn.keywords",
        visible: administersEverything,
      },
      {
        id: "api-keys",
        label: "settings.apiKeys.label",
        description: text("settings.apiKeys.description"),
        href: API_KEYS_PATH,
        icon: "tokens",
        keywords: "settings.apiKeys.keywords",
      },
      {
        id: "certificate-authority",
        label: "settings.certificateAuthority.label",
        description: text("settings.certificateAuthority.description"),
        href: CERTIFICATE_AUTHORITY_PATH,
        icon: "authority",
        keywords: "settings.certificateAuthority.keywords",
        visible: administersEverything,
      },
    ],
  },
  {
    heading: "settings.group.system",
    column: 2,
    entries: [
      {
        id: "general",
        label: "settings.general.label",
        description: text("settings.general.description"),
        href: GENERAL_SETTINGS_PATH,
        icon: "settings",
        keywords: "settings.general.keywords",
        visible: administersEverything,
      },
      {
        id: "server-update",
        label: "settings.serverUpdate.label",
        description: text("settings.serverUpdate.description"),
        href: SERVER_UPDATE_PATH,
        icon: "update",
        keywords: "settings.serverUpdate.keywords",
        visible: administersEverything,
      },
      {
        id: "backups",
        label: "settings.backups.label",
        description: text("settings.backups.description"),
        href: BACKUPS_PATH,
        icon: "backups",
        keywords: "settings.backups.keywords",
        visible: administersEverything,
      },
      {
        id: "license",
        label: "settings.license.label",
        description: text("settings.license.description"),
        keywords: "settings.license.keywords",
        href: LICENSE_PATH,
        icon: "license",
        visible: administersEverything,
      },
    ],
  },
  {
    heading: "settings.group.personal",
    column: 2,
    entries: [
      {
        id: "preferences",
        label: "settings.preferences.label",
        description: text("settings.preferences.description"),
        href: PREFERENCES_PATH,
        icon: "personalize",
        keywords: "settings.preferences.keywords",
        personal: true,
      },
    ],
  },
];

/**
 * The groups and entries `me` sees, empty groups dropped: everyone has
 * their Preferences, under My account (ADR-0137); the other pages need an administrator
 * role, as the Administration section did. UX only.
 */
export function visibleSettings(me: Me): SettingsGroup[] {
  const sees = (entry: SettingsEntry) => entry.personal || (isAdministrator(me) && (entry.visible?.(me) ?? true));
  return SETTINGS_GROUPS.map((group) => ({ ...group, entries: group.entries.filter(sees) })).filter(
    (group) => group.entries.length > 0,
  );
}

/**
 * The entries whose name, description or keywords, in the active language,
 * hold every word of `query`, ignoring case; a group whose heading matches keeps all of its
 * entries. Empty groups are dropped.
 */
export function filterSettings(groups: SettingsGroup[], query: string, me: Me): SettingsGroup[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return groups;
  return groups
    .map((group) => {
      if (words.every((w) => t(group.heading).toLowerCase().includes(w))) return group;
      const entries = group.entries.filter((entry) => {
        const keywords = entry.keywords ? t(entry.keywords) : "";
        const haystack = `${t(entry.label)} ${entry.description?.(me) ?? ""} ${keywords}`.toLowerCase();
        return words.every((w) => haystack.includes(w));
      });
      return { ...group, entries };
    })
    .filter((group) => group.entries.length > 0);
}

/** The settings entry `pathname` is on or under, if any. */
export function currentSettingsEntry(pathname: string): SettingsEntry | undefined {
  return SETTINGS_GROUPS.flatMap((g) => g.entries).find((entry) => pathname.startsWith(entry.href));
}

/** Whether `pathname` is a settings page, not the Settings list itself. */
export const insideSettings = (pathname: string): boolean =>
  pathname.startsWith(SETTINGS_PATH) && pathname !== SETTINGS_PATH && pathname !== SETTINGS_PATH.slice(0, -1);
