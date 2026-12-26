// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// What the export screens say about personal spaces, and what they ask for.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(async () => ({ id: 'j1', status: 'queued', progress: 0 })), list: vi.fn(async () => []), post: vi.fn(async () => ({ job_id: 'j1' })) } }));

const { api } = await import('../lib/api.js');
const { default: ExportSpace } = await import('./ExportSpace.svelte');
const { default: Data } = await import('../routes/admin/Data.svelte');

let component;
const start = (screen, props = {}) => {
  component = mount(screen, { target: document.body, props });
  flushSync();
};
const text = () => document.body.textContent.replace(/\s+/g, ' ');
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
  localStorage.clear();
  vi.clearAllMocks();
});

describe('exporting a personal space', () => {
  it('tells the owner who can read the file, and asks for their own space', async () => {
    start(ExportSpace);
    expect(text()).toContain('whoever does it for you can read everything in it');
    [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Export your space').click();
    await vi.waitFor(() => expect(api.get).toHaveBeenCalledWith('/jobs/j1', expect.anything()));
    expect(api.post).toHaveBeenCalledWith('/me/space/export');
  });

  it('tells administrators that a backup needs the same secret key', () => {
    start(Data, { params: {}, query: {} });
    expect(text()).toContain('Only a server with the same OXIDOCKET_SECRET_KEY can bring them back');
  });
});
