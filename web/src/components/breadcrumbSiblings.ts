import { t } from "@/i18n";
import { type EffectiveSensor, type SensorValueList, type ServerDetail, api } from "@/lib/api";
import { sensorHref, serverHref } from "@/lib/routes";
import { type Scope, scopedHref } from "@/lib/scope";
import { STATE_TONES, serverState, stateWord } from "@/lib/serverState";
import { primaryMetric, seriesTitle } from "@/lib/sensors";
import type { Sibling, Siblings } from "@/components/ui/Breadcrumb";
import type { Tone } from "@/components/ui/tone";

/** Which states come first among those that need a look: the red ones, then orange, blue and grey. */
const CONCERN: readonly Tone[] = ["bad", "warn", "info", "neutral", "ok"];

/**
 * The other servers of `server`'s site, loaded when the list opens: those
 * that need a look first, worst first, each with its state, then those
 * that are fine, by name.
 */
export function serverSiblings(server: ServerDetail, scope: Scope): Siblings {
  return {
    label: t("server.siblings.servers", { site: server.site_name }),
    search: t("server.siblings.search"),
    load: async (signal) => {
      const { servers } = await api.siteServers(server.site_id, signal);
      const byName = new Intl.Collator("en", { numeric: true });
      return servers
        .map((s): Sibling => {
          const state = serverState(s);
          const fine = state === "ok";
          return {
            label: s.hostname,
            href: scopedHref(serverHref(s.id), scope),
            current: s.id === server.id,
            group: fine ? "ok" : "look",
            state: { tone: STATE_TONES[state], word: fine ? null : stateWord(state) },
          };
        })
        .sort((a, b) => CONCERN.indexOf(a.state!.tone) - CONCERN.indexOf(b.state!.tone) || byName.compare(a.label, b.label));
    },
  };
}

/**
 * The other sensors of `server`: one entry per sensor and instance seen,
 * like the server's sensor table, from what the page already loaded.
 */
export function sensorSiblings(
  server: ServerDetail,
  sensors: EffectiveSensor[],
  values: SensorValueList | null,
  current: { metric: string; instance: string },
  scope: Scope,
): Siblings {
  const list: Sibling[] = sensors.flatMap((sensor) => {
    const { metric, instance: fixed } = primaryMetric(sensor);
    const entry = values?.sensors.find((v) => v.name === sensor.name && v.instance === sensor.instance);
    const instances = entry && entry.series.length > 0 ? entry.series.map((s) => s.instance) : [fixed ?? ""];
    // The same links as the server's sensor table.
    return instances.map((instance) => ({
      label: seriesTitle(sensor, metric, instance),
      href: scopedHref(sensorHref(server.id, metric, instance), scope),
      current: metric === current.metric && instance === current.instance,
    }));
  });
  const byLabel = new Intl.Collator("en", { numeric: true });
  list.sort((a, b) => byLabel.compare(a.label, b.label));
  return { label: t("server.siblings.sensors", { server: server.hostname }), load: async () => list };
}
