// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

import { expect, it } from 'vitest';
import { safeColor } from '../lib/format.js';
import { files, readCode } from '../lib/sources.testing.js';
import * as pickerItems from './pickerItems.js';

const { issueItems, statusItems, typeItems } = pickerItems;
const ODD = 'red;background:url(x)';

it('offers only plain hex colors of types and statuses', () => {
  const type = (id, color) => ({ id, name: id, icon: 'bug', color });
  const issue = (key, color) => ({ id: `id of ${key}`, key, summary: 'Words', type: type('t', color) });
  // The color that the icon of the type has everywhere else.
  const colors = ['#12ab34', safeColor(ODD, 't')];
  expect(typeItems([type('t', '#12ab34'), type('t', ODD)]).map((item) => item.iconColor)).toEqual(colors);
  expect(statusItems([{ id: 't', name: 'a', category: 'todo', color: '#12ab34' }, { id: 't', name: 'b', category: 'todo', color: ODD }]).map((item) => item.dot)).toEqual(colors);
  const items = issueItems([issue('OXI-1', '#12ab34'), issue('OXI-2', ODD)]);
  expect(items.map((item) => item.iconColor)).toEqual(colors);
  expect(items[0]).toMatchObject({ id: 'OXI-1', issueId: 'id of OXI-1', label: 'Words', hint: 'OXI-1', icon: 'bug', keywords: 'OXI-1' });
});

it('is the only place that gives an option the color of a type', () => {
  expect(files.filter((file) => /\biconColor:/.test(readCode(file)))).toEqual(['issues/pickerItems.js']);
});
