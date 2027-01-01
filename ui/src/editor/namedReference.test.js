// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

import { characterEntities } from 'character-entities';
import { expect, it } from 'vitest';
// That the app uses it, the build checks (sinks.js).
import { decodeNamedCharacterReference } from './namedReference.js';

it('reads every name as the package does that it stands in for', () => {
  const names = Object.keys(characterEntities);
  expect(names.length).toBeGreaterThan(2000);
  expect(Object.fromEntries(names.map((name) => [name, decodeNamedCharacterReference(name)]))).toEqual({ ...characterEntities });
  for (const name of ['notit', 'nothing', 'Amp', 'constructor']) expect(decodeNamedCharacterReference(name)).toBe(false);
});
