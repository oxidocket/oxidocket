// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { api } from '../lib/api.js';
import UploadList from './UploadList.svelte';
import { Upload } from './uploads.svelte.js';

let app;
afterEach(() => {
  unmount(app);
  document.body.replaceChildren();
  vi.restoreAllMocks();
});
const button = (name) => [...document.querySelectorAll('button')].find((b) => (b.getAttribute('aria-label') ?? b.textContent) === name);
const row = () => document.querySelector('.uploads li');

/** A list with one photo that has lost its place and is uploaded. */
function show(more = {}, props = {}) {
  vi.spyOn(api, 'get').mockResolvedValue({});
  vi.spyOn(api, 'delete').mockResolvedValue(null);
  vi.spyOn(api, 'upload').mockReturnValue(new Promise(() => {}));
  const upload = new Upload({ id: 'x', project: 'OXI', file: new File(['a'], 'garden.jpg'), kind: 'jpeg' });
  Object.assign(upload, { state: 'done', place: 'removed', ...more });
  app = mount(UploadList, { target: document.body, props: { uploads: [upload], strangers: [], onremove() {}, onbring() {}, ...props } });
  flushSync();
  return upload;
}

describe('the list of files', () => {
  it('keeps the focus in the row when a button gives way, up to the end', () => {
    const upload = show();
    button('Keep the place in garden.jpg').focus();
    document.activeElement.click();
    flushSync();
    // Not on a button: a second press would cancel it.
    expect([button('Keep the place in garden.jpg'), document.activeElement]).toEqual([undefined, row()]);
    Object.assign(upload, { state: 'done' });
    flushSync();
    expect(document.activeElement).toBe(row());
  });
  it('keeps the focus on “Cancel” until the file has arrived', () => {
    const upload = show({ state: 'running' });
    button('Cancel the upload of garden.jpg').focus();
    upload.progress = 0.5;
    flushSync();
    expect(document.activeElement).toBe(button('Cancel the upload of garden.jpg'));
    upload.state = 'done';
    flushSync();
    expect(document.activeElement).toBe(row());
  });
  it('gives the focus to the list when the row is gone', () => {
    const upload = show({ place: 'none', isLarge: true });
    button('Keep garden.jpg as it is').focus();
    upload.keepLarge();
    flushSync();
    expect([row(), document.activeElement]).toEqual([null, document.querySelector('.uploads')]);
  });
  it('takes the focus from nobody', () => {
    const upload = show();
    const field = document.body.appendChild(document.createElement('textarea'));
    button('Keep the place in garden.jpg').focus();
    field.focus();
    upload.state = 'failed';
    upload.problem = { text: 'x' };
    flushSync();
    expect(document.activeElement).toBe(field);
    // Pressed into the page, away from the list.
    button('Try again to upload garden.jpg').focus();
    window.dispatchEvent(new Event('pointerdown'));
    /** @type {HTMLElement} */ (document.activeElement).blur();
    upload.state = 'done';
    flushSync();
    expect(document.activeElement).toBe(document.body);
  });
  it('claims only what was looked for, and says what that is', () => {
    const upload = show();
    expect(row().textContent).toContain('The place details found in it were removed.');
    const more = document.querySelector('.uploads details');
    expect(more.querySelector('summary').textContent).toBe('What is checked in photos');
    expect(more.textContent).toMatch(/GPS.*Not checked: other notes that cameras keep for themselves/s);
    upload.place = 'kept';
    flushSync();
    expect(document.querySelector('.uploads details')).toBeNull();
    Object.assign(upload, { state: 'asking', place: 'unsure' });
    flushSync();
    expect(document.querySelector('.uploads details')).not.toBeNull();
  });
  it('says what a photo waits for', () => {
    const upload = show({ state: 'waiting', place: null, isChecking: true });
    expect(row().textContent).toContain('Checking for a place…');
    upload.isChecking = false;
    flushSync();
    expect(row().textContent).not.toContain('Checking');
  });
  it('says that the Content Credentials went with the place', () => {
    const upload = show({ unsigned: true });
    expect(row().textContent).toContain('and its Content Credentials with them');
    expect(document.querySelector('[role=status]').textContent).toContain('The Content Credentials of garden.jpg were removed, too.');
    upload.unsigned = false;
    flushSync();
    expect(row().textContent + document.querySelector('[role=status]').textContent).not.toContain('Credentials');
    Object.assign(upload, { place: 'kept', unsigned: true });
    flushSync();
    expect(document.body.textContent).not.toContain('Credentials');
  });
});
