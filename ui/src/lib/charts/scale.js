// SPDX-License-Identifier: MPL-2.0

// Small chart math: linear scales, clean axis maxima and ticks, SVG paths.
// Hand-rolled (no chart library): the board reports need a handful of
// forms, drawn as plain SVG.

/** A linear scale from `domain` to `range`, with `.invert`. */
export function linear([d0, d1], [r0, r1]) {
  const span = d1 - d0 || 1;
  const f = (v) => r0 + ((v - d0) / span) * (r1 - r0);
  f.invert = (p) => d0 + ((p - r0) / (r1 - r0 || 1)) * span;
  return f;
}

/** The axis top: the value rounded up to 1, 1.5, 2, 2.5, 3, 4, 5, 6, 8 or 10 × a power of ten. */
export function niceMax(v) {
  if (!(v > 0)) return 1;
  const p = 10 ** Math.floor(Math.log10(v));
  const step = [1, 1.5, 2, 2.5, 3, 4, 5, 6, 8, 10].find((m) => m * p >= v - 1e-9);
  return Number((step * p).toPrecision(12));
}

const isClean = (step) => {
  const p = 10 ** Math.floor(Math.log10(step));
  return [1, 2, 2.5, 5, 10].some((m) => Math.abs(step / p - m) < 1e-9);
};

/**
 * `n` + 1 evenly spaced ticks from 0 to `max`. Without `n`, the count
 * nearest four (3-6) whose step is a clean number (1, 2, 2.5 or 5 × 10^k).
 */
export function ticks(max, n) {
  const count = n ?? [4, 3, 5, 6].find((k) => isClean(max / k)) ?? 4;
  return Array.from({ length: count + 1 }, (_, i) => Number(((max * i) / count).toPrecision(12)));
}

const full = new Intl.NumberFormat('en-US', { maximumFractionDigits: 1 });
const compact = new Intl.NumberFormat('en-US', { notation: 'compact', maximumFractionDigits: 1 });
/** In full under 10,000; compact above. */
export const formatTick = (v) => (Math.abs(v) >= 10_000 ? compact.format(v) : full.format(v));

/** A line through points; `null` y values break it. */
export function linePath(points) {
  let d = '';
  let pen = false;
  for (const [x, y] of points) {
    if (y == null) {
      pen = false;
      continue;
    }
    d += `${pen ? 'L' : 'M'}${round(x)},${round(y)}`;
    pen = true;
  }
  return d;
}

/** A closed area between a top line and a bottom line (same xs; nulls skipped). */
export function bandPath(xs, top, bottom) {
  const pts = xs.map((x, i) => [x, top[i], bottom[i]]).filter(([, t, b]) => t != null && b != null);
  if (!pts.length) return '';
  const up = pts.map(([x, t]) => `${round(x)},${round(t)}`).join('L');
  const down = [...pts].reverse().map(([x, , b]) => `${round(x)},${round(b)}`).join('L');
  return `M${up}L${down}Z`;
}

/** Index of the x closest to `px`. */
export function nearestIndex(xs, px) {
  let best = -1;
  let dist = Infinity;
  xs.forEach((x, i) => {
    const d = Math.abs(x - px);
    if (d < dist) (dist = d), (best = i);
  });
  return best;
}

/** Label positions moved down until they are at least `gap` apart, keeping their order. */
export function spreadLabels(ys, gap) {
  const order = ys.map((y, i) => [y, i]).sort((a, b) => a[0] - b[0]);
  const out = [...ys];
  let last = -Infinity;
  for (const [y, i] of order) {
    out[i] = Math.max(y, last + gap);
    last = out[i];
  }
  return out;
}

const round = (n) => Math.round(n * 10) / 10;
