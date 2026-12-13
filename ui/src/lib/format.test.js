// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { describeAgent, formatCount, formatPoints, hueFor, initials, isSafeUrl, relativeTime, safeColor } from './format.js';

describe('numbers', () => {
  it('groups counts and trims points to one decimal', () => {
    expect(formatCount(20345)).toBe('20,345');
    expect(formatCount(0)).toBe('0');
    expect(formatPoints(12)).toBe('12');
    expect(formatPoints(12.25)).toBe('12.3');
    expect(formatPoints(null)).toBe('0');
  });
});

describe('isSafeUrl', () => {
  it('accepts https and same-origin paths', () => {
    expect(isSafeUrl('https://example.com/a.png')).toBe(true);
    expect(isSafeUrl('/avatars/1.png')).toBe(true);
  });
  it.each(['http://example.com', 'javascript:alert(1)', 'data:image/png;base64,AA', '//evil.test/x', '/\\evil.test', 'avatar.png', '', null])(
    'rejects %s by default',
    (u) => expect(isSafeUrl(u)).toBe(false),
  );
  it('can allow plain http (e.g. a local SSO provider)', () => {
    expect(isSafeUrl('http://localhost:8080/sso', { allowHttp: true })).toBe(true);
    expect(isSafeUrl('javascript:alert(1)', { allowHttp: true })).toBe(false);
  });
});

describe('safeColor', () => {
  it('accepts hex colours and rejects anything else', () => {
    expect(safeColor('#12abEF', 'k')).toBe('#12abEF');
    expect(safeColor('red;background:url(x)', 'k')).toMatch(/^hsl\(\d+ 45% 52%\)$/);
    expect(safeColor(null, 'k')).toMatch(/^hsl/);
  });
});

describe('initials', () => {
  it('uses first and last word', () => {
    expect(initials('Ada Lovelace')).toBe('AL');
    expect(initials('grace.hopper')).toBe('GH');
    expect(initials('Linus')).toBe('L');
    expect(initials('  ')).toBe('?');
    expect(initials('émile zola')).toBe('ÉZ');
  });
  it('uses letters only, never markup or punctuation', () => {
    expect(initials('<b>bold</b>')).toBe('BB');
    expect(initials('"quotes" & co')).toBe('QC');
    expect(initials('42 🚀')).toBe('?');
  });
});

describe('hueFor', () => {
  it('is stable and in range', () => {
    expect(hueFor('abc')).toBe(hueFor('abc'));
    expect(hueFor('abc')).toBeGreaterThanOrEqual(0);
    expect(hueFor('abc')).toBeLessThan(360);
  });
});

describe('relativeTime', () => {
  const now = Date.parse('2026-06-10T12:00:00Z');
  it('describes past and future times', () => {
    expect(relativeTime('2026-06-10T11:59:50Z', now)).toBe('just now');
    expect(relativeTime('2026-06-10T11:00:00Z', now)).toMatch(/hour/);
    expect(relativeTime('2026-06-13T12:00:00Z', now)).toMatch(/in 3 days/);
    expect(relativeTime(null, now)).toBe('');
    expect(relativeTime('garbage', now)).toBe('');
  });
});

describe('describeAgent', () => {
  it('recognises common agents', () => {
    expect(describeAgent('Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15')).toEqual({ browser: 'Safari', os: 'macOS', mobile: false });
    expect(describeAgent('curl/8.4.0').browser).toBe('API client');
  });
});
