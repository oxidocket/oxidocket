// SPDX-License-Identifier: MPL-2.0

// Where a string becomes HTML or a script. Each place was reviewed; a new one
// fails here. First look for a way without it: components, textContent,
// trustedMarkdown (lib/markdown.js), markup.js for our drawings, parseHtml.js to
// read the HTML of others. If there is none, have it reviewed and add it.
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { reviewedSinks, sinksIn } from '../sinks.js';
import { files, read } from './lib/sources.testing.js';

/** What each file may have, and how often. */
const REVIEWED = {
  // Markdown, after the sanitizer.
  'lib/markdown.js': { policy: 1 },
  'issues/Markdown.svelte': { '{@html}': 1 },
  'components/InstanceBanner.svelte': { '{@html}': 1 },
  'lib/pages/insertKey.js': { innerHTML: 1 },
  // Our own drawings, by name.
  'components/markup.js': { innerHTML: 1, policy: 1 },
  'components/Icon.svelte': { '{@html}': 1 },
  'components/Logo.svelte': { '{@html}': 1 },
  // HTML of others, only to look at.
  'lib/parseHtml.js': { innerHTML: 1, parser: 1, policy: 1 },
  // Our own workers, by name.
  'lib/workers.js': { worker: 1, policy: 1 },
  'lib/trustedTypes.js': { policy: 1 },
  // Only tests use these: they read again what trusted code rendered.
  'lib/generatedDocuments.js': { innerHTML: 3 },
  'editor/readingView.js': { innerHTML: 1 },
};

it('makes HTML and scripts of strings only in reviewed places', () => {
  const found = Object.fromEntries(files.map((file) => [file.replaceAll('\\', '/'), sinksIn(read(file))]).filter(([, sinks]) => Object.keys(sinks).length));
  expect(found).toEqual(REVIEWED);
});

it('has none in what is served as it is', () => {
  const root = join(import.meta.dirname, '..');
  const served = ['index.html', ...readdirSync(join(root, 'public'), { recursive: true }).filter((f) => /\.(?:js|html)$/.test(f)).map((f) => join('public', f))];
  expect(served.length).toBeGreaterThan(1);
  for (const file of served) expect([file, sinksIn(readFileSync(join(root, file), 'utf8'))]).toEqual([file, {}]);
});

it('ends a build in which a package brings a new one', () => {
  const { transform } = reviewedSinks();
  expect(() => transform('a.innerHTML = text', '/ui/node_modules/some-package/index.js')).toThrow('some-package/index.js');
  expect(() => transform('// changed', '/ui/node_modules/prosemirror-view/dist/index.js?v=1')).toThrow('prosemirror-view');
  expect(transform('a.textContent = text', '/ui/node_modules/some-package/index.js')).toBeNull();
  expect(transform('a.innerHTML = text', '/ui/src/a.js')).toBeNull();
});

describe('the patterns', () => {
  it.each(['<p>{@html text}</p>', 'a.innerHTML = text', 'a.innerHTML += text', 'a.innerHTML ||= text', 'a?.b.outerHTML=text', "a['innerHTML'] = text", 'Object.assign(a, { innerHTML: text })', 'assign(a, { innerHTML })', '<div bind:innerHTML={text}>', '<div innerHTML={text}>', "a.insertAdjacentHTML('beforeend', text)", 'document.write(text)', 'document.writeln(text)', '<iframe srcdoc={text}>', 'a.srcdoc = text', 'new DOMParser()', 'range.createContextualFragment(text)', 'a.setHTMLUnsafe(text)', "document.execCommand('insertHTML', false, text)", 'new Worker(address)', '/* ours */ a.innerHTML = text', '/**\n * ours\n */ a.innerHTML = text'])('find %s', (code) => {
    expect(Object.keys(sinksIn(code))).toHaveLength(1);
  });
  it.each(['const html = a.innerHTML;', 'f(a.innerHTML, b)', "a.innerHTML === ''", 'a ? a.innerHTML : b', '({ html: a.outerHTML })', 'a.textContent = text', 'file.write(text)', '// a.innerHTML = text', '/**\n * a.innerHTML = text\n */'])('leave %s alone', (code) => {
    expect(sinksIn(code)).toEqual({});
  });
});
