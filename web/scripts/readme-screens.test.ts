import { resolve } from "node:path";

import { MOVE_FRAME_MS, NAMES, SCROLL_STEPS, ease, img2webpArgs, mergeFrames, parseArgs, path, scrollSteps } from "./readme-screens";

describe("parseArgs", () => {
  it("takes the Playwright folder and the demo's address, everything by default", () => {
    expect(parseArgs(["pw", "http://127.0.0.1:4173/"], "/repo")).toEqual({
      playwright: resolve("pw"),
      url: "http://127.0.0.1:4173",
      browser: "/usr/bin/chromium",
      out: "/repo/docs/images/screens",
      only: [...NAMES],
    });
  });

  it("reads the options", () => {
    const options = parseArgs(["--only=fleet,tour", "pw", "http://demo", "--browser=/opt/chrome", "--out=/tmp/x"], "/repo");
    expect(options).toMatchObject({ browser: "/opt/chrome", out: "/tmp/x", only: ["fleet", "tour"] });
  });

  it("refuses a missing address, an unknown option or an unknown image", () => {
    expect(() => parseArgs(["pw"], "/repo")).toThrow(/^usage:/);
    expect(() => parseArgs(["pw", "http://demo", "--fast"], "/repo")).toThrow(/^usage:/);
    expect(() => parseArgs(["pw", "http://demo", "--only=fleet,inventory"], "/repo")).toThrow(/^usage:/);
  });
});

describe("ease", () => {
  it("starts and ends still, halfway at half time", () => {
    expect(ease(0)).toBe(0);
    expect(ease(0.5)).toBe(0.5);
    expect(ease(1)).toBe(1);
    expect(ease(0.1)).toBeLessThan(0.1);
    expect(ease(0.9)).toBeGreaterThan(0.9);
  });
});

describe("path", () => {
  it("ends on the target, one point per frame, a long move taking longer", () => {
    const short = path({ x: 0, y: 0 }, { x: 100, y: 0 });
    const long = path({ x: 0, y: 0 }, { x: 900, y: 400 });
    expect(short.at(-1)).toEqual({ x: 100, y: 0 });
    expect(long.at(-1)).toEqual({ x: 900, y: 400 });
    expect(long.length).toBeGreaterThan(short.length);
    expect(long).toHaveLength(Math.round(900 / MOVE_FRAME_MS));
  });

  it("moves only forward", () => {
    const xs = path({ x: 10, y: 10 }, { x: 500, y: 10 }).map((p) => p.x);
    expect(xs).toEqual([...xs].sort((a, b) => a - b));
  });

  it("stays put when already there", () => {
    expect(path({ x: 5, y: 5 }, { x: 5, y: 5 })).toEqual([{ x: 5, y: 5 }]);
  });
});

describe("scrollSteps", () => {
  it("ends where it scrolls to in a few steps, slow at both ends", () => {
    const steps = scrollSteps(100, 1100);
    expect(steps).toHaveLength(SCROLL_STEPS);
    expect(steps.at(-1)).toBe(1100);
    expect(steps).toEqual([...steps].sort((a, b) => a - b));
    expect(steps[0]! - 100).toBeLessThan(1000 / SCROLL_STEPS);
  });

  it("scrolls up as well, and not at all when already there", () => {
    expect(scrollSteps(500, 0).at(-1)).toBe(0);
    expect(scrollSteps(300, 300)).toEqual([]);
  });
});

describe("mergeFrames", () => {
  it("adds the time of a frame that repeats the one before to it", () => {
    const frames = [
      { file: "a", ms: 40, hash: "1" },
      { file: "b", ms: 40, hash: "1" },
      { file: "c", ms: 900, hash: "2" },
      { file: "d", ms: 40, hash: "1" },
    ];
    expect(mergeFrames(frames)).toEqual([
      { file: "a", ms: 80, hash: "1" },
      { file: "c", ms: 900, hash: "2" },
      { file: "d", ms: 40, hash: "1" },
    ]);
    expect(frames[0]!.ms).toBe(40);
  });
});

describe("img2webpArgs", () => {
  it("loops forever, each frame after its duration", () => {
    const frames = [
      { file: "f0.png", ms: 1500, hash: "1" },
      { file: "f1.png", ms: 40, hash: "2" },
    ];
    expect(img2webpArgs(frames, "tour.webp", 70)).toEqual([
      "-loop", "0", "-lossy", "-q", "70", "-m", "6",
      "-d", "1500", "f0.png",
      "-d", "40", "f1.png",
      "-o", "tour.webp",
    ]);
  });
});
