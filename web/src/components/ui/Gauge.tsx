import styles from "./Gauge.module.css";

/** Where the dial starts and how far it turns, in degrees, clockwise from three o'clock. */
const FROM = 150;
const SWEEP = 240;
const CX = 100;
const CY = 96;
const R = 78;
/** The radius of the thin ring of the thresholds, outside the dial. */
const BAND_R = R + 11;
/** The box: the band ring's outer edge is 9 units from each side; the end labels sit below the dial. */
const WIDTH = 200;
const HEIGHT = 168;
/** The end labels' line, 10 units under the round caps of the dial's ends so they are never covered. */
const END_Y = 162;
/** The end labels' outer edges, level with the band ring's: long labels grow inwards, never out of the box. */
const END_X = CX - BAND_R - 2;

const point = (angle: number, r = R) => {
  const rad = (angle * Math.PI) / 180;
  return `${(CX + r * Math.cos(rad)).toFixed(2)} ${(CY + r * Math.sin(rad)).toFixed(2)}`;
};

const clamp = (v: number) => Math.min(Math.max(v, 0), 1);

/**
 * The SVG path of the dial between `a` and `b`, fractions of the sweep. It
 * always runs clockwise from the lower to the higher one, so a stretch given
 * backwards never goes round through the opening at the bottom.
 */
export function arc(a: number, b: number, r = R): string {
  const from = FROM + SWEEP * clamp(Math.min(a, b));
  const to = FROM + SWEEP * clamp(Math.max(a, b));
  return `M ${point(from, r)} A ${r} ${r} 0 ${to - from > 180 ? 1 : 0} 1 ${point(to, r)}`;
}

/** `value`'s place between `min` and `max`, from 0 to 1. */
export const fraction = (value: number, min: number, max: number): number =>
  Math.min(Math.max((value - min) / (max - min || 1), 0), 1);

/**
 * The coloured stretches as fractions of the dial: each clamped to the
 * scale and running upwards, the empty ones left out.
 */
export function bandArcs(
  bands: { from: number; to: number; color: string }[],
  min: number,
  max: number,
): { a: number; b: number; color: string }[] {
  return bands
    .map((band) => {
      const ends = [fraction(band.from, min, max), fraction(band.to, min, max)];
      return { a: Math.min(...ends), b: Math.max(...ends), color: band.color };
    })
    .filter((band) => band.b > band.a);
}

/** The figure's size: 30 units, smaller for a long text so it stays inside the dial. */
const figureSize = (text: string) => Math.min(30, Math.floor(270 / Math.max(text.length, 1)));

/**
 * One value on a dial between `min` and `max`, drawn in SVG so it scales
 * with its box, on a page or a screen. The thresholds colour a thin outer
 * ring; the value's arc takes the colour of the band it is in. Everything
 * stays inside the box, whatever the bands and the length of the labels.
 */
export function Gauge({
  value,
  min,
  max,
  format,
  color,
  bands = [],
  label,
}: {
  value: number | null;
  min: number;
  max: number;
  format: (v: number) => string;
  /** The value arc's colour, a CSS value. */
  color: string;
  /** Coloured stretches of the outer ring, in values. */
  bands?: { from: number; to: number; color: string }[];
  /** What a screen reader hears. */
  label: string;
}) {
  const figure = value === null ? "–" : format(value);
  return (
    <svg className={styles.gauge} viewBox={`0 0 ${WIDTH} ${HEIGHT}`} role="img" aria-label={label}>
      <path className={styles.track} d={arc(0, 1)} />
      {bandArcs(bands, min, max).map((b, i) => (
        <path key={i} className={styles.band} d={arc(b.a, b.b, BAND_R)} stroke={b.color} data-testid="gauge-band" />
      ))}
      {value !== null && fraction(value, min, max) > 0 && (
        <path className={styles.value} d={arc(0, fraction(value, min, max))} stroke={color} data-testid="gauge-value" />
      )}
      <text className={styles.figure} x={CX} y={CY + 8} textAnchor="middle" style={{ fontSize: figureSize(figure) }}>
        {figure}
      </text>
      <text className={styles.end} x={END_X} y={END_Y} textAnchor="start">
        {format(min)}
      </text>
      <text className={styles.end} x={WIDTH - END_X} y={END_Y} textAnchor="end">
        {format(max)}
      </text>
    </svg>
  );
}
