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

describe('exporting a personal project', () => {
  it('tells the owner who can read the file, and asks for their own space', async () => {
    start(ExportSpace);
    expect(text()).toContain('whoever does it for you can read everything in it');
    [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Export your personal project').click();
    await vi.waitFor(() => expect(api.get).toHaveBeenCalledWith('/jobs/j1', expect.anything()));
    expect(api.post).toHaveBeenCalledWith('/me/space/export');
  });

  it('leads the keyboard to the download, and back to the start', async () => {
    api.get.mockResolvedValue({ id: 'j1', status: 'succeeded', result: { filename: 'space.tar.zst', bytes: 1, download_url: '/api/v1/exports/j1/download', expires_at: '2030-01-01T00:00:00Z' } });
    start(ExportSpace);
    const label = () => (flushSync(), document.activeElement?.textContent.trim());
    const press = (what) => [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === what).click();
    press('Export your personal project');
    await vi.waitFor(() => expect(label()).toBe('Download'));
    press('Export again');
    await vi.waitFor(() => expect(label()).toBe('Export your personal project'));
  });

  it('tells administrators that a backup needs the same secret key', () => {
    start(Data, { params: {}, query: {} });
    expect(text()).toContain('Only a server with the same OXIDOCKET_SECRET_KEY can bring them back');
  });
});
