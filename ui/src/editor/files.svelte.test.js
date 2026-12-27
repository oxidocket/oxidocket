// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

// Files in the editor: from the paste to the text that is saved.
import { Blob, File } from 'node:buffer';
import { EditorView } from '@milkdown/prose/view';
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { api, ApiError } from '../lib/api.js';
import { contentUrl } from '../lib/attachments.js';
import { forgetPerson } from '../lib/forget.js';
import { answerConfirm, confirmState } from '../state/confirm.svelte.js';
import { anythingUnsaved } from '../state/leaveGuard.js';
import { navigate } from '../state/nav.svelte.js';
import { toast } from '../state/toasts.svelte.js';
import { testPhotos } from '../uploads/testPhotos.js';
import { uploadId as id, uploadsByHand } from '../uploads/testUploads.js';
import { watchUploads } from '../uploads/uploads.svelte.js';
import RichEditor from './RichEditor.svelte';
import { rememberMode } from './mode.js';
import { fakeLayout } from './testing.js';

vi.mock('../uploads/photos.js', async (original) => (await import('../uploads/testFiles.js')).countReading(await original()));

const HOME = id(900);
const PNG = Uint8Array.from('\x89PNG\r\n\x1a\n', (c) => c.charCodeAt(0));
const png = (name = 'a.png') => new File([PNG], name, { type: 'image/png' });
const pdf = (name = 'r.pdf') => new File(['%PDF-1.7'], name);

let mounted;
let sent;
let uploadsSettled;
let others;
beforeEach(() => {
  fakeLayout();
  const kept = new Map();
  vi.stubGlobal('localStorage', { getItem: (k) => kept.get(k) ?? null, setItem: (k, v) => kept.set(k, v) });
  Element.prototype.showPopover ??= () => {};
  // What jsdom does not have.
  document.elementFromPoint ??= () => null;
  vi.stubGlobal('Blob', Blob);
  vi.stubGlobal('File', File);
  URL.createObjectURL = () => 'blob:here';
  URL.revokeObjectURL = () => {};
  ({ sent, settled: uploadsSettled } = uploadsByHand());
  others = {};
  vi.spyOn(api, 'delete').mockResolvedValue(null);
  vi.spyOn(api, 'get').mockImplementation(async (path, options) => {
    if (path.endsWith('/usage')) return { files: 0, bytes: 0, max_bytes: 1e9, max_file_bytes: 1e8 };
    if (options?.blob) return new Blob([PNG]);
    if (path.startsWith('/projects/')) return { id: HOME };
    const file = others[path.split('/').pop()];
    if (file) return file;
    throw new ApiError(404, { type: 'not_found' });
  });
});
afterEach(async () => {
  if (mounted) await unmount(mounted);
  mounted = null;
  forgetPerson();
  document.body.replaceChildren();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function show(value, more = {}) {
  let current = $state(value);
  let project = $state('OXI');
  const drafts = [];
  const app = mount(RichEditor, {
    target: document.body,
    props: { label: 'Text', get project() { return project; }, get value() { return current; }, set value(v) { current = v; }, ondraft: (t) => drafts.push(t), ...more },
  });
  mounted = app;
  flushSync();
  return { app, drafts, set: (v) => ((current = v), flushSync()), move: (p) => ((project = p), flushSync()), get value() { return current; } };
}
/** The uploads, then the timers of the editor, which are shorter than this (ms), then what those started. */
const settled = async (ms = 40) => {
  flushSync();
  await uploadsSettled();
  await new Promise((done) => setTimeout(done, ms));
  await uploadsSettled();
  flushSync();
};
const surface = () => document.querySelector('.rich:not([hidden]) .ProseMirror');
const ready = () => vi.waitFor(() => (surface() ? surface() : Promise.reject(new Error('not ready'))), { timeout: 4000 });
const area = () => document.querySelector('textarea');
function send(type, target, data) {
  const e = new Event(type, { bubbles: true, cancelable: true });
  const transfer = { getData: () => '', types: ['Files'], files: [], ...data };
  Object.defineProperty(e, type === 'paste' ? 'clipboardData' : 'dataTransfer', { value: transfer });
  Object.assign(e, { clientX: 5, clientY: 5 });
  target.dispatchEvent(e);
  return e;
}
const button = (name, among = document) => [...among.querySelectorAll('button')].find((b) => (b.getAttribute('aria-label') ?? b.textContent).trim() === name);
const list = () => document.querySelector('.uploads')?.textContent.replace(/\s+/g, ' ').trim() ?? '';
const held = () => document.querySelector('.actions .hold')?.textContent.replace(/\s+/g, ' ').trim() ?? '';
const IMG = (n) => `![](${contentUrl(id(n))})`;

/** Both modes, with text in them. */
async function open(mode, value, more) {
  rememberMode(mode);
  const at = show(value, more);
  if (mode === 'rich') await ready();
  await settled();
  return { at, field: () => (mode === 'rich' ? surface() : area()) };
}

/** Loaded with the first picture. */
beforeAll(() => import('../uploads/place.js'));

describe.each(['rich', 'source'])('%s', (mode) => {
  it('takes pasted files, and saves them only once they are there', async () => {
    const { at, field } = await open(mode, 'Hello');
    expect(send('paste', field(), { files: [png(), pdf('My report.pdf')] }).defaultPrevented).toBe(true);
    // A picture is looked at first.
    await vi.waitFor(() => expect(sent.map((s) => s.file.name)).toEqual(['My report.pdf', 'a.png']));
    sent.reverse();
    at.app.flush();
    expect(at.value.trim()).toBe('Hello');
    expect(at.drafts.join()).not.toContain('/attachments/');
    sent[0].done();
    await settled();
    expect(at.value.trim()).toMatch(mode === 'rich' ? /Hello/ : /^Hello/);
    expect(at.value).toContain(IMG(2));
    expect(at.value).not.toContain('::file');
    sent[1].done();
    await settled();
    expect(at.value).toContain(`::file[My report.pdf]{ref=${id(1)}}`);
    expect(list()).toBe('Only you can open new files until the text is saved.');
  });

  it('puts a chosen file after the text while nobody has been in it', async () => {
    const { at } = await open(mode, '> Words of a page\n\nFrom there');
    const input = document.querySelector('input[type=file]');
    Object.defineProperty(input, 'files', { value: [png()] });
    input.dispatchEvent(new Event('change', { bubbles: true }));
    await settled();
    sent[0].done();
    await settled();
    at.app.flush();
    expect(at.value.trim()).toBe(`> Words of a page\n\nFrom there\n\n${IMG(1)}`);
  });

  it('takes dropped and chosen files', async () => {
    const { field } = await open(mode, 'Hello');
    expect(send('dragover', field()).defaultPrevented).toBe(true);
    flushSync();
    expect(document.querySelector('.drop')).not.toBeNull();
    send('drop', field(), { files: [png()] });
    await settled();
    expect(document.querySelector('.drop')).toBeNull();
    const input = document.querySelector('input[type=file]');
    Object.defineProperty(input, 'files', { value: [pdf()] });
    input.dispatchEvent(new Event('change', { bubbles: true }));
    await settled();
    expect(sent.map((s) => s.file.name).sort()).toEqual(['a.png', 'r.pdf']);
  });

  if (mode === 'rich')
    it.each([true, false])('puts files between the blocks under the pointer, also when they are dropped while it loads (%s)', async (loaded) => {
      rememberMode(mode);
      const at = show('# Heading\n\nText');
      if (loaded) await ready();
      const hit = vi.spyOn(EditorView.prototype, 'posAtCoords').mockReturnValue({ pos: 4, inside: 0 });
      send('drop', loaded ? surface().querySelector('h1') : document.querySelector('[aria-busy]'), { files: [png()] });
      await ready();
      await settled(100);
      hit.mockRestore();
      sent[0].done();
      await settled();
      at.app.flush();
      expect(at.value.trim()).toBe(`# Heading\n\n${IMG(1)}\n\nText`);
    });

  it('begins again with another text, or the same one, without the files on their way', async () => {
    const { at, field } = await open(mode, 'Hello');
    const shown = () => (mode === 'rich' ? field().textContent : field().value);
    for (const other of ['Hello', 'Other']) {
      send('paste', field(), { files: [pdf('late.pdf')] });
      await settled();
      // This one is still being looked at.
      send('paste', field(), { files: [png('later.png')] });
      expect(shown()).toMatch(mode === 'rich' ? /late\.pdf/ : /::file/);
      at.app.startFrom(other);
      await settled(80);
      expect(shown()).toBe(other);
      expect(sent.every((s) => s.signal.aborted)).toBe(true);
      expect(at.app.isWaiting()).toBe(false);
      at.app.flush();
      expect(at.value).toBe(other);
    }
  });

  it('can be canceled, tried again and removed', async () => {
    const { at, field } = await open(mode, 'Hello');
    send('paste', field(), { files: [png()] });
    await settled();
    button('Cancel the upload of a.png').click();
    await settled();
    expect(sent[0].signal.aborted).toBe(true);
    expect(list()).toContain('Not uploaded.');
    button('Try again to upload a.png').click();
    await settled();
    sent[1].refuse(409, { type: 'attachment_quota_exceeded' });
    await settled();
    expect(list()).toContain('There is no space left for files here.');
    button('Remove a.png from the text').click();
    await settled();
    at.app.flush();
    expect(at.value.trim()).toBe('Hello');
    expect(document.querySelector('.uploads')).toBeNull();
  });

  it('does not let a file that failed get lost without a question that names it', async () => {
    const oncancel = vi.fn();
    const { at, field } = await open(mode, 'Hello', { oncancel });
    send('paste', field(), { files: [png('diagram.png')] });
    await settled();
    sent[0].refuse(500, {});
    await settled();
    expect(at.app.isWaiting()).toBe(true);
    expect(at.app.missing()).toEqual(['diagram.png']);
    expect(anythingUnsaved()).toBe(true);
    navigate('/projects');
    await settled();
    expect(confirmState.request.body).toBe('diagram.png is not uploaded and will be gone.');
    answerConfirm(false);
    // A place on this screen is no way out.
    navigate(`${location.pathname}${location.search}#there`);
    await settled();
    expect(confirmState.request).toBeNull();
    button('Remove diagram.png from the text').click();
    await settled();
    expect(anythingUnsaved()).toBe(false);
  });

  it('copies no id that only this tab knows, and takes the file back in the same text', async () => {
    const ids = new Set();
    const stop = watchUploads((u) => ids.add(u.id));
    const { at, field } = await open(mode, 'Hello');
    send('paste', field(), { files: [png('diagram.png'), pdf('plan.pdf')] });
    await settled();
    sent.find((s) => s.file.name === 'diagram.png').refuse(500, {});
    await settled();
    const temporary = [...ids];
    expect(temporary).toHaveLength(2);
    if (mode === 'source') field().setSelectionRange(0, field().value.length);
    else field().dispatchEvent(new KeyboardEvent('keydown', { key: 'a', keyCode: 65, ctrlKey: true, bubbles: true }));
    const data = {};
    const copy = new Event('copy', { bubbles: true, cancelable: true });
    copy.clipboardData = { clearData() {}, setData: (type, text) => (data[type] = text) };
    field().dispatchEvent(copy);
    for (const text of Object.values(data)) for (const id of temporary) expect(text).not.toContain(id);
    expect(data['text/plain']).toContain('Hello');
    if (mode === 'rich') expect(data['text/plain']).toContain('diagram.png');
    send('paste', field(), { files: [], types: Object.keys(data), getData: (type) => data[type] ?? '' });
    await settled();
    expect(at.app.missing().sort()).toEqual(['diagram.png', 'plan.pdf']);
    stop();
  });

  it('waits with saving, says so, and saves by itself', async () => {
    const onsave = vi.fn();
    const { field } = await open(mode, 'Hello', { onsave });
    send('paste', field(), { files: [png()] });
    await settled();
    button('Save').click();
    await settled();
    expect(onsave).not.toHaveBeenCalled();
    expect(held()).toContain('Not saved yet. Waiting for a.png.');
    sent[0].done();
    await settled();
    expect(onsave).toHaveBeenCalledOnce();
    expect(onsave.mock.calls[0][0]).toContain(IMG(1));
  });

  it('asks what to do when a file fails while saving waits', async () => {
    const onsave = vi.fn();
    const { field } = await open(mode, 'Hello', { onsave });
    send('paste', field(), { files: [png()] });
    await settled();
    button('Save').click();
    await settled();
    sent[0].refuse(500, {});
    await settled();
    expect(held()).toContain('Not saved yet. a.png could not be uploaded.');
    // Asked for once more: it says so once more.
    const said = document.querySelector('.hold');
    button('Save').click();
    await settled();
    expect(document.querySelector('.hold')).not.toBe(said);
    // The second half of a double click is no answer.
    button('Save without it').dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 2 }));
    await settled();
    expect(onsave).not.toHaveBeenCalled();
    button('Keep editing').click();
    await settled();
    expect(onsave).not.toHaveBeenCalled();
    button('Save').click();
    await settled();
    button('Save without it').click();
    await settled();
    expect(onsave).toHaveBeenCalledOnce();
    expect(onsave.mock.calls[0][0].trim()).toBe('Hello');
  });

  it('keeps what is written and on its way when a page moves, and never saves an old id again', async () => {
    const { at, field } = await open(mode, `Hello\n\n${IMG(50)}`);
    send('paste', field(), { files: [png()] });
    await settled();
    at.app.insertText('typed just now');
    await settled();
    const typed = field();
    at.app.moveFiles(new Map([[id(50), id(60)]]));
    await settled();
    expect(field()).toBe(typed);
    expect(at.value).toContain('typed just now');
    at.move('NEW');
    await settled();
    // Sent again to the new project.
    expect(sent.map((s) => s.path)).toEqual(['/projects/OXI/attachments', '/projects/NEW/attachments']);
    expect(sent[0].signal.aborted).toBe(true);
    sent[1].done();
    await settled();
    expect(at.value).toContain(IMG(60));
    expect(at.value).toContain(IMG(2));
    expect(at.value).not.toContain(id(50));
    // Moved once more, and the file that was new a moment ago with it.
    at.app.moveFiles(new Map([[id(60), id(61)], [id(2), id(3)]]));
    await settled();
    expect(at.value).toContain(IMG(61));
    expect(at.value).toContain(IMG(3));
    expect(sent).toHaveLength(2);
    at.set('');
    await settled();
    at.app.flush();
    expect(at.value).toBe('');
  });

  it('says when a file belongs to another project, and brings it here', async () => {
    const { at, field } = await open(mode, 'Hello');
    others[id(70)] = { id: id(70), name: 'theirs.png', project_id: id(901) };
    others[id(71)] = { id: id(71), name: 'ours.png', project_id: HOME };
    at.app.focus();
    at.app.insertText(' x');
    at.set(`Hello ${IMG(70)} ${IMG(71)} ${IMG(72)}`);
    await settled();
    // What comes from outside is a saved text or a draft: known.
    expect(list()).toBe('');
    at.set('Hello');
    if (mode === 'rich') {
      send('paste', field(), { types: ['text/plain'], getData: (t) => (t === 'text/plain' ? `${IMG(80)} ${IMG(81)}` : '') });
    } else {
      field().value = `${IMG(80)} ${IMG(81)}`;
      field().dispatchEvent(new Event('input', { bubbles: true }));
    }
    await settled(300);
    expect(list()).toContain('This file was deleted, or it belongs to a place you cannot see.');
  });
});

it('uploads a file of another project here', async () => {
  const { at, field } = await open('source', '');
  others[id(70)] = { id: id(70), name: 'theirs.png', project_id: id(901) };
  field().value = `Hello ${IMG(70)}`;
  field().dispatchEvent(new Event('input', { bubbles: true }));
  await settled(50);
  expect(list()).toContain('theirs.png This file belongs to another project');
  button('Upload it here').click();
  await settled(50);
  expect(sent.map((s) => [s.path, s.file.name])).toEqual([['/projects/OXI/attachments', 'theirs.png']]);
  sent[0].done();
  await settled();
  expect(at.value).toBe(`Hello ${IMG(1)}`);
});

it('does not move what is below it while files arrive, or in the middle of a click', async () => {
  const { field } = await open('source', 'Hello');
  send('paste', field(), { files: [png('a.png'), png('b.png')] });
  await settled();
  const rows = () => (flushSync(), document.querySelectorAll('.uploads li').length);
  expect(document.querySelector('.uploads .note')).not.toBeNull();
  sent[0].done();
  await settled();
  expect(rows()).toBe(2);
  expect(list()).toContain('a.png Uploaded.');
  window.dispatchEvent(new Event('pointerdown'));
  sent[1].done();
  await settled();
  expect(rows()).toBe(2);
  window.dispatchEvent(new Event('pointerup'));
  expect(rows()).toBe(2);
  await settled();
  expect(rows()).toBe(0);
});

it('asks again about the files of a text whose project changed', async () => {
  others[id(70)] = { id: id(70), name: 'stayed.png', project_id: id(901) };
  const { at } = await open('source', `Hello ${IMG(70)}`);
  expect(list()).toBe('');
  at.move('NEW');
  await settled(50);
  expect(list()).toContain('stayed.png This file belongs to another project');
});

it('leaves the text of an office program alone, and takes the pictures in it', async () => {
  const { at, field } = await open('rich', 'x');
  const data = `data:image/png;base64,${btoa(String.fromCharCode(...PNG))}`;
  const html = `<p>Some <b>text</b></p><img src="${data}" alt="Chart"><img src="file:///tmp/x.png"><img src="https://img.example/y.png">`;
  send('paste', field(), { files: [png('all.png')], types: ['Files', 'text/html'], getData: (t) => (t === 'text/html' ? html : '') });
  await settled();
  expect(sent.map((s) => s.file.name)).toEqual(['Chart.png']);
  sent[0].done();
  await settled();
  at.app.flush();
  expect(at.value).toContain('**text**');
  expect(at.value).toContain(`![Chart](${contentUrl(id(1))})`);
  expect(at.value).toContain('https://img.example/y.png');
  expect(at.value).not.toContain('data:');
});

it('takes a picture and a link to a page of ours from the same paste, both as they were written', async () => {
  const { at, field } = await open('rich', 'x');
  const data = `data:image/png;base64,${btoa(String.fromCharCode(...PNG))}`;
  const html = `<p>See <a href="${location.origin}/p/k7m2qx9a">the guide</a></p><img src="${data}" alt="Chart">`;
  send('paste', field(), { types: ['text/html'], getData: (t) => (t === 'text/html' ? html : '') });
  await settled();
  sent[0].done();
  await settled();
  at.app.flush();
  expect(at.value).toContain('[the guide](/p/k7m2qx9a)');
  expect(at.value).toContain(`![Chart](${contentUrl(id(1))})`);
});

it('does not save before a file that was just added is in the text', async () => {
  const onsave = vi.fn();
  const { at, field } = await open('source', 'Hello', { onsave });
  send('paste', field(), { files: [png()] });
  // In the same moment.
  button('Save').click();
  expect(at.app.isWaiting()).toBe(true);
  await settled();
  expect(onsave).not.toHaveBeenCalled();
  sent[0].done();
  await settled();
  expect(onsave.mock.calls[0][0]).toContain(IMG(1));
});

it('says how many pictures of a paste it could not reach', async () => {
  const error = vi.spyOn(toast, 'error').mockReturnValue(undefined);
  const { field } = await open('rich', 'x');
  const pasted = (html) => send('paste', field(), { types: ['text/html'], getData: (t) => (t === 'text/html' ? html : '') });
  pasted('<p>a</p><img src="https://img.example/y.png">');
  expect(error).not.toHaveBeenCalled();
  pasted('<p>a</p><img src="file:///tmp/x.png">');
  expect(error).toHaveBeenLastCalledWith('A picture could not be pasted. Copy it one by one, or add the file.');
  pasted('<p>a</p><img src="file:///tmp/x.png"><img src="file:///tmp/y.png">');
  expect(error).toHaveBeenLastCalledWith('2 pictures could not be pasted. Copy them one by one, or add the file.');
});

it('asks about a photo that cannot be checked, and saves it only with an answer', async () => {
  const onsave = vi.fn();
  const { field } = await open('source', 'Hello', { onsave });
  send('paste', field(), { files: [new File([Uint8Array.from([0xff, 0xd8, 0xff, 0xe1, 0xff, 0xff])], 'odd.jpg')] });
  await settled();
  expect(sent).toEqual([]);
  expect(list()).toContain('It may say where it was taken: that could not be checked or removed.');
  button('Save').click();
  await settled();
  expect(held()).toBe('Not saved yet. odd.jpg may say where it was taken. Upload it as it is Save without it Keep editing');
  button('Upload it as it is').click();
  await settled();
  sent[0].done();
  await settled();
  expect(onsave.mock.calls[0][0]).toContain(IMG(1));
});

it('says that the place was removed, and can keep it', async () => {
  const { at, field } = await open('source', 'Hello');
  send('paste', field(), { files: [new File([testPhotos().jpeg], 'garden.jpg')] });
  await vi.waitFor(() => expect(sent).toHaveLength(1));
  sent[0].done();
  await settled();
  expect(list()).toContain('garden.jpg The place details found in it were removed. Keep the place');
  expect(document.querySelector('[role=status].visually-hidden').textContent).toContain('The place details found in garden.jpg were removed.');
  button('Keep the place in garden.jpg').click();
  await settled();
  expect(at.value).not.toContain('attachments');
  sent[1].done();
  await settled();
  expect(at.value).toContain(IMG(2));
  expect(list()).toContain('Remove the place');
});

it('takes a file out of the Markdown so that it can be undone', async () => {
  const { at, field } = await open('source', 'Hello');
  send('paste', field(), { files: [pdf()] });
  await settled();
  button('Cancel the upload of r.pdf').click();
  await settled();
  document.execCommand = vi.fn((_, __, text) => {
    area().setRangeText(text, area().selectionStart, area().selectionEnd, 'end');
    area().dispatchEvent(new Event('input', { bubbles: true }));
    return true;
  });
  const before = field();
  button('Remove r.pdf from the text').focus();
  button('Remove r.pdf from the text').click();
  await settled();
  expect(document.execCommand).toHaveBeenCalledOnce();
  expect(area()).toBe(before);
  expect(at.value.trim()).toBe('Hello');
  delete document.execCommand;
});

it('goes on after posting with a file that was added since', async () => {
  const { at, field } = await open('source', 'Hello');
  send('paste', field(), { files: [png()] });
  await settled();
  at.app.goOn('');
  await settled();
  expect(at.value).toBe('');
  sent[0].done();
  await settled();
  expect(at.value.trim()).toBe(IMG(1));
});

it('stops its uploads when it goes, and the draft does not name them', async () => {
  const { at, field } = await open('rich', 'Hello');
  send('paste', field(), { files: [png()] });
  await settled();
  expect(anythingUnsaved()).toBe(true);
  const { app } = at;
  const go = app.ready();
  await settled();
  await unmount(app);
  mounted = null;
  expect(await go).toBe(false);
  expect(sent[0].signal.aborted).toBe(true);
  expect(at.value).not.toContain('/attachments/');
  expect(anythingUnsaved()).toBe(false);
});

it('shows nothing of files without a project', async () => {
  rememberMode('source');
  show('Hello', { project: '' });
  expect(button('Add images or files')).toBeUndefined();
  expect(send('paste', area(), { files: [png()] }).defaultPrevented).toBe(false);
});

it('copies the ids that the server gave', async () => {
  const { at, field } = await open('source', '');
  send('paste', field(), { files: [png()] });
  await settled();
  sent[0].done();
  await settled();
  const mine = field().value;
  expect(mine).not.toContain(id(1));
  field().setSelectionRange(0, mine.length);
  const setData = vi.fn();
  const e = new Event('copy', { bubbles: true, cancelable: true });
  e.clipboardData = { setData };
  field().dispatchEvent(e);
  expect(setData).toHaveBeenCalledWith('text/plain', at.value);
});
