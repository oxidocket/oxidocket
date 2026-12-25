// SPDX-License-Identifier: MPL-2.0

import { afterEach, describe, expect, it, vi } from 'vitest';
import { VISIBILITY, visibilityOf, newProjectBody, defaultVisibility } from './projects.js';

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

  it('says which areas the project has', () => {
    expect(newProjectBody({ name: 'P', key: 'PA', tickets: false, pages: true })).toEqual({ name: 'P', key: 'PA', tickets_enabled: false, pages_enabled: true });
  });
});

describe('defaultVisibility', () => {
  it('starts a new project at the instance setting (unknown values fall back to members only)', () => {
    expect(defaultVisibility({ default_project_visibility: 'internal' })).toBe('internal');
    expect(defaultVisibility({ default_project_visibility: 'private' })).toBe('private');
    expect(defaultVisibility({ default_project_visibility: 'galactic' })).toBe('private');
    expect(defaultVisibility(undefined)).toBe('private');
  });
});
