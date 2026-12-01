import { afterEach, describe, expect, it, vi } from 'vitest';
import { VISIBILITY, visibilityOf } from './projects.js';

afterEach(() => vi.restoreAllMocks());

describe('visibilityOf', () => {
  it('describes the API visibility values', () => {
    expect(Object.keys(VISIBILITY)).toEqual(['private', 'internal']);
    expect(visibilityOf('private').label).toBe('Members only');
  });

  it('falls back for unknown values and warns once in development', () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    expect(visibilityOf('galactic').label).toBe('galactic');
    visibilityOf('galactic');
    expect(warn).toHaveBeenCalledTimes(1);
    expect(warn.mock.calls[0][0]).toMatch(/galactic/);
  });
});
