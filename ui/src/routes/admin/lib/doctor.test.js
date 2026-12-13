// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { checkAction, docsUrl } from './doctor.js';

describe('checkAction', () => {
  it('offers the server’s in-app action for checks that need attention', () => {
    expect(checkAction({ status: 'warn', action: { label: 'Review failed jobs', href: '/admin/jobs?status=failed' } })).toEqual({
      label: 'Review failed jobs',
      href: '/admin/jobs?status=failed',
    });
  });
  it('offers nothing for passing checks, missing actions or links that leave the app', () => {
    expect(checkAction({ status: 'ok', action: { label: 'x', href: '/admin' } })).toBeNull();
    expect(checkAction({ status: 'warn', action: null })).toBeNull();
    expect(checkAction({ status: 'warn' })).toBeNull();
    expect(checkAction({ status: 'fail', action: { label: 'Bad', href: 'https://evil.example' } })).toBeNull();
    expect(checkAction({ status: 'fail', action: { label: 'Bad', href: '//evil.example' } })).toBeNull();
  });
});

describe('docsUrl', () => {
  it('links only when the server says where the docs are', () => {
    expect(docsUrl('operations.md#metrics', null)).toBeNull();
    expect(docsUrl('operations.md#metrics', 'https://docs.example/v0.2')).toBe('https://docs.example/v0.2/operations.md#metrics');
    expect(docsUrl('operations.md', 'https://docs.example/')).toBe('https://docs.example/operations.md');
    expect(docsUrl('#metrics', 'http://docs.internal/ops.html')).toBe('http://docs.internal/ops.html#metrics');
    expect(docsUrl('javascript:alert(1)', 'https://docs.example')).toBeNull();
    expect(docsUrl('../x', 'https://docs.example')).toBeNull();
    expect(docsUrl('a.md', 'javascript:alert(1)//')).toBeNull();
  });
});
