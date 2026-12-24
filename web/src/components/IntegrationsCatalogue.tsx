"use client";

import { t } from "@/i18n";
import { type PsaConnection, api } from "@/lib/api";
import { administersEverything, isAdministrator, useMe } from "@/lib/me";
import { HALOPSA_PATH, WAZUH_SETTINGS_PATH, WEBHOOKS_PATH } from "@/lib/routes";
import { usePolledData } from "@/lib/usePolledData";
import { wazuhStatus } from "@/lib/wazuh";

import { Card, ListRow, RowList } from "./fleetSettings/ui/Card";
import fleet from "./fleetSettings/Fleet.module.css";
import { integrationsStatus } from "./settings/status";
import { NoPermission, PageHeader } from "./ui/PageState";
import { Label } from "./ui/StatusLabel";
import type { Tone } from "./ui/tone";

interface CardStatus {
  text: string;
  tone: Tone;
}

/** What the HaloPSA card says: off, failing, connected or saved; undefined when not set up. */
export function psaStatus(connection: PsaConnection | null | undefined): CardStatus | undefined {
  if (!connection) return undefined;
  if (!connection.enabled) return { text: t("psa.status.off"), tone: "neutral" };
  const failedLast =
    connection.secret_error !== null ||
    (connection.last_error_at !== null &&
      (connection.last_success_at === null || connection.last_error_at > connection.last_success_at));
  if (failedLast) return { text: t("psa.status.failing"), tone: "bad" };
  if (connection.agent_name && connection.last_success_at) {
    return { text: t("psa.status.connected", { agent: connection.agent_name }), tone: "ok" };
  }
  return { text: t("psa.status.notTested"), tone: "warn" };
}

interface Card {
  id: string;
  name: string;
  about: string;
  /** Where it is set up; none when the user may not. */
  href?: string;
  status?: CardStatus;
  note?: string;
}

/** `/settings/integrations/`: the catalogue, one row per integration, set-up ones first. */
export function IntegrationsCatalogue() {
  const me = useMe();
  const admin = isAdministrator(me);
  const global = administersEverything(me);
  const webhooks = usePolledData(api.integrations, { enabled: admin });
  const psa = usePolledData(api.psaConnection, { enabled: global });
  const wazuh = usePolledData(api.wazuhConnection, { enabled: global });
  if (!admin) {
    return (
      <NoPermission title={t("integrations.needAdmin")}>{t("integrations.needAdminBody")}</NoPermission>
    );
  }
  const cards: Card[] = [
    {
      id: "halopsa",
      name: t("psa.catalogue.halopsa"),
      about: t("psa.catalogue.halopsaAbout"),
      href: global ? HALOPSA_PATH : undefined,
      status: psaStatus(psa.data?.connection),
      note: global ? undefined : t("psa.catalogue.globalOnly"),
    },
    {
      id: "wazuh",
      name: t("wazuh.name"),
      about: t("wazuh.about"),
      href: global ? WAZUH_SETTINGS_PATH : undefined,
      status: wazuhStatus(wazuh.data?.connection),
      note: global ? undefined : t("psa.catalogue.globalOnly"),
    },
    {
      id: "webhook",
      name: t("psa.catalogue.webhook"),
      about: t("psa.catalogue.webhookAbout"),
      href: WEBHOOKS_PATH,
      status: webhooks.data && integrationsStatus(webhooks.data),
    },
  ];
  const configured = cards.filter((c) => c.status);
  const available = cards.filter((c) => !c.status);
  return (
    <div className={fleet.page}>
      <PageHeader
        title={t("integrations.title")}
        sub={<p className={fleet.description}>{t("psa.catalogue.intro")}</p>}
      />
      {configured.length > 0 && <Group title={t("psa.catalogue.configured")} cards={configured} />}
      {available.length > 0 && <Group title={t("psa.catalogue.available")} cards={available} />}
    </div>
  );
}

/** A titled card of integrations, one row each: a link with a chevron when the user may set it up. */
function Group({ title, cards }: { title: string; cards: Card[] }) {
  return (
    <Card title={title} caps flush>
      <RowList>
        {cards.map((card) => (
          <ListRow
            key={card.id}
            title={card.name}
            description={card.about}
            href={card.href}
            status={
              card.note ??
              (card.status ? (
                <Label tone={card.status.tone} small>
                  {card.status.text}
                </Label>
              ) : (
                t("psa.catalogue.setUp")
              ))
            }
          />
        ))}
      </RowList>
    </Card>
  );
}
