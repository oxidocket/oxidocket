// SPDX-License-Identifier: MPL-2.0

// A component that no screen uses is one that nobody can reach.
import { readdirSync, readFileSync } from 'node:fs';
import { expect, it } from 'vitest';

const src = new URL('.', import.meta.url);
const files = readdirSync(src, { recursive: true }).map(String);

it('uses every component somewhere', () => {
  const code = files.filter((f) => /\.(svelte|js)$/.test(f) && !/\.test\.js$/.test(f));
  const used = new Set(code.flatMap((f) => [...readFileSync(new URL(f, src), 'utf8').matchAll(/([\w-]+\.svelte)['"]/g)].map((m) => m[1])));
  const unused = files.filter((f) => f.endsWith('.svelte') && !f.includes('__fixtures__') && !used.has(f.split('/').pop()));
  expect(unused).toEqual([]);
});
