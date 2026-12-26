// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// What is imported is what was reviewed.
import { afterEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), post: vi.fn() } }));

const { api, ApiError } = await import('../lib/api.js');
const { default: ImportWizard } = await import('./ImportWizard.svelte');

let component;
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
  sessionStorage.clear();
  vi.clearAllMocks();
});
const text = () => (flushSync(), document.body.textContent.replace(/\s+/g, ' '));
const importButton = () => [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Import');
const plan = (more = {}) => ({ id: 'i1', source: 'oxidocket', scope: 'instance', archive_created_at: '2026-12-01T10:00:00Z', expires_at: '2026-12-02T10:00:00Z', projects: [], users: [], errors: [], warnings: [], counts: {}, privileges: {}, settings_changes: {}, ready: true, fingerprint: 'f1', ...more });

it('says which plan was reviewed, and shows the new one if the settings changed since', async () => {
  api.get.mockResolvedValue(plan());
  component = mount(ImportWizard, { target: document.body, props: { importId: 'i1', jobId: null, go: vi.fn() } });
  await vi.waitFor(() => (flushSync(), expect(importButton()?.disabled).toBe(false)));
  api.post.mockImplementation(async (path) => {
    if (path.endsWith('/plan')) return plan({ fingerprint: 'f2', warnings: [{ code: 'signup_open', message: 'the archived settings open sign-up' }] });
    throw new ApiError(409, { status: 409, detail: 'The settings changed since you looked. Review the import again.' });
  });
  importButton().click();
  await vi.waitFor(() => expect(text()).toContain('The archived settings open sign-up'));
  expect(text()).toContain('The settings changed since you looked. Review the import again.');
  // Above the plan, where the reader is taken: not below it, out of sight.
  expect(text().indexOf('The settings changed')).toBeLessThan(text().indexOf('Ready to import'));
  await vi.waitFor(() => expect(document.activeElement.textContent).toBe('Review the plan'));
  importButton().click();
  await vi.waitFor(() => expect(api.post.mock.calls.filter(([path]) => path === '/imports/i1/apply').map(([, options]) => options)).toEqual([{ fingerprint: 'f1' }, { fingerprint: 'f2' }]));
});
