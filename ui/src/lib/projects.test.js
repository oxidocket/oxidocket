import { afterEach, describe, expect, it, vi } from 'vitest';
import { VISIBILITY, visibilityOf, newProjectBody } from './projects.js';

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

describe('newProjectBody', () => {
  it('trims, and leaves out optional text that is empty (the API takes absent as none)', () => {
    expect(newProjectBody({ name: ' Payments ', key: 'PAY ', description: '   ', visibility: 'private', color: '#3fb889' })).toEqual({ name: 'Payments', key: 'PAY', visibility: 'private', color: '#3fb889' });
    expect(newProjectBody({ name: 'P', key: 'PA', description: ' Card payments ' }).description).toBe('Card payments');
  });
});
