/**
 * Install commands for a new agent token (ADR-0052): the Linux one-liner of
 * `deploy/install.sh` and the Windows MSI line (ADR-0050), from one of three
 * sources (ADR-0054); and the relay's one-liner, the same installer with
 * `MF_ROLE=relay` (ADR-0055). Also the uninstall commands shown after
 * removing a server or relay (ADR-0062).
 */

import { t } from "@/i18n";

import type { AgentInstall, InstallSource, PublicAddress } from "./api";

/** Port of the enrollment listener the agent assumes without `enroll_url`. */
const DEFAULT_ENROLL_PORT = "7445";

const MSI = "monitorflow-agent-windows-x86_64.msi";

/** The sources, in the order offered. */
export const SOURCES: readonly InstallSource[] = ["github", "central", "custom"];

/** The words for a source, in the active language. */
export const sourceWord = (source: InstallSource): string => t(`install.source.${source}`);

export interface InstallTarget {
  token: string;
  /** `https://host:port` of the server, from the token response. */
  upstream_url: string;
  enroll_url: string;
  install: AgentInstall;
}

/** A command to show, or why there is none. */
export type Command = { text: string } | { unavailable: string };

/** `host:port` of an https URL, IPv6 hosts kept in brackets; `null` otherwise. */
export function hostPort(url: string): string | null {
  const match = /^https:\/\/(\[[0-9A-Fa-f:.]+\]|[^/:[\]]+)(?::(\d+))?\/?$/.exec(url.trim());
  if (!match) return null;
  return `${match[1]}:${match[2] ?? "443"}`;
}

/** Whether `value` can be a `host:port` in a shell command: no spaces or quotes. */
export function isServerAddress(value: string): boolean {
  return /^(\[[0-9A-Fa-f:.]+\]|[A-Za-z0-9._-]+)(:\d{1,5})?$/.test(value.trim());
}

/** Whether `origin` is an https origin that is safe in a shell command. */
export function isHttpsOrigin(origin: string): boolean {
  return /^https:\/\/(\[[0-9A-Fa-f:.]+\]|[A-Za-z0-9.-]+)(:\d{1,5})?$/.test(origin);
}

/** Whether `url` is an https URL with nothing a shell would interpret. */
export function isSafeUrl(url: string): boolean {
  return /^https:\/\/[A-Za-z0-9._~:/[\]%+-]+$/.test(url);
}

/** `host` or `[v6]` gets the gRPC port 7443, as in the installer. */
function withPort(server: string): string {
  if (!server) return "";
  return /^\[.*\]$/.test(server) || !server.includes(":") ? `${server}:7443` : server;
}

function host(hostAndPort: string): string {
  return hostAndPort.slice(0, hostAndPort.lastIndexOf(":"));
}

/**
 * `host:port` the agent connects to, and the enrollment listener when the
 * agent's default (that host, port 7445) is not it. `relay` is an optional
 * `host:port` of a relay to connect through instead of the server.
 */
export function endpoints(target: InstallTarget, relay = ""): { server: string; enroll: string | null } {
  const server = withPort(relay.trim()) || hostPort(target.upstream_url) || target.upstream_url;
  const enroll = hostPort(target.enroll_url) || target.enroll_url;
  return { server, enroll: enroll === `${host(server)}:${DEFAULT_ENROLL_PORT}` ? null : enroll };
}

/** Why `central` offers nothing, or `null` when it can be used. */
export function centralUnavailable(install: AgentInstall, origin: string): string | null {
  if (!install.central) {
    return t("install.unavailable.noRelease");
  }
  if (!isHttpsOrigin(origin)) return t("install.unavailable.https", { origin });
  return null;
}

/** Base URL of the files of `source`, or why there is none. */
function base(install: AgentInstall, source: InstallSource, origin: string): { url: string } | { unavailable: string } {
  switch (source) {
    case "github":
      return { url: install.github_url.replace(/\/+$/, "") };
    case "custom":
      if (!install.custom_url) {
        return { unavailable: t("install.unavailable.noCustom") };
      }
      return isSafeUrl(install.custom_url)
        ? { url: install.custom_url.replace(/\/+$/, "") }
        : { unavailable: t("install.unavailable.unsafe") };
    case "central": {
      const why = centralUnavailable(install, origin);
      return why || !install.central ? { unavailable: why ?? "" } : { url: `${origin}${install.central.path}` };
    }
  }
}

/**
 * The Linux command, as in docs/deploy-agent.md. `central` pins the
 * checksums of install.sh and SHA256SUMS instead of the certificate, so
 * hosts need not trust it; `origin` is this page's, where the server's files are.
 */
export function linuxInstallCommand(
  target: InstallTarget,
  source: InstallSource,
  origin: string,
  relay = "",
  aiFromWeb = false,
  scripts = false,
  majorFromWeb = false,
  remoteTerminal = false,
  softwareFromWeb = false,
  remoteFiles = false,
  tools: ToolChoices = NO_TOOLS,
): Command {
  const vars = [
    aiFromWeb && FROM_WEB,
    scripts && ALLOW_SCRIPTS,
    majorFromWeb && MAJOR_FROM_WEB,
    remoteTerminal && REMOTE_TERMINAL,
    remoteFiles && REMOTE_FILES,
    // Processes and services (ADR-0241); the registry is Windows only.
    tools.processes !== "off" && `MF_REMOTE_PROCESSES=${tools.processes}`,
    tools.services !== "off" && `MF_REMOTE_SERVICES=${tools.services}`,
    softwareFromWeb && SOFTWARE_FROM_WEB,
  ].filter((v): v is string => Boolean(v));
  return installerCommand(target, source, origin, relay, vars);
}

/**
 * How far a tool of a server's page reaches on the host (ADR-0241): not at
 * all, reading only, or reading and changing.
 */
export type ToolAccess = "off" | "read" | "change";

/** The consent of each tool of ADR-0241, as the Add servers page offers it. */
export interface ToolChoices {
  processes: ToolAccess;
  services: ToolAccess;
  /** Windows only. */
  registry: ToolAccess;
}

/** Every tool refused, the default of a new install. */
export const NO_TOOLS: ToolChoices = { processes: "off", services: "off", registry: "off" };

/** Allows major upgrades of the distribution from the web interface, Linux only (ADR-0182). */
const MAJOR_FROM_WEB = "MF_MAJOR_UPGRADES_FROM_WEB=1";

/** Lets the central server install and remove software of its catalogue with apt or dnf (ADR-0188). */
const SOFTWARE_FROM_WEB = "MF_SOFTWARE_FROM_WEB=1";

/** Lets the web interface turn the agent's AI commands on and off (ADR-0098). */
const FROM_WEB = "MF_AI_COMMANDS_FROM_WEB=1";
/** Lets people open a terminal on the server from its page (ADR-0190). */
const REMOTE_TERMINAL = "MF_REMOTE_TERMINAL=1";
/** Lets people use the server's files from its Files tab, a consent of its own (ADR-0198). */
const REMOTE_FILES = "MF_REMOTE_FILES=1";

/** Lets the agent run scripts of the script library (ADR-0189); off by default. */
const ALLOW_SCRIPTS = "MF_ALLOW_SCRIPTS=1";

/**
 * The relay's command, as in docs/deploy-relay.md: the same installer with
 * `MF_ROLE=relay`, connecting to the server; `mirror` turns on its copy of
 * the mirrors, served at its first confirmed name (ADR-0066).
 */
export function relayInstallCommand(
  target: InstallTarget,
  source: InstallSource,
  origin: string,
  mirror = false,
): Command {
  return installerCommand(target, source, origin, "", ["MF_ROLE=relay", ...(mirror ? ["MF_MIRROR=1"] : [])]);
}

/** A relay's name as agents' commands take it: an IPv6 address in brackets. */
export function relayAddress(name: string): string {
  return name.includes(":") ? `[${name}]` : name;
}

function installerCommand(
  target: InstallTarget,
  source: InstallSource,
  origin: string,
  relay: string,
  role: string[],
): Command {
  const files = base(target.install, source, origin);
  if ("unavailable" in files) return files;
  const { server, enroll } = endpoints(target, relay);
  const env = (download: string[]) =>
    [...role, ...download, `MF_SERVER=${server}`, enroll && `MF_ENROLL=${enroll}`, `MF_TOKEN=${target.token}`]
      .filter(Boolean)
      .join(" ");
  return runInstaller(target.install, source, files.url, env);
}

/**
 * The one line that lets an installed Linux agent run AI commands (ADR-0064),
 * from the default source, whose files `central` serves at the public address.
 */
export function allowCommandsCommand(
  install: AgentInstall,
  address: PublicAddress,
  origin: string,
  fromWeb = false,
): Command {
  const files = base(install, install.source, publicOrigin(origin, address.address));
  if ("unavailable" in files) return files;
  const variable = fromWeb ? FROM_WEB : "MF_ALLOW_COMMANDS=1";
  return runInstaller(install, install.source, files.url, (download) => [...download, variable].join(" "));
}

/** The one line that lets an installed Linux agent open remote terminals (ADR-0190). */
export function allowTerminalCommand(install: AgentInstall, address: PublicAddress, origin: string): Command {
  const files = base(install, install.source, publicOrigin(origin, address.address));
  if ("unavailable" in files) return files;
  return runInstaller(install, install.source, files.url, (download) => [...download, REMOTE_TERMINAL].join(" "));
}

/** The Windows lines that let an installed agent open remote terminals (ADR-0190). */
export const WINDOWS_ALLOW_TERMINAL = [
  `& "$env:ProgramFiles\\MonitorFlow\\monitorflow-agent.exe" remote-access terminal on`,
  `Restart-Service MonitorFlowAgent`,
].join("\n");

/** The Windows lines that let an installed agent open remote desktops (ADR-0190). */
export const WINDOWS_ALLOW_DESKTOP = [
  `& "$env:ProgramFiles\\MonitorFlow\\monitorflow-agent.exe" remote-access desktop on`,
  `Restart-Service MonitorFlowAgent`,
].join("\n");

/**
 * The lines that let an installed Windows agent run AI commands (ADR-0084), for
 * an elevated PowerShell: the agent sets `commands.shell` in its configuration,
 * and the service restarts to read it. Nothing to download.
 */
export const WINDOWS_ALLOW_COMMANDS = [
  `& "$env:ProgramFiles\\MonitorFlow\\monitorflow-agent.exe" ai-commands on`,
  `Restart-Service MonitorFlowAgent`,
].join("\n");

/** The Windows lines that let the web interface turn AI commands on and off (ADR-0098). */
export const WINDOWS_ALLOW_FROM_WEB = [
  `& "$env:ProgramFiles\\MonitorFlow\\monitorflow-agent.exe" ai-commands from-web on`,
  `Restart-Service MonitorFlowAgent`,
].join("\n");

/** Fetches install.sh from `url` and runs it with `env` of the download variables. */
function runInstaller(
  install: AgentInstall,
  source: InstallSource,
  url: string,
  env: (download: string[]) => string,
): Command {
  const central = install.central;
  if (source === "central" && central) {
    if (!central.installer_sha256) {
      return { unavailable: t("install.unavailable.noInstallSh", { version: central.version }) };
    }
    const vars = env([`MF_DOWNLOAD_URL=${url}`, `MF_SUMS_SHA256=${central.sums_sha256}`]);
    return { text: pinnedInstaller(url, central.installer_sha256, vars) };
  }
  const vars = env(source === "custom" ? [`MF_DOWNLOAD_URL=${url}`] : []);
  return { text: pipedInstaller(url, vars) };
}

/** Runs the installer of `url` only if its checksum matches. */
function pinnedInstaller(url: string, sha256: string, vars: string): string {
  return (
    `f=$(mktemp) && curl -fsSLk -o "$f" ${url}/install.sh \\\n` +
    `  && echo "${sha256}  $f" | sha256sum -c \\\n` +
    `  && sudo ${vars} sh "$f"; rm -f "$f"`
  );
}

function pipedInstaller(url: string, vars: string): string {
  return `curl -fsSL ${url}/install.sh \\\n  | sudo ${vars} sh`;
}

/** The web interface's origin at the public address, on this page's port. */
function publicOrigin(origin: string, address: string): string {
  if (!isHttpsOrigin(origin)) return origin;
  const port = new URL(origin).port;
  return `https://${address.includes(":") ? `[${address}]` : address}${port && `:${port}`}`;
}

/**
 * What removes an agent or relay from its host, with its configuration and
 * identity, so that enrolling the host again starts clean. On Linux, the
 * installer from the default source, or GitHub when that source offers none.
 * The MSI needs no download: Windows knows its product code.
 */
export function uninstallCommand(
  kind: "agent" | "relay",
  osFamily: string,
  install: AgentInstall,
  address: PublicAddress,
  origin: string,
): string {
  if (osFamily === "windows") {
    return [
      `$app = Get-ChildItem HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall | Get-ItemProperty | Where-Object DisplayName -eq 'MonitorFlow agent'`,
      `Start-Process msiexec -Wait -ArgumentList "/x $($app.PSChildName) /qn REMOVE_DATA=1"`,
    ].join("\n");
  }
  const vars = [kind === "relay" && "MF_ROLE=relay", "MF_UNINSTALL=1", "MF_PURGE=1"].filter(Boolean).join(" ");
  const files = base(install, install.source, publicOrigin(origin, address.address));
  const central = install.source === "central" ? install.central : null;
  if ("unavailable" in files || (central && !central.installer_sha256)) {
    return pipedInstaller(install.github_url.replace(/\/+$/, ""), vars);
  }
  return central?.installer_sha256
    ? pinnedInstaller(files.url, central.installer_sha256, vars)
    : pipedInstaller(files.url, vars);
}

/** Download and silent install of the MSI, for an elevated PowerShell. */
export function windowsInstallCommand(
  target: InstallTarget,
  source: InstallSource,
  origin: string,
  relay = "",
  aiFromWeb = false,
  scripts = false,
  remoteTerminal = false,
  softwareFromWeb = false,
  remoteDesktop = false,
  remoteFiles = false,
  tools: ToolChoices = NO_TOOLS,
): Command {
  const files = base(target.install, source, origin);
  if ("unavailable" in files) return files;
  const { server, enroll } = endpoints(target, relay);
  const properties = [
    `UPSTREAM_URL=https://${server}`,
    enroll && `ENROLL_URL=https://${enroll}`,
    `ENROLLMENT_TOKEN=${target.token}`,
    aiFromWeb && "AI_COMMANDS_FROM_WEB=1",
    scripts && "ALLOW_SCRIPTS=1",
    remoteTerminal && "REMOTE_TERMINAL=1",
    // Remote desktops (ADR-0190): a consent of their own, Windows only.
    remoteDesktop && "REMOTE_DESKTOP=1",
    // Files (ADR-0198): a consent of their own too.
    remoteFiles && "REMOTE_FILES=1",
    // Processes, services and the registry (ADR-0241): each its own consent.
    tools.processes !== "off" && `REMOTE_PROCESSES=${tools.processes}`,
    tools.services !== "off" && `REMOTE_SERVICES=${tools.services}`,
    tools.registry !== "off" && `REMOTE_REGISTRY=${tools.registry}`,
    // Software from the catalogue with winget (ADR-0188).
    softwareFromWeb && "SOFTWARE_FROM_WEB=1",
  ].filter(Boolean);
  const msiexec = `msiexec /i monitorflow-agent.msi /qn /l*v install.log \``;
  const central = target.install.central;
  if (source === "central" && central) {
    if (!central.msi_sha256) {
      return { unavailable: t("install.unavailable.noMsi", { version: central.version }) };
    }
    // One block, so a mismatch stops it even when pasted line by line.
    return {
      text: [
        `curl.exe -fsSLk -o monitorflow-agent.msi ${files.url}/${MSI}`,
        `if ((Get-FileHash monitorflow-agent.msi).Hash -eq '${central.msi_sha256}') {`,
        `  ${msiexec}`,
        `    ${properties.join(" ")}`,
        `} else { Write-Error 'monitorflow-agent.msi does not match release ${central.version}; nothing was installed' }`,
      ].join("\n"),
    };
  }
  return {
    text: [
      `Invoke-WebRequest ${files.url}/${MSI} -OutFile monitorflow-agent.msi`,
      `${msiexec}\n  ${properties.join(" ")}`,
    ].join("\n"),
  };
}
