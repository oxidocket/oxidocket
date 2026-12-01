import { describe, expect, it } from 'vitest';
import { docsUrl, presentCheck } from './doctor.js';

describe('presentCheck', () => {
  it('says what was found, not the goal, when a check is not ok', () => {
    expect(presentCheck({ id: 'jobs_failed', status: 'warn', title: 'No failed jobs' })).toEqual({
      title: 'Jobs failed in the last 24 hours',
      action: { label: 'Review failed jobs', href: '/admin/jobs?status=failed' },
    });
    expect(presentCheck({ id: 'admins', status: 'warn', title: 'More than one administrator' }).title).toBe('Only one administrator');
  });

  it('offers no action for passing checks and per-status actions where they differ', () => {
    expect(presentCheck({ id: 'jobs_failed', status: 'ok', title: 'No failed jobs' }).action).toBeNull();
    expect(presentCheck({ id: 'bootstrap_password', status: 'fail', title: 'x' }).action.href).toBe('/settings/security');
    expect(presentCheck({ id: 'bootstrap_password', status: 'warn', title: 'x' }).action).toBeNull();
  });

  it('falls back to the server title for unknown checks', () => {
    expect(presentCheck({ id: 'brand_new', status: 'warn', title: 'Something new' })).toEqual({ title: 'Something new', action: null });
  });

  it('prefers the server’s per-status wording and action once it sends them', () => {
    expect(presentCheck({ id: 'jobs_failed', status: 'warn', title: '2 jobs failed today', action: { label: 'Open jobs', href: '/admin/jobs' } })).toEqual({
      title: '2 jobs failed today',
      action: { label: 'Open jobs', href: '/admin/jobs' },
    });
    expect(presentCheck({ id: 'jobs_failed', status: 'warn', title: 'X', action: null }).action).toBeNull();
    expect(presentCheck({ id: 'x', status: 'warn', title: 'X', action: { label: 'Bad', href: 'https://evil.example' } }).action).toBeNull();
  });
});

describe('docsUrl', () => {
  it('links only when the server says where the docs are', () => {
    expect(docsUrl('operations.md#metrics', null)).toBeNull();
    expect(docsUrl('operations.md#metrics', 'https://docs.example/v0.2')).toBe('https://docs.example/v0.2/operations.md#metrics');
    expect(docsUrl('operations.md', 'https://docs.example/')).toBe('https://docs.example/operations.md');
    expect(docsUrl('javascript:alert(1)', 'https://docs.example')).toBeNull();
    expect(docsUrl('../x', 'https://docs.example')).toBeNull();
    expect(docsUrl('a.md', 'javascript:alert(1)//')).toBeNull();
  });
});
