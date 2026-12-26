import { t } from "@/i18n";
import type { PlainKey } from "@/i18n";

/** What the network said, and the plain words for it. The first that matches wins. */
const CAUSES: [RegExp, `sendErrors.cause.${"refused" | "timeout" | "route" | "name" | "certificate" | "reset"}`][] = [
  [/connection refused/i, "sendErrors.cause.refused"],
  [/timed out/i, "sendErrors.cause.timeout"],
  [/no route to host|network is unreachable/i, "sendErrors.cause.route"],
  [/dns error|failed to lookup address|name or service not known|no such host/i, "sendErrors.cause.name"],
  [/certificate/i, "sendErrors.cause.certificate"],
  [/connection reset|broken pipe|unexpected eof|connection closed/i, "sendErrors.cause.reset"],
];

/** A cause in plain words, with the technical one kept for whoever looks it up. */
function cause(detail: string): string {
  const found = CAUSES.find(([pattern]) => pattern.test(detail));
  return found ? t(found[1], { detail }) : detail;
}

const FIXED: Record<string, PlainKey> = {
  "No email channel can send it yet. An administrator adds one under Notifications; its mail server also writes to people on call.":
    "sendErrors.noEmailChannel",
  "This channel has no webhook URL: edit it and paste one.": "sendErrors.noWebhookUrl",
  "Slack no longer knows this webhook: it was removed, or its app was. Create a new one and paste its URL.": "sendErrors.slackGone",
  "The Slack channel of this webhook is archived. Unarchive it or create a new webhook.": "sendErrors.slackArchived",
  "The Slack channel of this webhook no longer exists. Create a new webhook.": "sendErrors.slackNoChannel",
  "Slack does not allow this webhook to post in its channel.": "sendErrors.slackForbidden",
  "Discord no longer knows this webhook: it was deleted, or its URL changed. Copy its URL again from the channel's Integrations settings.":
    "sendErrors.discordGone",
  "Teams refused this URL: the workflow was deleted or its URL changed, or it does not accept requests from anyone. Check the workflow's trigger.":
    "sendErrors.teamsGone",
  "The push service no longer knows this phone. Open MonitorFlow on it and turn notifications on again.": "sendErrors.phoneGone",
};

/** The sentences with a name or a number in them, most precise first. */
const WORDED: [RegExp, (first: string, second: string, third: string) => string][] = [
  [/^No answer from (\S+) within (\d+) seconds\./, (host, seconds) => t("sendErrors.noAnswer", { host, seconds })],
  [/^Could not connect to (\S+): (.+)$/s, (host, detail) => t("sendErrors.connect", { host, cause: cause(detail) })],
  [/^The request to (\S+) failed: (.+)$/s, (host, detail) => t("sendErrors.request", { host, cause: cause(detail) })],
  [/^Could not send through (\S+): (.+)$/s, (host, detail) => t("sendErrors.smtp", { host, cause: cause(detail) })],
  [/^(\S+) answered (.+), a redirect, which is not followed: enter the final URL\.$/, (host, status) => t("sendErrors.redirect", { host, status })],
  [/^(\S+) answered (\d{3}[^:]*): (.+)$/s, (host, status, text) => t("sendErrors.answeredText", { host, status, text })],
  [/^(\S+) answered (\d{3}[^:]*)\.$/, (host, status) => t("sendErrors.answered", { host, status })],
  [/^(\S+) is a private address, which only a global administrator can allow\.$/, (host) => t("sendErrors.privateAddress", { host })],
  [/^(\S+) does not resolve to a public address: /, (host) => t("sendErrors.noPublicAddress", { host })],
  [/^The secure connection to (\S+) failed \((.+)\)\. Port 465 /s, (host, detail) => t("sendErrors.tls", { host, detail })],
  [/^Cannot use TLS with (\S+): (.+)$/s, (host, detail) => t("sendErrors.tlsUnavailable", { host, detail })],
  [/^(\S+) refused the username or password \((.+)\)\.$/s, (host, detail) => t("sendErrors.password", { host, detail })],
  [/^(\S+) refused the email \((.+)\)\.$/s, (host, detail) => t("sendErrors.refusedEmail", { host, detail })],
  [/^(\S+) does not offer STARTTLS, .*?\((.+)\)\.$/s, (host, detail) => t("sendErrors.noStartTls", { host, detail })],
  [/^`(.+)` is not an email address\.$/, (address) => t("sendErrors.notAnAddress", { address })],
  [/^The email could not be built: (.+)$/s, (detail) => t("sendErrors.emailNotBuilt", { detail })],
  [/^(\S+) is limiting messages from this webhook; it asked to wait (\d+) seconds\.$/, (service, seconds) => t("sendErrors.limited", { service, seconds })],
  [/^The (.+) plugin is turned off, removed, or not allowed /, (name) => t("sendErrors.pluginOff", { name })],
];

/**
 * The server words why a message did not leave in English
 * (`crates/server/src/notify/send.rs`), and keeps that sentence as the last
 * error of the channel. The ones it can write are worded again in the
 * page's language; another comes back as it is.
 */
export function sendErrorText(sentence: string): string {
  const fixed = FIXED[sentence];
  if (fixed) return t(fixed);
  for (const [pattern, words] of WORDED) {
    const found = pattern.exec(sentence);
    if (found) return words(...(found.slice(1) as [string, string, string]));
  }
  return sentence;
}
