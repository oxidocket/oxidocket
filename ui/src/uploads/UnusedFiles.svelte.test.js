// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { api, ApiError } from '../lib/api.js';
import { answerConfirm, confirmState } from '../state/confirm.svelte.js';
import { session } from '../state/session.svelte.js';
import UnusedFiles from './UnusedFiles.svelte';

const file = (id, by, size_bytes = 2048) => ({ id, size_bytes, uploaded_by: { id: by, username: by, display_name: by }, created_at: new Date().toISOString() });
let app;
let files;
const settled = async () => {
  await new Promise((done) => setTimeout(done, 5));
  flushSync();
};
beforeEach(() => {
  session.user = { id: 'ada', username: 'ada' };
  files = [file('1', 'ada'), file('2', 'grace')];
  vi.spyOn(api, 'list').mockImplementation(async () => files);
  vi.spyOn(api, 'get').mockImplementation(async (path) => ({ id: path.split('/').pop(), name: 'Plan.pdf', inline: false }));
  vi.spyOn(api, 'delete').mockResolvedValue(null);
});
afterEach(async () => {
  await unmount(app);
  document.body.replaceChildren();
  vi.restoreAllMocks();
});
async function show(props) {
  app = mount(UnusedFiles, { target: document.body, props: { project: 'OXI', ...props } });
  await settled();
}
const names = () => [...document.querySelectorAll('li .what > :first-child')].map((el) => el.textContent);
const press = (name) => [...document.querySelectorAll('button')].find((b) => b.getAttribute('aria-label') === name).click();

it('names your files, and says of others only whose they are', async () => {
  await show({});
  expect(names()).toEqual(['Plan.pdf', 'A file of grace']);
  expect(api.get.mock.calls).toEqual([['/attachments/1']]);
});
it('shows only yours in your settings', async () => {
  const onloaded = vi.fn();
  await show({ own: true, title: 'Oxi', onloaded });
  expect(names()).toEqual(['Plan.pdf']);
  expect(onloaded).toHaveBeenCalledWith(1);
});
it('deletes one after asking, unless a text uses it by now', async () => {
  await show({ empty: 'None.' });
  press('Delete Plan.pdf');
  await settled();
  expect(confirmState.request.body).toBe('Plan.pdf will be gone for good.');
  answerConfirm(false);
  await settled();
  expect(api.delete).not.toHaveBeenCalled();
  press('Delete Plan.pdf');
  answerConfirm(true);
  await settled();
  expect(api.delete).toHaveBeenCalledWith('/attachments/1?unused_only=true');
  expect(names()).toEqual(['A file of grace']);
  api.delete.mockRejectedValue(new ApiError(409, { type: 'attachment_in_use' }));
  press('Delete A file of grace');
  answerConfirm(true);
  await settled();
  expect(document.body.textContent).toContain('None.');
});
it('says when the list cannot be read', async () => {
  api.list.mockRejectedValue(new ApiError(500, { detail: 'No luck.' }));
  await show({});
  expect(document.querySelector('[role=alert]').textContent).toContain('No luck.');
});
