import { describe, expect, it } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { mirror } from "@/test/mirrors";

import {
  describeGroup,
  describeMirror,
  durationText,
  groupMirrors,
  intervalText,
  minuteText,
  mirrorRole,
  nextSync,
  shortTime,
  snapshotTime,
  syncHint,
  upstreamText,
} from "./mirrors";

describe("mirror helpers", () => {
  it("describes a mirror on one line", () => {
    expect(upstreamText("https://deb.debian.org/debian/")).toBe("deb.debian.org/debian");
    expect(describeMirror(mirror())).toBe("apt · deb.debian.org/debian · main contrib · amd64 arm64");
    expect(describeMirror(mirror(), { distribution: true })).toBe(
      "apt · deb.debian.org/debian · bookworm · main contrib · amd64 arm64",
    );
    expect(describeMirror(mirror({ family: "dnf", distribution: "", components: [], architectures: [] }))).toBe(
      "dnf · deb.debian.org/debian · all architectures",
    );
  });

  it("says whether a sync publishes a snapshot by itself", () => {
    expect(syncHint({ auto_snapshot: true })).toBe(
      "Downloads the new packages from the source, then publishes a snapshot that servers use.",
    );
    expect(syncHint({ auto_snapshot: false })).toMatch(/once you create a snapshot on the mirror’s page/);
  });

  it("writes intervals in their largest whole unit", () => {
    expect(intervalText(43_200)).toBe("every 12 h");
    expect(intervalText(86_400)).toBe("every 1 d");
    expect(intervalText(900)).toBe("every 15 min");
    expect(intervalText(5_400)).toBe("every 90 min");
    expect(intervalText(null)).toBe("manual syncs only");
  });

  it("puts the next sync one interval after the last one started", () => {
    const m = { sync_interval_s: 3600 };
    expect(nextSync(m, { started_at: "2026-10-22T08:00:00Z" }, false)?.toISOString()).toBe("2026-10-22T09:00:00.000Z");
    expect(nextSync(m, null, false)?.getTime()).toBe(0);
    expect(nextSync(m, undefined, false)).toBeNull();
    expect(nextSync(m, { started_at: "2026-10-22T08:00:00Z" }, true)).toBeNull();
    expect(nextSync({ sync_interval_s: null }, null, false)).toBeNull();
  });

  it("formats times and durations like the handoff", () => {
    const now = new Date(2026, 9, 22, 14, 0);
    expect(shortTime(new Date(2026, 9, 22, 20, 30), now)).toBe("20:30");
    expect(shortTime(new Date(2026, 9, 23, 2, 0), now)).toBe("23 Oct 02:00");
    expect(minuteText(new Date(2026, 9, 22, 8, 0, 59).toISOString())).toBe("22 Oct 2026 08:00");
    expect(durationText(42_000)).toBe("42 s");
    expect(durationText(252_000)).toBe("4 min 12 s");
    expect(durationText(542_000)).toBe("9 min 02 s");
    expect(durationText(3_900_000)).toBe("1 h 05 min");
  });
});

describe("mirror helpers in French", () => {
  it("speak the active language", () => {
    setActiveLocale("fr");
    expect(intervalText(12 * 3600)).toBe("toutes les 12 h");
    expect(intervalText(86_400)).toBe("toutes les 1 j");
    expect(intervalText(null)).toBe("synchronisations manuelles uniquement");
    expect(durationText(252_000)).toBe("4 min 12 s");
    expect(shortTime(new Date(2026, 8, 23, 2, 0), new Date(2026, 8, 24))).toBe("23 sept. 02:00");
  });
});

describe("mirrors by distribution", () => {
  it("tells a repository's distribution and role from its catalog name", () => {
    expect(mirrorRole("debian-13")).toEqual({ distribution: "debian-13", role: "main" });
    expect(mirrorRole("debian-13-security")).toEqual({ distribution: "debian-13", role: "security" });
    expect(mirrorRole("ubuntu-24.04-updates")).toEqual({ distribution: "ubuntu-24.04", role: "updates" });
    expect(mirrorRole("rocky-9-appstream")).toEqual({ distribution: "rocky-9", role: "appstream" });
    // A name that is only a suffix stays a main repository of its own.
    expect(mirrorRole("-updates")).toEqual({ distribution: "-updates", role: "main" });
  });

  it("groups mirrors under the catalog's name, main repository first", () => {
    const groups = groupMirrors(
      [
        mirror({ name: "rocky-9-appstream", family: "dnf", architectures: ["x86_64"], components: [] }),
        mirror({ name: "debian-13-updates" }),
        mirror({ name: "debian-13" }),
        mirror({ name: "rocky-9-baseos", family: "dnf", architectures: [], components: [] }),
        mirror({ name: "debian-13-security" }),
        mirror({ name: "internal" }),
      ],
      [
        { id: "debian-13", name: "Debian 13 (trixie)" },
        { id: "rocky-9", name: "Rocky Linux 9" },
      ],
    );
    expect(groups.map((g) => [g.id, g.title, g.codename, g.mirrors.map((m) => m.name)])).toEqual([
      ["rocky-9", "Rocky Linux 9", null, ["rocky-9-baseos", "rocky-9-appstream"]],
      ["debian-13", "Debian 13", "trixie", ["debian-13", "debian-13-security", "debian-13-updates"]],
      ["internal", "internal", null, ["internal"]],
    ]);
    expect(describeGroup(groups[1]!.mirrors)).toBe("apt · amd64 arm64 · main contrib");
    // One repository copying every architecture: the group copies them all.
    expect(describeGroup(groups[0]!.mirrors)).toBe("dnf · all architectures");
  });

  it("reads when a snapshot with the default name was made", () => {
    expect(snapshotTime("20261217T163914Z")?.toISOString()).toBe("2026-12-17T16:39:14.000Z");
    expect(snapshotTime("before-upgrade")).toBeNull();
    expect(snapshotTime("20261217T1639Z")).toBeNull();
  });
});
