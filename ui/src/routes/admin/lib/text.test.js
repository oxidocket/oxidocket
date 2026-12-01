import { describe, expect, it } from 'vitest';
import { codeSegments, docsUrl, formatBytes, formatDuration, groupByDay, plural } from './text.js';
import { adminCrumbs, adminSection } from '../sections.js';

describe('codeSegments', () => {
  it('splits backtick code spans out of hints', () => {
    expect(codeSegments('Set `OXIDOCKET_SECRET_KEY` now.')).toEqual([
      { code: false, text: 'Set ' },
      { code: true, text: 'OXIDOCKET_SECRET_KEY' },
      { code: false, text: ' now.' },
    ]);
    expect(codeSegments('no code')).toEqual([{ code: false, text: 'no code' }]);
  });
});

describe('docsUrl', () => {
  it('links relative docs paths and refuses anything else', () => {
    expect(docsUrl('operations.md#metrics')).toBe('https://github.com/oxidocket/oxidocket/blob/main/docs/operations.md#metrics');
    expect(docsUrl('javascript:alert(1)')).toBeNull();
    expect(docsUrl('https://evil.example/x')).toBeNull();
    expect(docsUrl('../secrets')).toBeNull();
  });
});

describe('formatting', () => {
  it('formats bytes, durations and plurals', () => {
    expect(formatBytes(9208335)).toBe('8.8 MB');
    expect(formatBytes(512)).toBe('512 bytes');
    expect(formatDuration(46)).toBe('46 seconds');
    expect(formatDuration(93784)).toBe('1 day 2 hours');
    expect(formatDuration(3600)).toBe('1 hour');
    expect(plural(1, 'user')).toBe('1 user');
    expect(plural(1200, 'user')).toMatch(/^1.?200 users$/);
  });
});

describe('groupByDay', () => {
  it('labels today and yesterday and keeps order', () => {
    const now = new Date(2026, 10, 30, 15, 0);
    const items = [
      { at: new Date(2026, 10, 30, 9).toISOString() },
      { at: new Date(2026, 10, 30, 1).toISOString() },
      { at: new Date(2026, 10, 29, 23).toISOString() },
      { at: new Date(2025, 0, 2, 12).toISOString() },
    ];
    const groups = groupByDay(items, (x) => x.at, now);
    expect(groups.map((g) => g.label.split(',')[0])).toEqual(['Today', 'Yesterday', groups[2].label.split(',')[0]]);
    expect(groups[0].items).toHaveLength(2);
    expect(groups[2].label).toMatch(/2025/);
  });
});

describe('admin sections and crumbs', () => {
  it('defaults to the overview and names sections in breadcrumbs', () => {
    expect(adminSection(undefined).id).toBe('overview');
    expect(adminCrumbs({})).toEqual([{ label: 'Administration' }]);
    expect(adminCrumbs({ section: 'audit' })).toEqual([{ label: 'Administration', href: '/admin' }, { label: 'Audit log' }]);
  });
});
