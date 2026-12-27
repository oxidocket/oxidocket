// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The switch for unsafe previews says when it has no effect.
import { afterEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn() } }));
vi.mock('../../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));

const { api } = await import('../../lib/api.js');
const { navigate, startRouter } = await import('../../state/nav.svelte.js');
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

it('a link to a part of the settings leads there each time, and Back does not', async () => {
  const went = [];
  window.scrollTo = () => {};
  Element.prototype.scrollIntoView = function () { went.push(this.id); };
  const places = async () => (flushSync(), await new Promise((r) => setTimeout(r, 100)), went.splice(0));
  api.get.mockResolvedValue({ data: stored, etag: '"3"' });
  startRouter();
  navigate('/admin/settings#maintenance');
  component = mount(Settings, { target: document.body, props: { query: {} } });
  await vi.waitFor(() => (flushSync(), expect(document.getElementById('maintenance')).not.toBeNull()));
  expect(await places()).toEqual(['maintenance']);
  navigate('/admin/settings#maintenance');
  expect(await places()).toEqual(['maintenance']);
  navigate('/admin/settings#banner');
  expect(await places()).toEqual(['banner']);
  // Nor does Back: it returns to where one was.
  const popped = new Promise((r) => addEventListener('popstate', r, { once: true }));
  history.back();
  await popped;
  expect(location.hash).toBe('#maintenance');
  expect(await places()).toEqual([]);
});
