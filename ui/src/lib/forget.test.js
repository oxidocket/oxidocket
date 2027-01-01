// SPDX-License-Identifier: MPL-2.0

// @vitest-environment node
// Whatever outlives the screens could show one person's things to the next who
// signs on in the same tab. So each file with such state either says how to
// forget it (lib/forget.js), or stands here with the reason why it need not.
import { expect, it, vi } from 'vitest';
import { forgetPerson, onForget } from './forget.js';
import { files, read, readCode } from './sources.testing.js';

const NOT_PERSONAL = {
  'boards/density.svelte.js': 'how this device shows boards',
  'components/DocsLink.svelte': 'the same links for everyone',
  'components/markup.js': 'our own drawings',
  'editor/references.svelte.js': 'goes with the text it was read from',
  'editor/rich.js': 'goes with the text it was made from',
  'files/names.js': 'viewers give their names back when they close',
  'files/openDocuments.js': 'viewers give their places back when they close',
  'files/canvases.js': 'belongs to the worker of one document',
  'files/pace.js': 'belongs to the worker of one document',
  'files/pdfDocument.js': 'what this browser can do, and whose turn it is to draw',
  'lib/api.js': 'handlers, and the signed-on user, whom state/session sets',
  'lib/board/columns.js': 'a counter',
  'lib/cellValues.js': 'the names of the months',
  'lib/clock.js': 'the clock of the server',
  'lib/drafts.js': 'whose drafts these are: state/session sets it, which clears those of another',
  'lib/markdown.js': 'a setting of the instance',
  'lib/openapiDoc.js': 'the same document for everyone',
  'lib/pages/tree.js': 'an empty list',
  'lib/parseHtml.js': 'the policy keeps nothing',
  'lib/password.js': 'the same rules for everyone',
  'lib/projects.js': 'warnings for developers',
  'lib/router.js': 'the routes of the app',
  'lib/strayKeys.js': 'a listener that ends by itself',
  'lib/tooltip.js': 'a tooltip goes when its control does',
  'lib/workers.js': 'the addresses of our own files',
  'state/connection.svelte.js': 'whether the server can be reached',
  'state/instance.svelte.js': 'the same for everyone',
  'state/leaveGuard.js': 'screens take back what they register',
  'state/live.svelte.js': 'the state of the connection',
  'state/nav.svelte.js': 'the address, and what the screen there says about itself',
  'state/registry.svelte.js': 'screens take back what they register',
  'state/session.svelte.js': 'who is signed on: this is what decides',
  'state/theme.svelte.js': 'the theme of this device',
  'state/ui.svelte.js': 'what is open in the shell',
  'uploads/checkPlace.js': 'a queue: forgetting the uploads cancels all that is in it',
  'uploads/placeData.js': 'how much was read of a photo, as long as it is there',
};

/** State at the top of a module; a set or list that is written out is a constant. */
// What a `create…()` makes keeps something, too.
const STATE = /^(?:export )?(?:let \w+|const \w+ = (?:\$state\b|new (?:Weak)?(?:Map|Set)\(\)|makeShared\(|create[A-Z]\w*\(|\[\]|\{\}))/m;
function moduleOf(file) {
  const text = read(file);
  if (file.endsWith('.js')) return text;
  return (/<script module>(.*?)<\/script>/s.exec(text)?.[1] ?? '').replace(/^ {2}/gm, '');
}
const stateful = files.filter((f) => STATE.test(moduleOf(f)));

it('every file with shared state forgets it for the next person, or says why not', () => {
  const forgets = (f) => /\bonForget\(/.test(moduleOf(f));
  expect(stateful.filter((f) => !forgets(f) && !NOT_PERSONAL[f])).toEqual([]);
  // The list stays true.
  expect(Object.keys(NOT_PERSONAL).filter((f) => !stateful.includes(f) || forgets(f))).toEqual([]);
});

it('forgets', () => {
  const reset = vi.fn();
  expect(onForget(reset)).toBe(reset);
  forgetPerson();
  expect(reset).toHaveBeenCalledOnce();
});

it('every request goes through the API client, which drops the answers to someone who has left', () => {
  const asks = files.filter((f) => /(?<![\w.#])fetch\(|globalThis\.fetch|XMLHttpRequest\(|EventSource\(|sendBeacon\(/.test(readCode(f)));
  // The stream ends with the screens that follow it.
  expect(asks.sort()).toEqual(['lib/api.js', 'lib/live.js']);
});
