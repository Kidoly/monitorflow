import { describe, expect, it } from "vitest";

import { countAddresses, firstPart, formatIp, splitPlan, widestAround, within } from "./addresses";

const count = (...entries: string[]) => countAddresses(entries)?.count;

describe("scan addresses", () => {
  it("counts as the server does: hosts of IPv4 blocks, ranges, overlaps once", () => {
    expect(count("192.0.2.0/24")).toBe(254n);
    expect(count("192.0.2.0/31", "192.0.2.7/32")).toBe(3n);
    expect(count("192.0.2.10-50")).toBe(41n);
    expect(count("192.0.2.250-192.0.3.5")).toBe(12n);
    expect(count("192.0.2.0/24", "192.0.2.10-20", "192.0.2.5")).toBe(254n);
    expect(count("10.0.0.0/8")).toBe(16_777_214n);
    expect(count("2001:db8::/120", "2001:db8::1")).toBe(256n);
    expect(count("2001:db8::/64")).toBe(18_446_744_073_709_551_616n);
    expect(count("[2001:db8::ffff:192.0.2.1]")).toBe(1n);
    expect(countAddresses(["printer.lan"])).toBeNull();
    expect(countAddresses(["192.0.2.50-10"])).toBeNull();
  });

  it("says which entry holds an address never scanned", () => {
    expect(countAddresses(["192.0.2.0/24", "127.0.0.1"])?.refused).toEqual({ entry: "127.0.0.1", why: "loopback" });
    expect(countAddresses(["169.254.1.0/24"])?.refused?.why).toBe("linkLocal");
    expect(countAddresses(["fe80::1"])?.refused?.why).toBe("linkLocal");
    expect(countAddresses(["192.0.2.0/24"])?.refused).toBeNull();
  });

  it("writes addresses back", () => {
    expect(formatIp(false, 3221225985n)).toBe("192.0.2.1");
    expect(formatIp(true, (0x20010db8n << 96n) | 1n)).toBe("2001:db8::1");
    expect(formatIp(true, 0n)).toBe("::");
  });

  it("offers the first part one scan covers", () => {
    expect(firstPart("10.0.0.0/8")).toBe("10.0.0.0/22");
    expect(firstPart("192.0.2.0/24")).toBeNull();
    expect(firstPart("10.0.0.1-10.0.10.0")).toBe("10.0.0.1-10.0.4.0");
    expect(firstPart("2001:db8::/64")).toBe("2001:db8::/118");
  });

  it("shares a large range out into scans that fit, within the limit", () => {
    expect(splitPlan(["10.1.0.0/20"], 50)).toEqual([
      ["10.1.0.0/22"],
      ["10.1.4.0/22"],
      ["10.1.8.0/22"],
      ["10.1.12.0/22"],
    ]);
    expect(splitPlan(["10.1.0.0/21", "192.0.2.0/24"], 50)).toEqual([
      ["10.1.0.0/22"],
      ["10.1.4.0/22"],
      ["192.0.2.0/24"],
    ]);
    expect(splitPlan(["10.0.0.1-10.0.8.0"], 50)).toEqual([
      ["10.0.0.1-10.0.4.0"],
      ["10.0.4.1-10.0.8.0"],
    ]);
    expect(splitPlan(["10.1.0.0/20"], 3)).toBeNull();
    expect(splitPlan(["10.0.0.0/8"], 50)).toBeNull();
    expect(splitPlan(["192.0.2.0/24"], 50)).toBeNull();
  });

  it("places a network inside a range and gives the widest block around it", () => {
    expect(within("10.1.10.0/24", "10.0.0.0/8")).toBe(true);
    expect(within("10.1.10.0/24", "192.168.0.0/16")).toBe(false);
    expect(within("10.1.10.0/24", "10.1.10.1-10.1.10.200")).toBe(false);
    expect(within("printer.lan", "10.0.0.0/8")).toBe(false);
    expect(widestAround("10.1.10.0/24")).toBe("10.1.8.0/22");
    expect(widestAround("10.1.8.0/22")).toBeNull();
  });
});
