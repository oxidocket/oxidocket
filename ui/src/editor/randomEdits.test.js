// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0
import { writeFileSync } from 'node:fs';
import { closeHistory, redo, undo, undoDepth } from '@milkdown/prose/history';
import { afterAll, beforeAll, expect, it } from 'vitest';
import { renderMarkdown } from '../lib/markdown.js';
import { accepted } from './accepted.js';
import { strayed } from './outside.js';
import { edit, generateDocument, random } from './randomEdits.js';
import { seenIn, seenInHtml } from './readingView.js';
import { mountRich } from './rich.js';
import { fakeLayout } from './testing.js';

// Known failures, about 1 in 4,000 to 7,000 edits, where no text is lost:
//   - A table right after a line of text in a list in a list, as in
//     `- 1. x` and `  | a | b |`: the editor shows its rows as lines of text,
//     the reading view as a table. The saved text stays as it was written.
//   - `&amp;` typed at the end of an address, or in one: it is saved as typed,
//     and the reading view shows `&`. The editor shows addresses as they are
//     written, so it cannot tell it from one that was there.
//   - A heading that starts with a line break is saved without it.
//   - A space at the edge of bold or italic text is saved outside of it.
//   - An address pasted into a tag (`<https://x.org/b>`) is a link to readers only.
//   - Two lines inserted into what is left of a tag show as one until saved.
//   - `[r]` typed in an address is a link to the reader if the text has a
//     definition for it.
//   - Delete at the end of a task takes in the next one, which then has
//     the tick of the first.
//   - Two links to the same address side by side become one.
//   - `+@example.com` is a mail address to the reading view only, and so is
//     `ada+@example.com`.
//   - Bullets or numbers for a selection that ends in a quote take in the whole
//     quote, with what else is in it.
//   - Bullets for tasks, and numbers for tasks that have numbers, take the tick
//     off each item that is selected. One undo brings them back. (Numbers for
//     tasks with bullets keep them.)
//   - `![` typed at the end of an address, or another address with `&#58;` in the
//     middle of one: the reading view takes it into the link.
//   - `{sort=…}` in code that shows a sorted table, in a text with one: only the
//     comparison here takes it out (`read`), readers see it.
//   - `<b>` typed inside a mail link: the rest of its text is no longer in the link.
//   - A list pasted into a list can get the marks of the list it lands in.
//   - After an empty item at the end of a list in a list, the reading view puts
//     the next paragraph one level further in.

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
/** What the reading view makes of `markdown`, with the rows of a sorted table where they are in the editor. */
const read = (markdown) => renderMarkdown(markdown.replace(/^( {0,3}:::table)\{.*\}/gm, '$1'), { remoteImages: true, mentions: (name) => ({ username: name }) });

/** A document in full, but for the numbers Milkdown writes on list items as it goes. */
const exact = (doc) => JSON.stringify(doc, (name, value) => (name === 'label' || name === 'listType' ? undefined : value));

/** Undo all that was done since the history had `depth` steps, and do it again: what is wrong with that, or null. */
function undoes(view, before, depth) {
  const after = view.state.doc;
  let steps = 0;
  for (; undoDepth(view.state) > depth; steps++) undo(view.state, view.dispatch);
  if (exact(view.state.doc) !== exact(before)) return `undo gives ${exact(view.state.doc)}`;
  for (; steps; steps--) redo(view.state, view.dispatch);
  return exact(view.state.doc) === exact(after) ? null : `redo gives ${exact(view.state.doc)}`;
}

/** What one edit did wrong, by the rule it breaks: `{ rule, shown, got }`, or null. */
function wrong(rich, run) {
  const { view } = rich;
  let about;
  let depth;
  run((what) => {
    view.dispatch(closeHistory(view.state.tr));
    depth = undoDepth(view.state);
    about = { ...what, state: view.state };
  });
  if (thrown) throw thrown;
  const { doc } = view.state;
  doc.check();
  const written = rich.getMarkdown();
  reader.setMarkdown(written);
  const [shown, saved] = [show(doc), show(reader.view.state.doc)];
  if (shown !== saved) return { rule: 'saves what is shown', written, shown, got: saved };
  // Undo and redo are edits of what came before.
  if (/^Mod-[zy]$/.test(about.what)) return null;
  const stray = strayed(about, doc);
  if (stray) return { rule: 'changes nothing else', written, shown, got: stray };
  const back = undoes(view, about.state.doc, depth);
  if (back) return { rule: 'can be undone', written, shown: exact(about.state.doc), got: back };
  const [seen, html] = [JSON.stringify(seenIn(doc)), JSON.stringify(seenInHtml(read(written)))];
  return seen === html ? null : { rule: 'reads as it is shown', written, shown: seen, got: html };
}

it('writes and reads what is on the screen, and changes and undoes only what was edited', () => {
  const failed = [];
  let edits = 0;
  for (let seed = FROM; seed < FROM + COUNT; seed++) {
    const pick = random(seed);
    const markdown = generateDocument(pick);
    screen.setMarkdown(markdown);
    const clipboard = {};
    const done = [];
    for (let n = 1 + pick(6); n > 0; n--) {
      const before = screen.view.state.doc.toString();
      let found;
      try {
        found = wrong(screen, (ready) => edit(screen, pick, clipboard, done, ready));
      } catch (e) {
        found = { rule: 'does not fail', got: e.stack.split('\n').slice(0, 5).join('\n') };
      }
      thrown = null;
      edits++;
      if (!found) continue;
      failed.push({ seed, markdown, done, before, ...found });
      break;
    }
  }
  if (process.env.EDITS_OUT) writeFileSync(process.env.EDITS_OUT, JSON.stringify({ edits, failed }));
  expect(failed.length ? [failed.length, ...failed.slice(0, 2)] : []).toEqual([]);
}, 3_600_000);
