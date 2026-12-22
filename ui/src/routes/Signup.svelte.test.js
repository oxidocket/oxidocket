// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../lib/api.js', async (original) => {
  const real = await original();
  return { ...real, api: { get: vi.fn(), post: vi.fn(), put: vi.fn(), patch: vi.fn(), delete: vi.fn() } };
});

const { api, ApiError } = await import('../lib/api.js');
const { default: Signup } = await import('./Signup.svelte');

const text = () => document.body.textContent;
const shows = (what) => vi.waitFor(() => expect(text()).toContain(what));
const submit = () => document.querySelector('form').requestSubmit();
function fill(...values) {
  document.querySelectorAll('input').forEach((input, i) => {
    input.value = values[i];
    input.dispatchEvent(new Event('input', { bubbles: true }));
  });
  flushSync();
}

let component;
beforeEach(async () => {
  const settings = { enabled: true, mode: 'domains', allowed_domains: ['acme.com'], password_min_length: 10 };
  api.get.mockImplementation(async (path) => (path === '/auth/signup' ? settings : { name: 'Acme' }));
  component = mount(Signup, { target: document.body });
  await shows('Username');
});
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
  vi.clearAllMocks();
});

describe('Signup', () => {
  it('checks the email against the allowed domains until it is corrected', async () => {
    fill('ada', '', 'ada@example.org', 'correct horse', 'correct horse');
    submit();
    await shows('Sign-up is limited to addresses at acme.com.');
    expect(api.post).not.toHaveBeenCalled();
    fill('ada', '', 'ada@acme.com', 'correct horse', 'correct horse');
    await vi.waitFor(() => expect(text()).not.toContain('Sign-up is limited'));
  });

  it('sends the account, and closes when the server no longer takes sign-ups', async () => {
    api.post.mockRejectedValue(new ApiError(403, { title: 'Forbidden' }));
    fill(' ada ', '', 'ada@acme.com', 'correct horse', 'correct horse');
    submit();
    await shows('doesn’t take sign-ups');
    expect(api.post).toHaveBeenCalledWith(
      '/auth/signup',
      { username: 'ada', password: 'correct horse', display_name: null, email: 'ada@acme.com' },
      { auth: false },
    );
  });
});
