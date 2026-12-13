// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';

const fresh = async () => {
  vi.resetModules();
  return import('./instance.svelte.js');
};
afterEach(() => localStorage.clear());

describe('instance name for the tab title', () => {
  it('a cached name is good enough to title the tab at once (no wait for GET /instance)', async () => {
    localStorage.setItem('oxidocket.instanceName', 'Acme Tracker');
    const { instance, titleNameStatus } = await fresh();
    instance.status = 'loading';
    expect(instance.name).toBe('Acme Tracker');
    expect(titleNameStatus()).toBe('ready');
  });
  it('without one, the title waits for the server (no "OxiDocket" flash)', async () => {
    const { instance, titleNameStatus } = await fresh();
    instance.status = 'loading';
    expect(titleNameStatus()).toBe('loading');
    instance.status = 'ready';
    expect(titleNameStatus()).toBe('ready');
  });
});
