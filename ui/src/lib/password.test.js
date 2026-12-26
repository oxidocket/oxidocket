// SPDX-License-Identifier: MPL-2.0

import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('./api.js', () => ({ api: { get: vi.fn() } }));
const { api } = await import('./api.js');
const { DEFAULT_MIN_LENGTH, newPasswordErrors, passwordPolicy, resetPasswordPolicy, strengthOf, STRENGTH_LABELS } = await import('./password.js');

describe('strengthOf', () => {
  it('is 0 for nothing and grows with length and variety', () => {
    expect(strengthOf('', 10)).toBe(0);
    expect(strengthOf('short', 10)).toBe(0);
    expect(strengthOf('eightchr', 10)).toBe(1);
    expect(strengthOf('tencharsxx', 10)).toBe(2);
    expect(strengthOf('Ten chars 1', 10)).toBe(3);
    expect(strengthOf('a long passphrase with Words 9', 10)).toBe(4);
  });
  it('follows the minimum it is given', () => {
    expect(strengthOf('twelve chars', 12)).toBe(2);
    expect(strengthOf('eleven char', 12)).toBe(1);
  });
  it('labels every level', () => {
    expect(STRENGTH_LABELS).toHaveLength(5);
  });
});

describe('counting characters like the server', () => {
  // Five emoji are 10 UTF-16 units but 5 characters: too short for 10.
  const emoji = '🔒🔑🗝️🔐🛡';
  it('counts code points, not UTF-16 units', () => {
    expect(newPasswordErrors('🔒🔑🔐🛡🚀', '🔒🔑🔐🛡🚀', 10)).toEqual({ new_password: ['Use at least 10 characters.'] });
    expect(newPasswordErrors('🔒🔑🔐🛡🚀🔒🔑🔐🛡🚀', '🔒🔑🔐🛡🚀🔒🔑🔐🛡🚀', 10)).toEqual({});
    expect(strengthOf('🔒🔑🔐🛡🚀', 10)).toBe(0);
    expect(strengthOf(emoji.repeat(2), 10)).toBeGreaterThanOrEqual(2);
  });
});

describe('newPasswordErrors', () => {
  it('checks length and the confirmation', () => {
    expect(newPasswordErrors('short', 'short', 10)).toEqual({ new_password: ['Use at least 10 characters.'] });
    expect(newPasswordErrors('long enough!', 'different!!', 10)).toEqual({ confirm: ['The passwords don’t match.'] });
    expect(newPasswordErrors('long enough!', 'long enough!', 10)).toEqual({});
  });
});

describe('passwordPolicy', () => {
  beforeEach(() => {
    resetPasswordPolicy();
    api.get.mockReset();
  });
  it("reads the server's minimum once", async () => {
    api.get.mockResolvedValue({ enabled: false, password_min_length: 14 });
    expect(await passwordPolicy()).toEqual({ minLength: 14 });
    expect(await passwordPolicy()).toEqual({ minLength: 14 });
    expect(api.get).toHaveBeenCalledTimes(1);
    expect(api.get).toHaveBeenCalledWith('/auth/signup', { auth: false, anyone: true });
  });
  it('falls back to the default when the server does not say', async () => {
    api.get.mockRejectedValue(new Error('offline'));
    expect(await passwordPolicy()).toEqual({ minLength: DEFAULT_MIN_LENGTH });
    api.get.mockResolvedValue({ enabled: true });
    resetPasswordPolicy();
    expect(await passwordPolicy()).toEqual({ minLength: DEFAULT_MIN_LENGTH });
  });
});
