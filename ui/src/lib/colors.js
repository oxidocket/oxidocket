// SPDX-License-Identifier: MPL-2.0

// Colour names for screen readers and tooltips: "Green #3fb889", not a bare hex.

const PRESETS = {
  '#3fb889': 'Green',
  '#4f8fd8': 'Blue',
  '#9a6fe0': 'Purple',
  '#d9594f': 'Red',
  '#d9894a': 'Orange',
  '#d4b13f': 'Yellow',
  '#3fb2c4': 'Teal',
  '#c86fae': 'Pink',
  '#64748b': 'Slate',
  '#3b82f6': 'Blue',
  '#06b6d4': 'Cyan',
  '#22c55e': 'Green',
  '#84cc16': 'Lime',
  '#eab308': 'Yellow',
  '#f97316': 'Orange',
  '#ef4444': 'Red',
  '#ec4899': 'Pink',
  '#a855f7': 'Purple',
};

// Hue ranges (upper bound in degrees) to names.
const HUES = [
  [15, 'Red'],
  [40, 'Orange'],
  [65, 'Yellow'],
  [90, 'Lime'],
  [160, 'Green'],
  [190, 'Teal'],
  [200, 'Cyan'],
  [250, 'Blue'],
  [290, 'Purple'],
  [335, 'Pink'],
  [360, 'Red'],
];

/** A colour's name: a preset's own, or one from its hue (grey shades by lightness). */
export function colorName(hex) {
  const h = String(hex).toLowerCase();
  if (PRESETS[h]) return PRESETS[h];
  const m = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/.exec(h);
  if (!m) return 'Colour';
  const [r, g, b] = m.slice(1).map((x) => parseInt(x, 16) / 255);
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const light = (max + min) / 2;
  const sat = max === min ? 0 : (max - min) / (1 - Math.abs(2 * light - 1));
  if (light < 0.1) return 'Black';
  if (light > 0.92) return 'White';
  if (sat < 0.15) return 'Grey';
  const d = max - min;
  let hue = max === r ? ((g - b) / d) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
  hue = (hue * 60 + 360) % 360;
  return HUES.find(([upTo]) => hue < upTo)[1];
}

/** "Green #3fb889". */
export const colorLabel = (hex) => `${colorName(hex)} ${String(hex).toLowerCase()}`;
