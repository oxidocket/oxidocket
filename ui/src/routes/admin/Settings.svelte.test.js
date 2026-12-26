// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The switch for unsafe previews says when it has no effect.
import { afterEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn() } }));
vi.mock('../../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));

const { api } = await import('../../lib/api.js');
const { default: Settings } = await import('./Settings.svelte');

const stored = {
  instance_name: 'OxiDocket',
  logo_url: null,
  default_theme: 'dark',
  banner: null,
  signup: null,
  default_project_visibility: 'private',
  personal_spaces_enabled: true,
  session_ttl_hours: null,
  max_token_lifetime_days: null,
  max_attachment_mib: 25,
  max_project_attachments_mib: 5120,
  office_previews_enabled: true,
  unsafe_previews_enabled: true,
  maintenance: { enabled: false, message: null, expected_end_at: null },
  effective: { signup: { enabled: false, mode: 'off', allowed_domains: [], source: 'environment' }, session_ttl_hours: 336, session_ttl_source: 'environment', banner_active: false },
  version: 3,
};
let component;
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
});

it('says that unsafe previews have no effect while office previews are off', async () => {
  api.get.mockResolvedValue({ data: stored, etag: '"3"' });
  component = mount(Settings, { target: document.body, props: { query: {} } });
  const [main, unsafe] = await vi.waitFor(() => {
    const found = [...document.querySelectorAll('.previews input')];
    expect(found).toHaveLength(2);
    return found;
  });
  const described = () => (flushSync(), document.getElementById(unsafe.getAttribute('aria-describedby')).textContent);
  expect(described()).not.toContain('has no effect');
  main.click();
  expect(described()).toContain('On, but has no effect while documents and presentations are off. Excel');
  expect(unsafe.disabled).toBe(true);
  main.click();
  flushSync();
  unsafe.click();
  main.click();
  expect(described()).toContain('Has no effect while documents and presentations are off.');
});
