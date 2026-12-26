// SPDX-License-Identifier: MPL-2.0

// @vitest-environment node
// The build rewrites new syntax for the browsers it supports (Vite's default
// target: Chrome 111, Firefox 114, Safari 16.4), but not calls to functions
// that those do not have. One such call, and nobody there can post a comment.
import { expect, it } from 'vitest';
import { files, readCode } from './sources.testing.js';

/** Functions some of them do not have. Add what you come across. */
const STATIC = ['Promise.withResolvers', 'Promise.try', 'Object.groupBy', 'Map.groupBy', 'Array.fromAsync', 'AbortSignal.any', 'URL.canParse', 'URL.parse', 'RegExp.escape', 'Iterator.from', 'Uint8Array.fromBase64', 'Uint8Array.fromHex'];
const METHODS = [
  ...['intersection', 'symmetricDifference', 'isSubsetOf', 'isSupersetOf', 'isDisjointFrom'],
  ...['isWellFormed', 'toWellFormed', 'toBase64', 'setFromBase64'],
  ...['showPopover', 'hidePopover', 'togglePopover', 'checkVisibility', 'startViewTransition', 'requestIdleCallback', 'caretPositionFromPoint', 'moveBefore', 'getHTML', 'setHTMLUnsafe'],
];
const name = (names) => names.map((n) => n.replace('.', '\\.')).join('|');
/** Called without asking whether it is there (`?.(`). Also the methods of iterators, as in `map.values().map(…)`. */
const TOO_NEW = new RegExp(`\\b(?:${name(STATIC)})\\b(?!\\?\\.)|\\b(?:${name(METHODS)})\\(|\\.(?:values|keys|entries)\\(\\)\\.(?:map|filter|take|drop|flatMap|reduce|toArray|forEach|some|every|find)\\(`, 'g');
const tooNew = (code) => code.match(TOO_NEW) ?? [];

it('no file calls what a supported browser does not have', () => {
  expect(files.length).toBeGreaterThan(100);
  expect(files.flatMap((f) => tooNew(readCode(f)).map((call) => `${f}: ${call}`))).toEqual([]);
});
it('would find it', () => {
  expect(tooNew('const a = Promise.withResolvers();')).toEqual(['Promise.withResolvers']);
  expect(tooNew('if (!URL.canParse(x)) menu.showPopover();')).toEqual(['URL.canParse', 'showPopover(']);
  expect(tooNew('m.values().map(f); Object.values(m).map(f); [...m.keys()].map(f)')).toEqual(['.values().map(']);
  expect(tooNew('AbortSignal.any?.([a, b]); menu?.showPopover?.();')).toEqual([]);
});
