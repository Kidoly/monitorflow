// Takes the README's screenshots and short tour (docs/images/screens/) from
// the static demo (docs/demo.md): in English, in the light and the dark
// theme, at 1280 by 800 pixels, with the demo's banner hidden. The two
// pages with an incident have the sidebar collapsed, so the AI's chat stands beside
// the incident.
//
//   npm run build:demo
//   python3 -m http.server -d out 4173 --bind 127.0.0.1 &
//   node scripts/readme-screens.ts <playwright> http://127.0.0.1:4173
//
// <playwright> is a folder whose node_modules holds playwright-core; it is
// not a dependency of the web interface. Options:
//
//   --browser=<path>  the Chromium to drive (default /usr/bin/chromium)
//   --out=<folder>    where the images go (default docs/images/screens)
//   --only=a,b        take only these, e.g. --only=fleet,tour
//
// ffmpeg turns each screenshot into a 256-colour PNG and img2webp makes the
// tour; both must be on PATH.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

/** The size of every screenshot, in CSS pixels. */
export const VIEWPORT = { width: 1280, height: 800 };
/** The tour is drawn at three quarters of the viewport: 960 by 600 pixels. */
export const TOUR_SCALE = 0.75;
/** img2webp's lossy quality: the tour stays near 200 kB, its text still sharp. */
export const TOUR_QUALITY = 70;
/** Frames of a cursor move, 25 a second. */
export const MOVE_FRAME_MS = 40;
/**
 * A scroll of the tour: five steps 80 ms apart. Each step is a whole new picture of about 20 kB,
 * so a scroll at 25 frames a second would more than double the tour's size.
 */
export const SCROLL_STEPS = 5;
export const SCROLL_FRAME_MS = 80;
/** The screenshots, each also taken as `<name>-dark.png`, then the tour. */
export const NAMES = ["fleet", "incident", "ai-diagnosis", "dashboard", "campaign", "uptime", "tour"] as const;
const THEMES = ["light", "dark"] as const;

type Theme = (typeof THEMES)[number];
export type Point = { x: number; y: number };
export type Frame = { file: string; ms: number; hash: string };
export type Options = { playwright: string; url: string; browser: string; out: string; only: string[] };

// The few Playwright calls used here, typed by hand: playwright-core is loaded from a folder at run time.
type Box = { x: number; y: number; width: number; height: number };
interface Locator {
  first(): Locator;
  getByRole(role: string, options?: { name?: string; exact?: boolean }): Locator;
  getByText(text: string, options?: { exact?: boolean }): Locator;
  waitFor(options?: { state?: string; timeout?: number }): Promise<void>;
  boundingBox(): Promise<Box | null>;
  click(): Promise<void>;
  evaluate<R>(fn: (el: Element) => R): Promise<R>;
}
interface Page {
  goto(url: string, options?: { waitUntil?: string }): Promise<unknown>;
  waitForLoadState(state: string, options?: { timeout?: number }): Promise<void>;
  waitForFunction(fn: () => boolean, arg?: unknown, options?: { timeout?: number }): Promise<unknown>;
  waitForTimeout(ms: number): Promise<void>;
  screenshot(options?: { path?: string; type?: string }): Promise<Uint8Array>;
  evaluate<A, R>(fn: (arg: A) => R, arg: A): Promise<R>;
  getByRole(role: string, options?: { name?: string; exact?: boolean; level?: number }): Locator;
  getByText(text: string, options?: { exact?: boolean }): Locator;
  getByPlaceholder(text: string): Locator;
  mouse: { move(x: number, y: number): Promise<void>; click(x: number, y: number): Promise<void> };
  keyboard: { type(text: string): Promise<void> };
}
interface Context {
  addInitScript<A>(fn: (arg: A) => void, arg: A): Promise<void>;
  newPage(): Promise<Page>;
  close(): Promise<void>;
}
interface Browser {
  newContext(options: Record<string, unknown>): Promise<Context>;
  close(): Promise<void>;
}

/** Reads the command line; throws with the usage when it is wrong. */
export function parseArgs(argv: readonly string[], repo: string): Options {
  const positional = argv.filter((a) => !a.startsWith("--"));
  const flag = (name: string) => argv.find((a) => a.startsWith(`--${name}=`))?.slice(name.length + 3);
  const known = new Set(["browser", "out", "only"]);
  const unknown = argv.filter((a) => a.startsWith("--") && !known.has(a.slice(2).split("=")[0]!));
  const only = (flag("only") ?? NAMES.join(",")).split(",").filter(Boolean);
  const wrong = only.filter((n) => !(NAMES as readonly string[]).includes(n));
  if (positional.length !== 2 || unknown.length > 0 || wrong.length > 0) {
    throw new Error(
      "usage: node scripts/readme-screens.ts <folder with node_modules/playwright-core> <demo URL>" +
        ` [--browser=/usr/bin/chromium] [--out=docs/images/screens] [--only=${NAMES.join(",")}]`,
    );
  }
  return {
    playwright: resolve(positional[0]!),
    url: positional[1]!.replace(/\/+$/, ""),
    browser: flag("browser") ?? "/usr/bin/chromium",
    out: resolve(flag("out") ?? join(repo, "docs/images/screens")),
    only,
  };
}

/** Slow at both ends, like a hand moving a mouse. */
export function ease(t: number): number {
  return t < 0.5 ? 4 * t * t * t : 1 - (-2 * t + 2) ** 3 / 2;
}

/** The cursor's positions from `from` to `to`, one per frame, `to` last: longer moves take a little longer. */
export function path(from: Point, to: Point): Point[] {
  const distance = Math.hypot(to.x - from.x, to.y - from.y);
  if (distance < 1) return [to];
  const ms = Math.min(900, 360 + distance * 0.6);
  const steps = Math.max(2, Math.round(ms / MOVE_FRAME_MS));
  return Array.from({ length: steps }, (_, i) => {
    const t = ease((i + 1) / steps);
    return { x: Math.round(from.x + (to.x - from.x) * t), y: Math.round(from.y + (to.y - from.y) * t) };
  });
}

/** Where the window is at each step of a scroll from `from` to `to`, `to` last; nothing when already there. */
export function scrollSteps(from: number, to: number): number[] {
  if (Math.abs(to - from) < 1) return [];
  return Array.from({ length: SCROLL_STEPS }, (_, i) => Math.round(from + (to - from) * ease((i + 1) / SCROLL_STEPS)));
}

/** Joins frames that look the same into one shown for their total time. */
export function mergeFrames(frames: readonly Frame[]): Frame[] {
  const merged: Frame[] = [];
  for (const frame of frames) {
    const last = merged.at(-1);
    if (last && last.hash === frame.hash) last.ms += frame.ms;
    else merged.push({ ...frame });
  }
  return merged;
}

/** img2webp's arguments for an endless loop of `frames`, lossy at `quality`. */
export function img2webpArgs(frames: readonly Frame[], out: string, quality: number): string[] {
  const args = ["-loop", "0", "-lossy", "-q", String(quality), "-m", "6"];
  for (const frame of frames) args.push("-d", String(frame.ms), frame.file);
  return [...args, "-o", out];
}

// The demo's banner, which the README's images leave out (docs/demo.md).
const HIDE_BANNER = ":root[data-demo]{--demo-banner-h:0px !important}body>[role=note]{display:none !important}";

function prepare({ theme, css }: { theme: Theme; css: string }) {
  try {
    localStorage.setItem("monitorflow.locale", "en");
    localStorage.setItem("monitorflow.theme", theme);
  } catch {
    // The theme then follows the context's colour scheme, which is the same.
  }
  document.addEventListener("DOMContentLoaded", () => {
    const style = document.createElement("style");
    style.textContent = css;
    document.head.appendChild(style);
  });
}

/** Waits for the page to be drawn: data loaded, no skeleton, fonts in. */
async function settle(page: Page) {
  await page.waitForLoadState("networkidle", { timeout: 10_000 }).catch(() => undefined);
  await page.waitForFunction(
    () =>
      document.fonts.status === "loaded" &&
      !document.querySelector('[aria-busy="true"]') &&
      !document.body.innerText.includes("Loading…"),
    undefined,
    { timeout: 15_000 },
  );
  await page.waitForTimeout(500);
}

async function open(page: Page, url: string) {
  await page.goto(url, { waitUntil: "load" });
  await settle(page);
}

async function center(locator: Locator): Promise<Point> {
  await locator.waitFor({ state: "visible", timeout: 15_000 });
  const box = await locator.boundingBox();
  if (!box) throw new Error("an element to click has no box");
  return { x: Math.round(box.x + box.width / 2), y: Math.round(box.y + box.height / 2) };
}

/** The left of a link's text rather than its middle: rows span the table. */
async function textStart(locator: Locator): Promise<Point> {
  await locator.waitFor({ state: "visible", timeout: 15_000 });
  const box = await locator.boundingBox();
  if (!box) throw new Error("an element to click has no box");
  return { x: Math.round(box.x + Math.min(40, box.width / 2)), y: Math.round(box.y + box.height / 2) };
}

/** How far the window scrolls for `locator` to start `margin` pixels below the top, as far as the page goes. */
async function scrollTarget(locator: Locator, margin: number): Promise<number> {
  const { top, max } = await locator.evaluate((el) => ({
    top: el.getBoundingClientRect().top + window.scrollY,
    max: document.documentElement.scrollHeight - window.innerHeight,
  }));
  return Math.round(Math.max(0, Math.min(max, top - margin)));
}

/** Scrolls the window so `locator` starts `margin` pixels below the top. */
async function scrollTo(page: Page, locator: Locator, margin: number) {
  await page.evaluate((y: number) => window.scrollTo(0, y), await scrollTarget(locator, margin));
  await page.waitForTimeout(300);
}

const incidentTitle = (page: Page) => page.getByText("Disk used /var/lib/postgresql", { exact: true }).first();
const chat = (page: Page) => page.getByRole("region", { name: "Remediation", exact: true });

/**
 * Opens an incident from the list with the sidebar collapsed, which leaves room at 1280 pixels for
 * the AI's chat beside the incident, as on a larger screen. Scrolled down to the title, so the
 * chat shows whole, its box included. A reload brings the sidebar back.
 */
async function incidentWithChat(page: Page, url: string, title: string) {
  await open(page, `${url}/incidents/`);
  await page.getByText(title, { exact: true }).first().click();
  await settle(page);
  await page.getByRole("button", { name: "Collapse sidebar", exact: true }).click();
  await page.getByRole("button", { name: "Expand sidebar", exact: true }).waitFor({ state: "attached", timeout: 15_000 });
  await settle(page);
  await chat(page).waitFor({ state: "visible", timeout: 15_000 });
  await scrollTo(page, page.getByRole("heading", { level: 1 }).first(), 10);
}

/** How to reach the state each screenshot shows, from the fleet. */
const SCREENS: Record<string, (page: Page, url: string) => Promise<void>> = {
  fleet: (page, url) => open(page, `${url}/`),
  // db-02's disk: the AI's command waits for approval in the chat.
  incident: (page, url) => incidentWithChat(page, url, "Disk used /var/lib/postgresql"),
  // web-03's disk: the AI cleared what it could alone and offers three ways forward.
  "ai-diagnosis": (page, url) => incidentWithChat(page, url, "Disk used /"),
  dashboard: async (page, url) => {
    await open(page, `${url}/dashboards/`);
    await page.getByText("Operations overview", { exact: true }).first().click();
    await settle(page);
  },
  campaign: async (page, url) => {
    await open(page, `${url}/campaigns/`);
    await page.getByText("Security updates", { exact: true }).first().click();
    await settle(page);
  },
  uptime: async (page, url) => {
    await open(page, `${url}/reports/`);
    await scrollTo(page, page.getByRole("heading", { name: "Uptime", exact: true }), 20);
  },
};

/** Runs `command`, its errors on this terminal; throws when it fails. */
function run(command: string, args: readonly string[]) {
  execFileSync(command, args, { stdio: ["ignore", "ignore", "inherit"] });
}

/** A screenshot as a PNG of 256 colours, as the README's earlier ones: far smaller, the same to the eye. */
function savePng(source: string, target: string) {
  run("ffmpeg", [
    "-v", "error", "-y", "-i", source,
    "-filter_complex", "[0:v]split[a][b];[a]palettegen=max_colors=256:reserve_transparent=0:stats_mode=single[p];[b][p]paletteuse=dither=none",
    "-frames:v", "1", "-pred", "mixed", target,
  ]);
}

const CURSOR_ID = "readme-screens-cursor";

/** Draws the tour's cursor at `at`, pressed or not; a page change may have removed it. Light on the dark theme. */
function drawCursor({ at, pressed, id, dark }: { at: Point; pressed: boolean; id: string; dark: boolean }) {
  let cursor = document.getElementById(id);
  if (!cursor) {
    cursor = document.createElement("div");
    cursor.id = id;
    cursor.setAttribute("aria-hidden", "true");
    cursor.style.cssText = "position:fixed;left:0;top:0;z-index:2147483647;pointer-events:none;width:0;height:0";
    cursor.innerHTML =
      '<span style="position:absolute;left:-15px;top:-15px;width:26px;height:26px;border-radius:50%;' +
      'border:2px solid rgba(99,102,241,.75);background:rgba(99,102,241,.18);display:none"></span>' +
      '<svg width="24" height="24" viewBox="0 0 24 24" style="position:absolute;left:-4px;top:-3px;transform-origin:4px 3px">' +
      `<path d="M4 3v17l4.6-4.3 3.3 6.8 2.9-1.4-3.2-6.6H18z" fill="${dark ? "#fff" : "#111"}" ` +
      `stroke="${dark ? "#111" : "#fff"}" stroke-width="1.6" stroke-linejoin="round"/></svg>`;
    document.body.appendChild(cursor);
  }
  cursor.style.transform = `translate(${at.x}px, ${at.y}px)`;
  (cursor.firstElementChild as HTMLElement).style.display = pressed ? "block" : "none";
  (cursor.lastElementChild as SVGElement).style.transform = pressed ? "scale(0.85)" : "none";
}

/** Records the tour as frames: a cursor moves, clicks and types from the fleet to a dashboard. */
async function recordTour(page: Page, url: string, dir: string, theme: Theme): Promise<Frame[]> {
  const frames: Frame[] = [];
  let at: Point = { x: 700, y: 430 };
  const frame = async (ms: number, pressed = false) => {
    await page.evaluate(drawCursor, { at, pressed, id: CURSOR_ID, dark: theme === "dark" });
    const file = join(dir, `f${String(frames.length).padStart(4, "0")}.png`);
    const png = await page.screenshot({ type: "png" });
    writeFileSync(file, png);
    frames.push({ file, ms, hash: createHash("sha256").update(png).digest("hex") });
  };
  const moveTo = async (to: Point) => {
    for (const point of path(at, to)) {
      at = point;
      await page.mouse.move(at.x, at.y);
      await frame(MOVE_FRAME_MS);
    }
  };
  const click = async (target: Point, hold: number) => {
    await moveTo(target);
    await frame(200, true);
    await page.mouse.click(at.x, at.y);
    await settle(page);
    await frame(hold);
  };
  /** Scrolls the window, as a wheel would, until `locator` starts `margin` pixels below the top. */
  const scrollDown = async (locator: Locator, margin: number) => {
    const from = await page.evaluate(() => window.scrollY, undefined);
    for (const y of scrollSteps(from, await scrollTarget(locator, margin))) {
      await page.evaluate((top: number) => window.scrollTo(0, top), y);
      await frame(SCROLL_FRAME_MS);
    }
  };
  const sidebar = (name: string) => center(page.getByRole("navigation", { name: "Main" }).getByText(name, { exact: true }));

  await open(page, `${url}/`);
  await page.mouse.move(at.x, at.y);
  await frame(1500);
  const search = page.getByPlaceholder("Name, system, site…");
  await click(await center(search), 300);
  for (const key of "db-0") {
    await page.keyboard.type(key);
    await page.waitForTimeout(150);
    await frame(120);
  }
  await settle(page);
  await frame(900);
  await click(await textStart(page.getByText("db-02", { exact: true }).first()), 2200);
  await click(await sidebar("Incidents"), 1200);
  await click(await textStart(incidentTitle(page)), 2400);
  // Under the incident, the chat with the AI: its command waits for approval.
  await scrollDown(chat(page), 16);
  await frame(600);
  await moveTo(await center(chat(page).getByRole("button", { name: "Approve", exact: true })));
  await frame(2800);
  await click(await sidebar("Dashboards"), 1000);
  await click(await textStart(page.getByText("Operations overview", { exact: true }).first()), 3200);
  return frames;
}

async function main() {
  const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
  const options = parseArgs(process.argv.slice(2), repo);
  const require = createRequire(join(options.playwright, "node_modules", "readme-screens.js"));
  const { chromium } = require("playwright-core") as { chromium: { launch(o: object): Promise<Browser> } };
  const work = mkdtempSync(join(tmpdir(), "readme-screens-"));
  const browser = await chromium.launch({ executablePath: options.browser });
  mkdirSync(options.out, { recursive: true });
  try {
    for (const theme of THEMES) {
      const suffix = theme === "dark" ? "-dark" : "";
      const context = (scale: number) =>
        browser.newContext({
          viewport: VIEWPORT,
          deviceScaleFactor: scale,
          locale: "en-US",
          timezoneId: "Europe/Paris",
          colorScheme: theme,
          reducedMotion: "reduce",
        });
      const shots = await context(1);
      await shots.addInitScript(prepare, { theme, css: HIDE_BANNER });
      const page = await shots.newPage();
      for (const name of options.only.filter((n) => n !== "tour")) {
        await SCREENS[name]!(page, options.url);
        const raw = join(work, `${name}${suffix}.png`);
        await page.screenshot({ path: raw, type: "png" });
        savePng(raw, join(options.out, `${name}${suffix}.png`));
        console.log(`${name}${suffix}.png`);
      }
      await shots.close();

      if (options.only.includes("tour")) {
        const tour = await context(TOUR_SCALE);
        await tour.addInitScript(prepare, { theme, css: HIDE_BANNER });
        const dir = join(work, `tour${suffix}`);
        mkdirSync(dir);
        const frames = mergeFrames(await recordTour(await tour.newPage(), options.url, dir, theme));
        await tour.close();
        run("img2webp", img2webpArgs(frames, join(options.out, `tour${suffix}.webp`), TOUR_QUALITY));
      }
    }
  } finally {
    await browser.close();
    rmSync(work, { recursive: true, force: true });
  }
}

if (import.meta.main) {
  main().catch((error: unknown) => {
    console.error(error instanceof Error ? error.message : error);
    process.exit(1);
  });
}
