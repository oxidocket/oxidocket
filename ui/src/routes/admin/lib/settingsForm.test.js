import { describe, expect, it } from 'vitest';
import { conflictRows, describeValue, fieldErrors, hiddenFieldErrors, isoToLocal, localToIso, parseDomains, toForm, toPatch } from './settingsForm.js';

const base = {
  instance_name: 'OxiDocket',
  logo_url: null,
  default_theme: 'dark',
  banner: null,
  signup: null,
  default_project_visibility: 'private',
  session_ttl_hours: null,
  maintenance: { enabled: false, message: null, expected_end_at: null },
  effective: { signup: { enabled: false, mode: 'off', allowed_domains: [], source: 'environment' }, session_ttl_hours: 336, session_ttl_source: 'environment', banner_active: false },
  version: 3,
};

describe('local date-time inputs', () => {
  it('round-trips RFC 3339 through datetime-local values', () => {
    const iso = '2030-01-31T18:05:00.000Z';
    const local = isoToLocal(iso);
    expect(local).toMatch(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/);
    expect(localToIso(local)).toBe(iso);
  });
  it('treats empty and invalid values as no date', () => {
    expect(isoToLocal(null)).toBe('');
    expect(localToIso('')).toBeNull();
    expect(localToIso('nope')).toBeNull();
  });
});

describe('parseDomains', () => {
  it('splits on commas, spaces and new lines', () => {
    expect(parseDomains('acme.com, *.acme.io\n\n example.org ')).toEqual(['acme.com', '*.acme.io', 'example.org']);
  });
});

describe('toPatch', () => {
  it('is empty when nothing changed', () => {
    expect(toPatch(toForm(base), base)).toEqual({});
  });

  it('sends only the changed top-level keys', () => {
    const f = toForm(base);
    f.instance_name = 'Acme Tracker';
    f.default_theme = 'light';
    expect(toPatch(f, base)).toEqual({ instance_name: 'Acme Tracker', default_theme: 'light' });
  });

  it('keeps "follow the environment" as null, never the effective value', () => {
    const f = toForm(base);
    expect(f.signup_source).toBe('environment');
    expect(f.signup.mode).toBe('off');
    f.ttl_source = 'settings';
    f.session_ttl_hours = '24';
    expect(toPatch(f, base)).toEqual({ session_ttl_hours: 24 });
    const back = toForm({ ...base, session_ttl_hours: 24 });
    back.ttl_source = 'environment';
    expect(toPatch(back, { ...base, session_ttl_hours: 24 })).toEqual({ session_ttl_hours: null });
  });

  it('sends the whole nested object when part of it changes', () => {
    const f = toForm(base);
    f.signup_source = 'settings';
    f.signup.mode = 'domains';
    f.signup.domains = 'acme.com\n*.acme.com';
    expect(toPatch(f, base)).toEqual({ signup: { mode: 'domains', allowed_domains: ['acme.com', '*.acme.com'] } });
  });

  it('sends allowed domains only in domains mode, so a hidden list cannot fail validation', () => {
    const f = toForm(base);
    f.signup_source = 'settings';
    f.signup.mode = 'open';
    f.signup.domains = 'not a domain';
    expect(toPatch(f, base)).toEqual({ signup: { mode: 'open', allowed_domains: [] } });
  });

  it('does not resend an untouched banner whose expiry has passed', () => {
    const withBanner = { ...base, banner: { message: 'Hi', severity: 'info', expires_at: '2020-01-01T00:00:00Z' } };
    const f = toForm(withBanner);
    f.instance_name = 'X';
    expect(toPatch(f, withBanner)).toEqual({ instance_name: 'X' });
  });

  it('clears the banner and logo with null', () => {
    const withBanner = { ...base, logo_url: 'https://x/logo.png', banner: { message: 'Hi', severity: 'warning', expires_at: null } };
    const f = toForm(withBanner);
    f.banner_on = false;
    f.logo_url = '  ';
    expect(toPatch(f, withBanner)).toEqual({ banner: null, logo_url: null });
  });

  it('builds the maintenance object with an RFC 3339 end', () => {
    const f = toForm(base);
    f.maintenance.enabled = true;
    f.maintenance.message = 'Upgrading';
    f.maintenance.end = isoToLocal('2031-05-01T10:00:00Z');
    expect(toPatch(f, base)).toEqual({ maintenance: { enabled: true, message: 'Upgrading', expected_end_at: '2031-05-01T10:00:00.000Z' } });
  });
});

describe('fieldErrors', () => {
  it('maps nested API paths onto form fields and collects the rest', () => {
    const { byField, other } = fieldErrors({
      'banner.expires_at': ['must be in the future'],
      instance_name: ['must be 1 to 100 characters'],
      'signup.allowed_domains': ['"x" is not a domain name'],
      banner: ['must be an object'],
      'mystery.key': ['is not a known setting'],
    });
    expect(byField['banner.expires_at']).toEqual(['must be in the future']);
    expect(byField['signup.allowed_domains']).toEqual(['"x" is not a domain name']);
    expect(byField['banner.message']).toEqual(['must be an object']);
    expect(other).toEqual([{ path: 'mystery.key', label: 'mystery.key', messages: ['is not a known setting'] }]);
  });
});

describe('hiddenFieldErrors', () => {
  it('collects errors for fields the form is not showing', () => {
    const f = toForm(base);
    const byField = { 'banner.expires_at': ['must be in the future'], instance_name: ['x'], 'signup.allowed_domains': ['bad'] };
    expect(hiddenFieldErrors(byField, f).map((e) => e.path)).toEqual(['banner.expires_at', 'signup.allowed_domains']);
    f.banner_on = true;
    f.signup_source = 'settings';
    f.signup.mode = 'domains';
    expect(hiddenFieldErrors(byField, f)).toEqual([]);
  });
});

describe('conflictRows', () => {
  it('lists what they changed and what you changed, flagging clashes', () => {
    const theirs = { ...base, instance_name: 'Theirs', default_theme: 'system', version: 4 };
    const mine = toForm(base);
    mine.instance_name = 'Mine';
    mine.default_project_visibility = 'internal';
    const rows = conflictRows(base, theirs, mine);
    const byKey = Object.fromEntries(rows.map((r) => [r.key, r]));
    expect(byKey.instance_name).toMatchObject({ theirs: 'Theirs', mine: 'Mine', clash: true });
    expect(byKey.default_theme).toMatchObject({ theirs: 'System', mine: 'Dark', clash: false, changedBy: 'them' });
    expect(byKey.default_project_visibility).toMatchObject({ changedBy: 'you', clash: false });
    expect(byKey.logo_url).toBeUndefined();
  });
});

describe('describeValue', () => {
  it('turns values into short human text', () => {
    expect(describeValue('signup', null)).toBe('Follow the environment');
    expect(describeValue('signup', { mode: 'domains', allowed_domains: ['a.com', 'b.com'] })).toBe('Allowed domains: a.com, b.com');
    expect(describeValue('banner', null)).toBe('No banner');
    expect(describeValue('maintenance', { enabled: false })).toBe('Off');
    expect(describeValue('session_ttl_hours', 24)).toBe('24 hours');
    expect(describeValue('logo_url', null)).toBe('None');
  });
});
