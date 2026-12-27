// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// A page that someone else moves to another project while it is being edited:
// its files go along on the server, so nothing is uploaded again.
import { Blob, File } from 'node:buffer';
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { rememberMode } from '../editor/mode.js';
import { fakeLayout } from '../editor/testing.js';
import { api } from '../lib/api.js';
import { contentUrl } from '../lib/attachments.js';
import { setDraftOwner } from '../lib/drafts.js';
import { forgetPerson } from '../lib/forget.js';
import { loadPageDraft } from '../lib/pages/drafts.js';
import { pageTree } from '../state/pageTrees.svelte.js';
import { uploadId as id, uploadsByHand } from '../uploads/testUploads.js';
import PageEditor from './PageEditor.svelte';

const page = (more) => ({ id: 'x', short_id: 'x2345678', version: 1, title: 'Install', body: 'Old text', path: '/projects/OXI/pages/install-x2345678', updated_by: null, ...more });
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

it.each([['the target is loaded already', true], ['the target loads later', false]])('keeps its files when %s', async (_, atOnce) => {
  const props = $state({ home: homeIn('OXI'), open: { page: page(), adopt(p) { props.open = { ...props.open, page: p }; } } });
  app = mount(PageEditor, { target: document.body, props });
  await settled();
  const paste = new Event('paste', { bubbles: true, cancelable: true });
  paste.clipboardData = { getData: () => '', types: ['Files'], files: [new File([PNG], 'a.png', { type: 'image/png' })] };
  area().dispatchEvent(paste);
  await settled();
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

  flushSync(() => {
    props.open = { ...props.open, page: page({ version: 3, body: body.replace(id(1), id(60)), path: '/projects/NEW/pages/install-x2345678' }) };
    if (atOnce) props.home = homeIn('NEW');
  });
  props.home = homeIn('NEW');
  await settled();
  expect(sent).toHaveLength(1);
  const draft = loadPageDraft('x2345678');
  expect(draft.body).toContain(IMG(60));
  expect(draft.body).not.toContain(id(1));
  expect(draft.body).toContain('written since');
});
