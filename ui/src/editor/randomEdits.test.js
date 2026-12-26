// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0
import { writeFileSync } from 'node:fs';
import { afterAll, beforeAll, expect, it } from 'vitest';
import { accepted } from './accepted.js';
import { edit, generateDocument, random } from './randomEdits.js';
import { mountRich } from './rich.js';
import { fakeLayout } from './testing.js';

// EDITS=20000 EDITS_FROM=100000 EDITS_OUT=/tmp/failed.json looks further.
const COUNT = Number(process.env.EDITS ?? 300);
const FROM = Number(process.env.EDITS_FROM ?? 0);
let screen;
let reader;
// An event handler that fails does not fail its caller.
let thrown = null;
beforeAll(async () => {
  window.addEventListener('error', (e) => {
    thrown = e.error;
    e.preventDefault();
  });
  fakeLayout();
  const mount = () => mountRich({ root: document.body.appendChild(document.createElement('div')), value: '', attributes: () => ({}), remoteImages: () => false, lookup: () => null, onkey: () => false, onselect: () => {}, onchange: () => {} });
  [screen, reader] = [await mount(), await mount()];
});
afterAll(() => [screen, reader].forEach((rich) => rich.destroy()));

const show = (doc) => JSON.stringify(accepted(doc));

it('writes what is on the screen, whatever was done to it', () => {
  const failed = [];
  let edits = 0;
  for (let seed = FROM; seed < FROM + COUNT; seed++) {
    const pick = random(seed);
    const markdown = generateDocument(pick);
    screen.setMarkdown(markdown);
    const clipboard = {};
    const done = [];
    for (let n = 1 + pick(6); n > 0; n--) {
      const before = screen.view.state.doc;
      let written;
      let error = null;
      try {
        edit(screen, pick, clipboard, done);
        if (thrown) throw thrown;
        screen.view.state.doc.check();
        written = screen.getMarkdown();
      } catch (e) {
        thrown = null;
        error = e.stack.split('\n').slice(0, 5).join('\n');
      }
      edits++;
      if (!error) {
        reader.setMarkdown(written);
        if (show(screen.view.state.doc) === show(reader.view.state.doc)) continue;
      }
      failed.push({ seed, markdown, done, error, before: before.toString(), written, screen: show(screen.view.state.doc), saved: error ? '' : show(reader.view.state.doc) });
      break;
    }
  }
  if (process.env.EDITS_OUT) writeFileSync(process.env.EDITS_OUT, JSON.stringify({ edits, failed }));
  expect(failed.length ? [failed.length, ...failed.slice(0, 2)] : []).toEqual([]);
}, 3_600_000);
