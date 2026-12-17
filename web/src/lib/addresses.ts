// The addresses a network scan's entries stand for, counted as the server
// counts them (ADR-0154, crates/server/src/netscan/targets.rs), so the form
// says how many before sending and can cut a range too large for one scan
// into scans that fit. Big integers, so a /8 or an IPv6 /64 counts exactly.

/** Most addresses one scan tries: a /22. */
export const MAX_ADDRESSES = 1024;
/** Most entries in one scan's list. */
export const MAX_ENTRIES = 64;
/** Most scans of one site. */
export const MAX_SCANS = 50;

interface Ip {
  v6: boolean;
  n: bigint;
}

/** Hosts from `from` to `to`, both included. */
interface Span extends Ip {
  to: bigint;
  /** The prefix of a block, to cut it into smaller blocks. */
  prefix?: number;
}

const bits = (v6: boolean) => (v6 ? 128 : 32);

function parseV4(text: string): bigint | null {
  const parts = text.split(".");
  if (parts.length !== 4 || parts.some((p) => !/^\d{1,3}$/.test(p) || Number(p) > 255)) return null;
  return parts.reduce((n, p) => (n << 8n) | BigInt(p), 0n);
}

function parseV6(text: string): bigint | null {
  let groups = text.split("::");
  if (groups.length > 2) return null;
  const side = (s: string) => (s === "" ? [] : s.split(":"));
  let [head, tail] = [side(groups[0]!), side(groups[1] ?? "")];
  // An IPv4 address at the end stands for two groups.
  const last = (tail.length > 0 ? tail : head).at(-1);
  let v4: bigint | null = null;
  if (last?.includes(".")) {
    v4 = parseV4(last);
    if (v4 === null) return null;
    if (tail.length > 0) tail = tail.slice(0, -1);
    else head = head.slice(0, -1);
  }
  const width = 8 - (v4 === null ? 0 : 2);
  const missing = width - head.length - tail.length;
  if ((groups.length === 1 && missing !== 0) || (groups.length === 2 && missing < 1)) return null;
  groups = [...head, ...Array<string>(groups.length === 2 ? missing : 0).fill("0"), ...tail];
  if (groups.some((g) => !/^[0-9a-f]{1,4}$/i.test(g))) return null;
  const n = groups.reduce((acc, g) => (acc << 16n) | BigInt(`0x${g}`), 0n);
  return v4 === null ? n : (n << 32n) | v4;
}

function parseIp(text: string): Ip | null {
  const bare = text.trim().replace(/^\[(.*)\]$/, "$1");
  if (bare.includes(":")) {
    const n = parseV6(bare);
    return n === null ? null : { v6: true, n };
  }
  const n = parseV4(bare);
  return n === null ? null : { v6: false, n };
}

/** `n` as an address: dotted for IPv4, the longest run of zero groups as `::` for IPv6. */
export function formatIp(v6: boolean, n: bigint): string {
  if (!v6) return [24n, 16n, 8n, 0n].map((s) => String((n >> s) & 255n)).join(".");
  const groups = Array.from({ length: 8 }, (_, i) => Number((n >> BigInt(112 - i * 16)) & 0xffffn));
  let [best, bestLength] = [-1, 1];
  for (let i = 0; i < 8; i++) {
    let j = i;
    while (j < 8 && groups[j] === 0) j++;
    if (j - i > bestLength) [best, bestLength] = [i, j - i];
  }
  const hex = (gs: number[]) => gs.map((g) => g.toString(16)).join(":");
  return best < 0 ? hex(groups) : `${hex(groups.slice(0, best))}::${hex(groups.slice(best + bestLength))}`;
}

/** The hosts `entry` stands for, as the server takes it; `null` when it is not an entry. */
function spanOf(entry: string): Span | null {
  const block = entry.match(/^(.+)\/(\d{1,3})$/);
  if (block) {
    const base = parseIp(block[1]!);
    const prefix = Number(block[2]);
    if (!base || prefix > bits(base.v6)) return null;
    const size = 1n << BigInt(bits(base.v6) - prefix);
    const first = base.n - (base.n % size);
    // Network and broadcast addresses of IPv4 blocks are not hosts.
    const edges = !base.v6 && prefix < 31 ? 1n : 0n;
    return { v6: base.v6, n: first + edges, to: first + size - 1n - edges, prefix };
  }
  const range = entry.match(/^(.+?)-(.+)$/);
  if (range) {
    const from = parseIp(range[1]!);
    if (!from) return null;
    const last = range[2]!.trim();
    const octet = !from.v6 && /^\d{1,3}$/.test(last) && Number(last) <= 255;
    const to = octet ? { v6: false, n: (from.n & ~255n) | BigInt(last) } : parseIp(last);
    if (!to || to.v6 !== from.v6 || to.n < from.n || to.n > (1n << BigInt(bits(from.v6))) - 1n) return null;
    return { ...from, to: to.n };
  }
  const ip = parseIp(entry);
  return ip && { ...ip, to: ip.n };
}

const V4 = (text: string) => parseV4(text)!;
const V6 = (text: string) => parseV6(text)!;

/** Addresses never scanned, as the server refuses them. */
const REFUSED: { v6: boolean; from: bigint; to: bigint; why: "loopback" | "multicast" | "unspecified" | "linkLocal" }[] = [
  { v6: false, from: V4("0.0.0.0"), to: V4("0.0.0.0"), why: "unspecified" },
  { v6: false, from: V4("127.0.0.0"), to: V4("127.255.255.255"), why: "loopback" },
  { v6: false, from: V4("169.254.0.0"), to: V4("169.254.255.255"), why: "linkLocal" },
  { v6: false, from: V4("224.0.0.0"), to: V4("239.255.255.255"), why: "multicast" },
  { v6: false, from: V4("255.255.255.255"), to: V4("255.255.255.255"), why: "multicast" },
  { v6: true, from: 0n, to: 0n, why: "unspecified" },
  { v6: true, from: 1n, to: 1n, why: "loopback" },
  { v6: true, from: V6("fe80::"), to: V6("febf:ffff:ffff:ffff:ffff:ffff:ffff:ffff"), why: "linkLocal" },
  { v6: true, from: V6("ff00::"), to: (1n << 128n) - 1n, why: "multicast" },
];

export interface AddressCount {
  /** Distinct addresses, overlaps counted once. */
  count: bigint;
  /** The first entry holding an address never scanned, and which kind. */
  refused: { entry: string; why: (typeof REFUSED)[number]["why"] } | null;
}

/** How many addresses `entries` stand for; `null` when one is not an entry. */
export function countAddresses(entries: string[]): AddressCount | null {
  const spans = entries.map(spanOf);
  if (spans.some((s) => s === null)) return null;
  let refused: AddressCount["refused"] = null;
  spans.forEach((s, i) => {
    const hit = REFUSED.find((r) => r.v6 === s!.v6 && r.from <= s!.to && s!.n <= r.to);
    if (hit && !refused) refused = { entry: entries[i]!, why: hit.why };
  });
  let count = 0n;
  for (const v6 of [false, true]) {
    const sorted = (spans as Span[]).filter((s) => s.v6 === v6).sort((a, b) => (a.n < b.n ? -1 : a.n > b.n ? 1 : 0));
    let end = -1n;
    for (const s of sorted) {
      if (s.to <= end) continue;
      count += s.to - (s.n > end ? s.n : end + 1n) + 1n;
      end = s.to;
    }
  }
  return { count, refused };
}

/** The prefix of the largest block one scan covers: a /22, or a /118 in IPv6. */
const widest = (v6: boolean) => (v6 ? 118 : 22);

/** The first block or run of `entry` that one scan covers, when `entry` is too large for one. */
export function firstPart(entry: string): string | null {
  const span = spanOf(entry);
  if (!span || span.to - span.n + 1n <= BigInt(MAX_ADDRESSES)) return null;
  if (span.prefix !== undefined) {
    const size = 1n << BigInt(bits(span.v6) - widest(span.v6));
    return `${formatIp(span.v6, span.n - (span.n % size))}/${widest(span.v6)}`;
  }
  return `${formatIp(span.v6, span.n)}-${formatIp(span.v6, span.n + BigInt(MAX_ADDRESSES) - 1n)}`;
}

/** `entry` cut into parts one scan covers, with their sizes; `null` past `limit` parts. */
function parts(entry: string, limit: number): { entry: string; size: bigint }[] | null {
  const span = spanOf(entry)!;
  const size = span.to - span.n + 1n;
  if (size <= BigInt(MAX_ADDRESSES)) return [{ entry, size }];
  const out: { entry: string; size: bigint }[] = [];
  if (span.prefix !== undefined) {
    const prefix = widest(span.v6);
    const step = 1n << BigInt(bits(span.v6) - prefix);
    const first = span.n - (span.n % step);
    if ((span.to - first + 1n) / step > BigInt(limit)) return null;
    for (let base = first; base <= span.to; base += step) {
      out.push({ entry: `${formatIp(span.v6, base)}/${prefix}`, size: span.v6 ? step : step - 2n });
    }
    return out;
  }
  const step = BigInt(MAX_ADDRESSES);
  if ((size + step - 1n) / step > BigInt(limit)) return null;
  for (let from = span.n; from <= span.to; from += step) {
    const to = from + step - 1n < span.to ? from + step - 1n : span.to;
    out.push({ entry: `${formatIp(span.v6, from)}-${formatIp(span.v6, to)}`, size: to - from + 1n });
  }
  return out;
}

/**
 * `entries` shared out into scans of at most 1,024 addresses and 64
 * entries each, the largest parts first; `null` when that takes more than
 * `limit` scans. Overlapping entries count twice, so a scan never holds
 * more than the server takes.
 */
export function splitPlan(entries: string[], limit: number): string[][] | null {
  if (limit < 2 || countAddresses(entries) === null) return null;
  const all: { entry: string; size: bigint }[] = [];
  for (const entry of entries) {
    const cut = parts(entry, limit);
    if (!cut) return null;
    all.push(...cut);
    if (all.length > limit * MAX_ENTRIES) return null;
  }
  all.sort((a, b) => (a.size > b.size ? -1 : a.size < b.size ? 1 : 0));
  const scans: { entries: string[]; size: bigint }[] = [];
  for (const part of all) {
    const fit = scans.find((s) => s.size + part.size <= BigInt(MAX_ADDRESSES) && s.entries.length < MAX_ENTRIES);
    if (fit) {
      fit.entries.push(part.entry);
      fit.size += part.size;
    } else {
      if (scans.length === limit) return null;
      scans.push({ entries: [part.entry], size: part.size });
    }
  }
  return scans.length > 1 ? scans.map((s) => s.entries) : null;
}

/** Whether every address of `inner` is one of `outer`'s, both entries; `false` when one is not. */
export function within(inner: string, outer: string): boolean {
  const [a, b] = [spanOf(inner), spanOf(outer)];
  return !!a && !!b && a.v6 === b.v6 && b.n <= a.n && a.to <= b.to;
}

/** The widest block one scan covers around the block `network`: "10.1.8.0/22" for "10.1.10.0/24"; `null` when it is that wide already. */
export function widestAround(network: string): string | null {
  const span = spanOf(network);
  if (!span || span.prefix === undefined || span.prefix <= widest(span.v6)) return null;
  const size = 1n << BigInt(bits(span.v6) - widest(span.v6));
  return `${formatIp(span.v6, span.n - (span.n % size))}/${widest(span.v6)}`;
}
