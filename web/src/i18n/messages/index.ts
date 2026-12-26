import type { Message } from "../catalog";

import * as ai from "./ai";
import * as apiKeys from "./apiKeys";
import * as auth from "./auth";
import * as authority from "./authority";
import * as autoUpdate from "./autoUpdate";
import * as backups from "./backups";
import * as campaigns from "./campaigns";
import * as checks from "./checks";
import * as cloud from "./cloud";
import * as common from "./common";
import * as dashboards from "./dashboards";
import * as dependencies from "./dependencies";
import * as devices from "./devices";
import * as discovery from "./discovery";
import * as display from "./display";
import * as exclusions from "./exclusions";
import * as fleet from "./fleet";
import * as flows from "./flows";
import * as followUp from "./followUp";
import * as format from "./format";
import * as imports from "./imports";
import * as incidents from "./incidents";
import * as install from "./install";
import * as integrations from "./integrations";
import * as inventory from "./inventory";
import * as license from "./license";
import * as maintenance from "./maintenance";
import * as maps from "./maps";
import * as mirrors from "./mirrors";
import * as mobile from "./mobile";
import * as monitoring from "./monitoring";
import * as notifications from "./notifications";
import * as onCall from "./onCall";
import * as pages from "./pages";
import * as plugins from "./plugins";
import * as processes from "./processes";
import * as psa from "./psa";
import * as relays from "./relays";
import * as registry from "./registry";
import * as remediation from "./remediation";
import * as files from "./files";
import * as remote from "./remote";
import * as repositories from "./repositories";
import * as reports from "./reports";
import * as repositoriesOn from "./repositoriesOn";
import * as rollback from "./rollback";
import * as services from "./services";
import * as rules from "./rules";
import * as scripts from "./scripts";
import * as sendErrors from "./sendErrors";
import * as sensors from "./sensors";
import * as serverReasons from "./serverReasons";
import * as server from "./server";
import * as serverUpdate from "./serverUpdate";
import * as settings from "./settings";
import * as shell from "./shell";
import * as signIn from "./signIn";
import * as silences from "./silences";
import * as sites from "./sites";
import * as tags from "./tags";
import * as snmp from "./snmp";
import * as ui from "./ui";
import * as users from "./users";
import * as virtualization from "./virtualization";
import * as wazuh from "./wazuh";

// One file per area of the interface, English and French side by side.
// An area added here is typed into `MessageKey`.
export const en = {
  ai: ai.en,
  apiKeys: apiKeys.en,
  auth: auth.en,
  authority: authority.en,
  autoUpdate: autoUpdate.en,
  backups: backups.en,
  campaigns: campaigns.en,
  checks: checks.en,
  cloud: cloud.en,
  common: common.en,
  dashboards: dashboards.en,
  dependencies: dependencies.en,
  devices: devices.en,
  discovery: discovery.en,
  display: display.en,
  exclusions: exclusions.en,
  fleet: fleet.en,
  flows: flows.en,
  followUp: followUp.en,
  format: format.en,
  imports: imports.en,
  incidents: incidents.en,
  install: install.en,
  integrations: integrations.en,
  inventory: inventory.en,
  license: license.en,
  maintenance: maintenance.en,
  maps: maps.en,
  mirrors: mirrors.en,
  mobile: mobile.en,
  monitoring: monitoring.en,
  notifications: notifications.en,
  onCall: onCall.en,
  pages: pages.en,
  plugins: plugins.en,
  processes: processes.en,
  psa: psa.en,
  relays: relays.en,
  registry: registry.en,
  remediation: remediation.en,
  services: services.en,
  files: files.en,
  remote: remote.en,
  repositories: repositories.en,
  reports: reports.en,
  repositoriesOn: repositoriesOn.en,
  rollback: rollback.en,
  rules: rules.en,
  scripts: scripts.en,
  sendErrors: sendErrors.en,
  sensors: sensors.en,
  serverReasons: serverReasons.en,
  server: server.en,
  serverUpdate: serverUpdate.en,
  settings: settings.en,
  shell: shell.en,
  signIn: signIn.en,
  silences: silences.en,
  sites: sites.en,
  tags: tags.en,
  snmp: snmp.en,
  ui: ui.en,
  users: users.en,
  virtualization: virtualization.en,
  wazuh: wazuh.en,
};

export const fr: { [A in keyof typeof en]: Record<string, Message> } = {
  ai: ai.fr,
  apiKeys: apiKeys.fr,
  auth: auth.fr,
  authority: authority.fr,
  autoUpdate: autoUpdate.fr,
  backups: backups.fr,
  campaigns: campaigns.fr,
  checks: checks.fr,
  cloud: cloud.fr,
  common: common.fr,
  dashboards: dashboards.fr,
  dependencies: dependencies.fr,
  devices: devices.fr,
  discovery: discovery.fr,
  display: display.fr,
  exclusions: exclusions.fr,
  fleet: fleet.fr,
  flows: flows.fr,
  followUp: followUp.fr,
  format: format.fr,
  imports: imports.fr,
  incidents: incidents.fr,
  install: install.fr,
  integrations: integrations.fr,
  inventory: inventory.fr,
  license: license.fr,
  maintenance: maintenance.fr,
  maps: maps.fr,
  mirrors: mirrors.fr,
  mobile: mobile.fr,
  monitoring: monitoring.fr,
  notifications: notifications.fr,
  onCall: onCall.fr,
  pages: pages.fr,
  plugins: plugins.fr,
  processes: processes.fr,
  psa: psa.fr,
  relays: relays.fr,
  registry: registry.fr,
  remediation: remediation.fr,
  services: services.fr,
  files: files.fr,
  remote: remote.fr,
  repositories: repositories.fr,
  reports: reports.fr,
  repositoriesOn: repositoriesOn.fr,
  rollback: rollback.fr,
  rules: rules.fr,
  scripts: scripts.fr,
  sendErrors: sendErrors.fr,
  sensors: sensors.fr,
  serverReasons: serverReasons.fr,
  server: server.fr,
  serverUpdate: serverUpdate.fr,
  settings: settings.fr,
  shell: shell.fr,
  signIn: signIn.fr,
  silences: silences.fr,
  sites: sites.fr,
  tags: tags.fr,
  snmp: snmp.fr,
  ui: ui.fr,
  users: users.fr,
  virtualization: virtualization.fr,
  wazuh: wazuh.fr,
};
