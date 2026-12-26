// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

// The server finds what a text refers to, and its words, without rendering it.
// Both sides read the same generated documents: here, what a reader can follow
// and sees is written down; crates/oxidocket/src/work/markdown_refs.rs checks that
// the server misses no reference, and src/search/seen.rs that it reads the same. After a change to the reading view, write the file again with
//   UPDATE_GENERATED=1 npx vitest run src/lib/generatedDocuments.test.js
import { readFileSync, writeFileSync } from 'node:fs';
import { expect, it } from 'vitest';
import { generate, generateWords, liveReferences, visibleText } from './generatedDocuments.js';

const FILE = '../crates/oxidocket/tests/fixtures/markdown_generated.json';

it('renders the references and words that the server is tested with', () => {
  const documents = [generate, generateWords].flatMap((make) => Array.from({ length: 1000 }, (_, seed) => make(seed))).map((markdown) => ({ markdown, pages: liveReferences(markdown), text: visibleText(markdown) }));
  if (process.env.UPDATE_GENERATED) writeFileSync(FILE, `[\n${documents.map((d) => JSON.stringify(d)).join(',\n')}\n]\n`);
  expect(JSON.parse(readFileSync(FILE, 'utf8'))).toEqual(documents);
  // Many of them have something to find.
  expect(documents.filter((d) => d.pages.length).length).toBeGreaterThan(500);
});
