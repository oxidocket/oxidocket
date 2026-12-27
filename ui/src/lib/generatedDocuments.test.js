// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

// The server finds what a text refers to, and its words, without rendering it.
// Both sides read the same generated documents: here, what a reader can follow
// and sees is written down; crates/oxidocket/src/work/markdown_refs.rs checks that
// the server misses no reference, and src/search/seen.rs that it reads the same. After a change to the reading view, write the file again with
//   UPDATE_GENERATED=1 npx vitest run src/lib/generatedDocuments.test.js
import { readFileSync, writeFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { addresses, besideMarks, codeBits, endsInCode, everyList, generate, generateLists, generateReferences, generateWords, howMany, liveReferences, referencesIn, textOf, visibleText } from './generatedDocuments.js';
import { mentionNames } from './mentions.js';

const FIXTURES = '../crates/oxidocket/tests/fixtures';
const FILE = `${FIXTURES}/markdown_generated.json`;
const REFERENCES = `${FIXTURES}/markdown_references_generated.json`;
const write = (file, documents) => writeFileSync(file, `[\n${documents.map((d) => JSON.stringify(d)).join(',\n')}\n]\n`);

it('renders the references and words that the server is tested with', () => {
  const documents = [generate, generateWords].flatMap((make) => Array.from({ length: 1000 }, (_, seed) => make(seed))).map((markdown) => ({ markdown, pages: liveReferences(markdown), text: visibleText(markdown) }));
  if (process.env.UPDATE_GENERATED) write(FILE, documents);
  expect(JSON.parse(readFileSync(FILE, 'utf8'))).toEqual(documents);
  // Many of them have something to find.
  expect(documents.filter((d) => d.pages.length).length).toBeGreaterThan(500);
});

describe('what is a reference in a text, and what is not', () => {
  /** Without what is empty. */
  const found = (markdown) => ({ markdown, ...Object.fromEntries(Object.entries(referencesIn(markdown)).filter(([, all]) => all.length)) });

  const { cases } = JSON.parse(readFileSync(`${FIXTURES}/markdown_references.json`, 'utf8'));
  it.each(cases.map((c) => [c.markdown, c]))('%j', (markdown, expected) => {
    expect(found(markdown)).toEqual(expected);
  });

  const documents = [...besideMarks(), ...Array.from({ length: 2000 }, (_, seed) => generateReferences(seed)), ...addresses(), ...Array.from({ length: 1000 }, (_, seed) => generateLists(seed))];
  it('is the same as the server is tested with', () => {
    const all = documents.map(found);
    if (process.env.UPDATE_GENERATED) write(REFERENCES, all);
    expect(JSON.parse(readFileSync(REFERENCES, 'utf8'))).toEqual(all);
    for (const kind of ['mentions', 'issues', 'pages', 'words', 'code']) expect(all.filter((d) => d[kind]).length, kind).toBeGreaterThan(100);
  });

  it('is looked up: everybody who can become a chip', () => {
    for (const markdown of [...cases.map((c) => c.markdown), ...documents]) {
      expect(mentionNames(markdown).map((name) => `@${name}`), markdown).toEqual(expect.arrayContaining(referencesIn(markdown).mentions));
    }
  });
});

describe('where a list ends, in all texts of a few lines', () => {
  const LISTS = `${FIXTURES}/markdown_lists.json`;
  it('is as the server is tested with', () => {
    const all = everyList().map((places) => ({ places, code: Buffer.from(codeBits(places)).toString('base64') }));
    if (process.env.UPDATE_GENERATED) write(LISTS, all);
    expect(JSON.parse(readFileSync(LISTS, 'utf8'))).toEqual(all);
  });

  it('is read as the reading view shows it', () => {
    for (const places of everyList()) {
      for (let n = 0; n < howMany(places); n += 97) {
        const markdown = textOf(places, n);
        expect(referencesIn(markdown).code.includes('OXI-1'), markdown).toBe(endsInCode(markdown));
      }
    }
  });
});
