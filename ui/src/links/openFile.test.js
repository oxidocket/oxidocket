// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest';
vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn() } }));

const { api, ApiError } = await import('../lib/api.js');
const { openLink } = await import('../editor/linkAddress.js');
const { toasts } = await import('../state/toasts.svelte.js');

afterEach(() => vi.restoreAllMocks());

it('a link of the editor to a file that is not there says so, and opens nothing', async () => {
  const open = vi.spyOn(window, 'open').mockReturnValue(null);
  api.get.mockRejectedValue(new ApiError(404, { type: 'not_found', status: 404 }));
  openLink('/api/v1/attachments/0197f0a2-2222-4abc-8def-0123456789ab/content');
  await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toBe('The file is not available'));
  expect(open).not.toHaveBeenCalled();
  openLink('https://example.com/a');
  expect(open).toHaveBeenCalledOnce();
});
