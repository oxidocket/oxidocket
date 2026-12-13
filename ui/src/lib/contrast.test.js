// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { ratio, themeVars } from './contrast.js';

const css = readFileSync(new URL('../styles/tokens.css', import.meta.url), 'utf8');
const themes = {
  dark: themeVars(css, ":root[data-theme='dark']"),
  light: themeVars(css, ":root[data-theme='light']"),
};

const TEXT = 4.5; // AA body text
const UI = 3; // AA non-text UI (borders of controls, focus rings, icons)

// [foreground, background, minimum]
const pairs = [
  ...['bg', 'surface', 'surface-2', 'surface-3'].flatMap((bg) => [
    ['text', bg, TEXT],
    ['text-muted', bg, TEXT],
    ['accent', bg, TEXT],
    ['danger', bg, TEXT],
    ['warn', bg, TEXT],
    ['info', bg, TEXT],
    ['focus', bg, UI],
  ]),
  ['text-faint', 'surface', TEXT],
  ['text-faint', 'bg', TEXT],
  ['accent-hover', 'surface', TEXT],
  ['on-accent', 'accent-solid', TEXT],
  ['on-accent', 'accent-solid-hover', TEXT],
  ['on-danger', 'danger-solid', TEXT],
  ['accent-soft-text', 'accent-soft', TEXT],
  ['neutral-soft-text', 'neutral-soft', TEXT],
  ['danger', 'danger-soft', TEXT],
  ['warn', 'warn-soft', TEXT],
  ['info', 'info-soft', TEXT],
  ['text', 'selection', TEXT],
  // input and button boundaries (WCAG 1.4.11 non-text contrast)
  ['control-border', 'surface', UI],
  ['control-border', 'surface-2', UI],
  ['control-border', 'bg', UI],
  ['copper', 'surface', TEXT],
  ['copper', 'bg', TEXT],
];

describe.each(Object.keys(themes))('%s theme', (name) => {
  const vars = themes[name];
  it('defines the same token names as the other theme', () => {
    const other = themes[name === 'dark' ? 'light' : 'dark'];
    expect(Object.keys(vars).sort()).toEqual(Object.keys(other).sort());
  });
  it.each(pairs)('%s on %s meets %s:1', (fg, bg, min) => {
    expect(vars[fg], fg).toBeDefined();
    expect(vars[bg], bg).toBeDefined();
    expect(ratio(vars[fg], vars[bg])).toBeGreaterThanOrEqual(min);
  });
});

describe('ratio', () => {
  it('matches known values', () => {
    expect(ratio('#000', '#fff')).toBeCloseTo(21, 0);
    expect(ratio('#777777', '#ffffff')).toBeCloseTo(4.48, 1);
  });
});
