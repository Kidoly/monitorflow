"use client";

import { useEffect, useState } from "react";

import { activeLocale, t } from "@/i18n";
import {
  MAX_ADDRESSES,
  MAX_ENTRIES,
  MAX_SCANS,
  countAddresses,
  firstPart,
  splitPlan,
  widestAround,
  within,
} from "@/lib/addresses";
import { type NetworkScanPreview, type NetworkScanPreviewRequest, type SiteNetwork, api } from "@/lib/api";
import { Button } from "@/components/ui/Button";
import { Banner } from "@/components/ui/PageState";
import { formatDuration } from "@/components/ui/time";

import styles from "./NetworkScanForm.module.css";

/** A count of addresses for the reader: "16,777,216", "16 777 216". */
export const countWords = (count: bigint): string => new Intl.NumberFormat(activeLocale()).format(count);

/** What the form knows of its addresses once each entry reads as one. */
export interface AddressCheck {
  /** Distinct addresses; `null` while an entry is not one. */
  count: bigint | null;
  /** What keeps them from any scan: an address never scanned, too many entries. */
  problem: string | null;
  /** More addresses than one scan covers. */
  tooMany: boolean;
  /** The scans that would cover them, when the site has room for them. */
  plan: string[][] | null;
}

/** Checks `entries` as the server will; `room` is how many more scans the site takes, `null` to never split. */
export function checkAddresses(entries: string[], room: number | null): AddressCheck {
  const counted = countAddresses(entries);
  if (!counted) return { count: null, problem: null, tooMany: false, plan: null };
  const tooMany = counted.count > BigInt(MAX_ADDRESSES);
  const problem =
    entries.length > MAX_ENTRIES
      ? t("discovery.range.entries", { max: MAX_ENTRIES })
      : !tooMany && counted.refused
        ? t("discovery.range.refused", {
            entry: counted.refused.entry,
            why: t(`discovery.range.why.${counted.refused.why}`),
          })
        : null;
  const plan = tooMany && room !== null ? splitPlan(entries, room) : null;
  return { count: counted.count, problem, tooMany, plan };
}

/** How many more scans the site `siteId` takes; `null` while unknown or when `enabled` is false. */
export function useScanRoom(siteId: string, enabled: boolean): number | null {
  const [counts, setCounts] = useState<Map<string, number> | null>(null);
  useEffect(() => {
    if (!enabled) return;
    const controller = new AbortController();
    api
      .networkScans(controller.signal)
      .then(({ scans }) => {
        const map = new Map<string, number>();
        for (const scan of scans) map.set(scan.site_id, (map.get(scan.site_id) ?? 0) + 1);
        setCounts(map);
      })
      .catch(() => {});
    return () => controller.abort();
  }, [enabled]);
  return enabled && counts ? MAX_SCANS - (counts.get(siteId) ?? 0) : null;
}

/**
 * What the server says a scan of `request` would do, asked once typing
 * pauses; `null` while unknown, or when `request` is.
 */
export function useScanPreview(request: NetworkScanPreviewRequest | null): NetworkScanPreview | null {
  const key = request && JSON.stringify(request);
  const [preview, setPreview] = useState<{ key: string; value: NetworkScanPreview } | null>(null);
  useEffect(() => {
    if (!key) return;
    const controller = new AbortController();
    const timer = setTimeout(() => {
      api
        .previewNetworkScan(JSON.parse(key) as NetworkScanPreviewRequest, controller.signal)
        .then((value) => setPreview({ key, value }))
        .catch(() => {});
    }, 300);
    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [key]);
  return preview && preview.key === key ? preview.value : null;
}

/** "about 2 min", "under a minute": how long a run takes, rounded up to the minute. */
export function durationWords(seconds: number): string {
  return seconds < 60
    ? t("discovery.summary.underMinute")
    : t("discovery.summary.about", { duration: formatDuration(Math.ceil(seconds / 60) * 60) });
}

/** The private networks of the site `siteId`'s servers and devices, read once per site; none while unknown. */
export function useSiteNetworks(siteId: string): SiteNetwork[] {
  const [networks, setNetworks] = useState<{ siteId: string; list: SiteNetwork[] } | null>(null);
  useEffect(() => {
    if (!siteId) return;
    const controller = new AbortController();
    api
      .siteNetworks(siteId, controller.signal)
      .then(({ networks }) => setNetworks({ siteId, list: networks }))
      .catch(() => {});
    return () => controller.abort();
  }, [siteId]);
  return networks?.siteId === siteId ? networks.list : [];
}

/** "network of web-01 and 5 more": whose network it is. */
function networkWords(network: SiteNetwork): string {
  const others = network.servers + network.devices - 1;
  const name = network.names[0] ?? "";
  return others > 0 ? t("discovery.networks.ofMany", { name, count: others }) : t("discovery.networks.of", { name });
}

/** A network to pick: its block, then whose it is. */
function NetworkChoice({ network, onPick }: { network: SiteNetwork; onPick: (network: string) => void }) {
  return (
    <Button size="small" onClick={() => onPick(network.network)}>
      <span className={styles.mono}>{network.network}</span>{" "}
      <span className={styles.whose}>{networkWords(network)}</span>
    </Button>
  );
}

/** The site's networks to start from, while no address is typed. */
export function NetworkSuggestions({
  networks,
  onPick,
}: {
  networks: SiteNetwork[];
  onPick: (network: string) => void;
}) {
  if (networks.length === 0) return null;
  return (
    <div className={styles.choices}>
      <span className={styles.whose}>{t("discovery.networks.suggest")}</span>
      {networks.slice(0, 3).map((network) => (
        <NetworkChoice key={network.network} network={network} onPick={onPick} />
      ))}
    </div>
  );
}

/**
 * Why `entries` do not fit one scan, and what to do instead: the first
 * part of the entry too large, or, for a new scan, several scans when the
 * site has room for them.
 */
export function TooManyAddresses({
  entries,
  check,
  networks,
  split,
  onReplace,
  onSplit,
}: {
  entries: string[];
  check: AddressCheck;
  /** The site's networks: those inside the entry too large come first. */
  networks: SiteNetwork[];
  split: boolean;
  onReplace: (entry: string, by: string) => void;
  onSplit: (split: boolean) => void;
}) {
  if (!check.tooMany || check.count === null) return null;
  if (split && check.plan) {
    return (
      <Banner tone="info" role="status">
        <div className={styles.problem}>
          <span>{t("discovery.range.splitNote", { count: check.plan.length, max: MAX_ADDRESSES })}</span>
          <div className={styles.choices}>
            <Button size="small" onClick={() => onSplit(false)}>
              {t("discovery.range.keepOne")}
            </Button>
          </div>
        </div>
      </Banner>
    );
  }
  const large = entries.find((entry) => firstPart(entry) !== null);
  const inside = large ? networks.filter((n) => within(n.network, large)).slice(0, 2) : [];
  // The widest block around the site's first network, else the entry's first one.
  const around = inside[0] && widestAround(inside[0].network);
  const part = large && (around && within(around, large) ? around : inside[0] ? null : firstPart(large));
  const count = countWords(check.count);
  return (
    <Banner tone="bad">
      <div className={styles.problem}>
        <span>
          <strong>
            {entries.length === 1
              ? t("discovery.range.holds", { entry: entries[0]!, count })
              : t("discovery.range.together", { count })}
          </strong>{" "}
          {t("discovery.range.max", { max: MAX_ADDRESSES })}
        </span>
        {(part || inside.length > 0 || check.plan) && (
          <div className={styles.choices}>
            <span>{t("discovery.range.instead")}</span>
            {large &&
              inside.map((network) => (
                <NetworkChoice key={network.network} network={network} onPick={(by) => onReplace(large, by)} />
              ))}
            {large && part && (
              <Button size="small" className={styles.mono} onClick={() => onReplace(large, part)}>
                {part}
              </Button>
            )}
            {check.plan && (
              <Button size="small" onClick={() => onSplit(true)}>
                {t("discovery.range.split", { count: check.plan.length })}
              </Button>
            )}
          </div>
        )}
      </div>
    </Banner>
  );
}
