// SPDX-License-Identifier: MPL-2.0
// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { hitsIn, joinText, readQuery } from './findText.js';
import { paintHits } from './highlights.js';

const marked = (name) => [...(CSS.highlights.get(name) ?? [])].map(String);
beforeEach(() => {
  vi.stubGlobal('CSS', { highlights: new Map() });
  vi.stubGlobal('Highlight', Set);
  Range.prototype.getBoundingClientRect = () => ({ top: 5 });
});
afterEach(() => {
  vi.unstubAllGlobals();
  delete Range.prototype.getBoundingClientRect;
});

it('marks the words, tells where the one to show is, and takes only its own marks away', () => {
  const items = [{ str: 'red gr' }, { str: 'een red' }];
  const pieces = items.map(({ str }) => Object.assign(document.createElement('span'), { textContent: str }));
  const text = { ...joinText(items), pieces };
  const onfound = vi.fn();
  const reds = hitsIn(text, readQuery('red'), 0);
  const other = paintHits(text, hitsIn(text, readQuery('green'), 0), null, onfound);
  const done = paintHits(text, reds, reds[1], onfound);
  expect([marked('pdf-hits'), marked('pdf-found')]).toEqual([['gr', 'een', 'red'], ['red']]);
  expect(onfound.mock.calls).toEqual([[{ top: 5 }]]);
  done();
  expect([marked('pdf-hits'), marked('pdf-found')]).toEqual([['gr', 'een'], []]);
  other();
  expect(marked('pdf-hits')).toEqual([]);
});
