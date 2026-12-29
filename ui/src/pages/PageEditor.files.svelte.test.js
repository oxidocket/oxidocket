// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// A page that someone else moves to another project while it is being edited:
// its files go along on the server, so nothing is uploaded again. The answers
// are those of the server (crates/oxidocket/src/attachments/moves.rs): a file
// that only the page has keeps its id, and the page its version. One that
// something else names, too, is copied: the page names the copy, in a new version.
import { Blob, File } from 'node:buffer';
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { rememberMode } from '../editor/mode.js';
import { fakeLayout } from '../editor/testing.js';
import { api } from '../lib/api.js';
import { contentUrl } from '../lib/attachments.js';
import { setDraftOwner } from '../lib/drafts.js';
import { forgetPerson } from '../lib/forget.js';
import { clearPageDraft, loadPageDraft } from '../lib/pages/drafts.js';
import { pageTree } from '../state/pageTrees.svelte.js';
import { uploadId as id, uploadsByHand } from '../uploads/testUploads.js';
import PageEditor from './PageEditor.svelte';

const page = (more) => ({ id: 'x', short_id: 'x2345678', version: 1, title: 'Install', body: 'Old text', project: { id: 'p1', key: 'OXI' }, space: null, path: '/projects/OXI/pages/install-x2345678', updated_by: null, ...more });
const homeIn = (key) => ({ base: { project: key }, ref: key, name: key, store: pageTree(key), canEdit: true, mayWrite: true, project: key });
const IMG = (n) => `![](${contentUrl(id(n))})`;
const PNG = Uint8Array.from('\x89PNG\r\n\x1a\n', (c) => c.charCodeAt(0));

let app, sent, uploadsSettled;
beforeEach(() => {
  fakeLayout();
  rememberMode('source');
  setDraftOwner('me');
  vi.stubGlobal('Blob', Blob);
  vi.stubGlobal('File', File);
  URL.createObjectURL = () => 'blob:here';
  URL.revokeObjectURL = () => {};
  ({ sent, settled: uploadsSettled } = uploadsByHand());
  vi.spyOn(api, 'get').mockImplementation(async (path) => (path.endsWith('/usage') ? { files: 0, bytes: 0, max_bytes: 1e9, max_file_bytes: 1e8 } : { id: id(900) }));
});
afterEach(async () => {
  await unmount(app);
  forgetPerson();
  clearPageDraft('x2345678');
  document.body.replaceChildren();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});
const settled = async () => {
  for (let i = 0; i < 3; i++) flushSync(), await uploadsSettled(), await new Promise((r) => setTimeout(r, 40));
  flushSync();
};
const area = () => document.querySelector('.editor textarea');
function type(words) {
  area().value += words;
  area().dispatchEvent(new Event('input', { bubbles: true }));
}

const NEW = { project: { id: 'p2', key: 'NEW' }, path: '/projects/NEW/pages/install-x2345678' };
async function pasteFile() {
  const paste = new Event('paste', { bubbles: true, cancelable: true });
  paste.clipboardData = { getData: () => '', types: ['Files'], files: [new File([PNG], 'a.png', { type: 'image/png' })] };
  area().dispatchEvent(paste);
  await settled();
}

it.each([
  ['its file goes along, and the target is loaded already', { atOnce: true, copied: false }],
  ['its file goes along, and the target loads later', { atOnce: false, copied: false }],
  ['its file is copied, and the target is loaded already', { atOnce: true, copied: true }],
  ['its file is copied, and the target loads later', { atOnce: false, copied: true }],
])('uploads nothing when %s', async (_, { atOnce, copied }) => {
  const props = $state({ home: homeIn('OXI'), open: { page: page(), adopt(p) { props.open = { ...props.open, page: p }; } } });
  app = mount(PageEditor, { target: document.body, props });
  await settled();
  await pasteFile();
  sent[0].done();
  await settled();
  // Saved, while someone writes on.
  let saved;
  vi.spyOn(api, 'patch').mockImplementation((_, body) => new Promise((r) => (saved = () => r(page({ version: 2, body: body.body })))));
  document.querySelector('form').requestSubmit();
  await settled();
  type('\n\nwritten since');
  saved();
  await settled();
  const { body } = props.open.page;
  expect(body).toContain(IMG(1));

  const now = copied ? { version: 3, body: body.replace(id(1), id(60)) } : { version: 2, body };
  flushSync(() => {
    props.open = { ...props.open, page: page({ ...now, ...NEW }) };
    if (atOnce) props.home = homeIn('NEW');
  });
  await settled();
  props.home = homeIn('NEW');
  await settled();
  expect(sent).toHaveLength(1);
  const draft = loadPageDraft('x2345678');
  expect(draft.body).toContain(IMG(copied ? 60 : 1));
  if (copied) expect(draft.body).not.toContain(id(1));
  expect(draft.body).toContain('written since');

  // Another file, not saved yet when the page moves on, is not in its text: it is uploaded there.
  await pasteFile();
  sent[1].done();
  await settled();
  flushSync(() => {
    props.open = { ...props.open, page: page({ ...now, project: { id: 'p3', key: 'THIRD' }, path: '/projects/THIRD/pages/install-x2345678' }) };
    props.home = homeIn('THIRD');
  });
  await settled();
  expect(sent.map((s) => s.path.split('/')[2])).toEqual(['OXI', 'NEW', 'THIRD']);
});

it.each([
  ['another project', 'NEW', NEW],
  ['a personal project, which has no key', 's1', { project: { id: 's1', key: null }, space: { name: 'ada' }, path: '/u/ada/install-x2345678' }],
])('uploads nothing when it moved to %s while nobody was editing it here', async (_, ref, there) => {
  const props = $state({ home: homeIn('OXI'), open: { page: page(), adopt(p) { props.open = { ...props.open, page: p }; } } });
  app = mount(PageEditor, { target: document.body, props });
  await settled();
  await pasteFile();
  sent[0].done();
  await settled();
  await unmount(app);
  clearPageDraft('x2345678');
  props.open = { ...props.open, page: page({ version: 2, body: `Old text\n\n${IMG(1)}`, ...there }) };
  props.home = homeIn(ref);
  app = mount(PageEditor, { target: document.body, props });
  await settled();
  expect(area().value).toContain(IMG(1));
  expect(sent).toHaveLength(1);
});
