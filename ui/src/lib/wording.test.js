// SPDX-License-Identifier: MPL-2.0

// @vitest-environment node
// People read "issue" everywhere. "Ticket" is a name in the code and the API,
// the icon, and a word the command palette finds.
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { expect, it } from 'vitest';
import { files, readCode } from './sources.testing.js';

const WORD = /\btickets?\b/i;
/** Texts between quotes that are more than a name, and those between tags. What `keywords` lists is found, not read. */
function texts(code) {
  const rest = code.replace(/\bkeywords: *'[^']*'/g, '').replace(/<!--[\s\S]*?-->/g, '');
  const quoted = [...rest.matchAll(/'(?:[^'\\\n]|\\.)*'|"(?:[^"\\\n]|\\.)*"|`(?:[^`\\]|\\.)*`/g)].map(([t]) => t.slice(1, -1).replace(/\$?\{[^{}]*\}/g, '…'));
  const markup = [...rest.replace(/<(script|style)[\s\S]*?<\/\1>/g, '').matchAll(/[>}]([^<>{}=;()'"`]+)(?=[<{])/g)].map(([, t]) => t);
  return [...quoted.filter((t) => /\s|^[A-Z]/.test(t) && !/^\s*[:.#]/.test(t)), ...markup].map((t) => t.trim());
}
const found = (code) => texts(code).filter((t) => WORD.test(t));

it('no visible text says "ticket"', () => {
  expect(files.length).toBeGreaterThan(100);
  expect(files.flatMap((f) => found(f.endsWith('commands.js') || f === 'lib/palette.js' ? readCode(f).replace(/'details name [^']*'|\['issue', 'ticket'[^\]]*\]/g, '') : readCode(f)).map((t) => `${f}: ${t}`))).toEqual([]);
});
/** SSO has tickets of its own. */
it('the documentation says "ticket" only in names', () => {
  const root = join(import.meta.dirname, '../../..');
  const docs = ['README.md', ...readdirSync(join(root, 'docs')).filter((f) => f.endsWith('.md') && f !== 'sso.md').map((f) => `docs/${f}`)];
  expect(docs.length).toBeGreaterThan(5);
  expect(docs.flatMap((f) => readFileSync(join(root, f), 'utf8').split('\n').filter((l) => WORD.test(l.replace(/`[^`]*`/g, ''))).map((l) => `${f}: ${l}`))).toEqual([]);
});
it('would find it', () => {
  expect(found("<h2 id=\"a\">Tickets and pages</h2><p>{x}Turn on tickets first{y}</p>")).toEqual(['Tickets and pages', 'Turn on tickets first']);
  expect(found("const a = { title: 'Tickets' }; say(`Tickets are off in ${name}.`)")).toEqual(['Tickets', 'Tickets are off in ….']);
  expect(found("const tickets = kind === 'ticket' && { icon: 'ticket', keywords: 'new ticket' };")).toEqual([]);
});
