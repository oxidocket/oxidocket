// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import {
  chooseMaximum,
  conflictRows,
  describeValue,
  fieldErrors,
  hiddenFieldErrors,
  currentErrors,
  localErrors,
  isoToLocal,
  localToIso,
  maintenanceChange,
  maximumMoved,
  mergePatch,
  mustDecide,
  parseDomains,
  rebaseForm,
  requestBody,
  toForm,
  toPatch,
} from './settingsForm.js';

const base = {
  instance_name: 'OxiDocket',
  logo_url: null,
  default_theme: 'dark',
  banner: null,
  signup: null,
  default_project_visibility: 'private',
  personal_spaces_enabled: true,
  public_access_enabled: false,
  session_ttl_hours: null,
  max_token_lifetime_days: null,
  max_attachment_mib: 25,
  max_project_attachments_mib: 5120,
  office_previews_enabled: true,
  unsafe_previews_enabled: false,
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

  it('allows access without signing on', () => {
    const f = toForm(base);
    f.public_access_enabled = true;
    expect(toPatch(f, base)).toEqual({ public_access_enabled: true });
  });
  it('switches personal projects on and off', () => {
    const f = toForm(base);
    f.personal_spaces_enabled = false;
    expect(toPatch(f, base)).toEqual({ personal_spaces_enabled: false });
    expect([true, false].map((v) => describeValue('personal_spaces_enabled', v))).toEqual(['On', 'Off']);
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

describe('the attachment limits', () => {
  it('sends numbers, and what is not one as typed so the server says why', () => {
    const f = toForm(base);
    f.max_attachment_mib = ' 50 ';
    expect(toPatch(f, base)).toEqual({ max_attachment_mib: 50 });
    f.max_attachment_mib = '';
    f.max_project_attachments_mib = '1.5';
    expect(toPatch(f, base)).toEqual({ max_attachment_mib: '', max_project_attachments_mib: '1.5' });
  });

  it('refuses a file larger than the space per project, on the field that changed', () => {
    const f = toForm(base);
    expect(localErrors(f, base)).toEqual({});
    f.max_project_attachments_mib = 24;
    expect(localErrors(f, base)).toEqual({ max_project_attachments_mib: ['must be at least the size of the largest file (25)'] });
    f.max_attachment_mib = 26;
    expect(localErrors(f, base)).toEqual({ max_attachment_mib: ['must not be more than the space per project (24)'] });
    f.max_attachment_mib = 24;
    expect(localErrors(f, base)).toEqual({});
  });

  it('switches previews on and off', () => {
    const f = toForm(base);
    f.office_previews_enabled = false;
    f.unsafe_previews_enabled = true;
    expect(toPatch(f, base)).toEqual({ office_previews_enabled: false, unsafe_previews_enabled: true });
    expect([true, false].map((on) => describeValue('unsafe_previews_enabled', on))).toEqual(['On', 'Off']);
  });

  it('shows errors on their field until it changes, and says the unit', () => {
    const f = toForm(base);
    const { byField, other } = fieldErrors({ max_attachment_mib: ['must be between 1 and 1024'] });
    expect(other).toEqual([]);
    expect(currentErrors(byField, f, f)).toEqual(byField);
    expect(currentErrors(byField, f, { ...f, max_attachment_mib: '3' })).toEqual({});
    expect(describeValue('max_project_attachments_mib', 5120)).toBe('5120 MiB');
  });
});

describe('the maximum token lifetime', () => {
  const with90 = { ...base, max_token_lifetime_days: 90 };
  /** The form over `b` with another maximum and a decision. */
  const edited = (b, max, tokens) => {
    const f = toForm(b);
    chooseMaximum(f, max);
    Object.assign(f.existing_tokens, tokens);
    return f;
  };

  it('asks for a decision only when it gets shorter', () => {
    const ask = (b, max) => mustDecide(edited(b, max), b);
    expect([ask(base, 'none'), ask(base, '365'), ask(with90, '30')]).toEqual([false, true, true]);
    expect([ask(with90, '90'), ask(with90, '365'), ask(with90, 'none')]).toEqual([false, false, false]);
  });

  it('has nothing preselected, and refuses to save without a decision', () => {
    const f = edited(base, '90');
    expect(f.existing_tokens.action).toBe('');
    expect(localErrors(f, base)).toEqual({ 'existing_tokens.action': ['Choose what happens to existing tokens.'] });
    for (const days of ['', '0', '366', '1.5', 'x']) {
      expect(localErrors(edited(base, '90', { action: 'grace', days }), base)).toEqual({ 'existing_tokens.days': ['must be between 1 and 365'] });
    }
    expect(localErrors(edited(base, '90', { action: 'grace', days: '365' }), base)).toEqual({});
    expect(localErrors(edited(with90, 'none'), with90)).toEqual({});
  });

  it('sends the decision with the change, but does not count it as a change', () => {
    const f = edited(base, '90', { action: 'grace', days: '14' });
    expect(toPatch(f, base)).toEqual({ max_token_lifetime_days: 90 });
    expect(requestBody(f, base)).toEqual({ max_token_lifetime_days: 90, existing_tokens: { action: 'grace', days: 14 } });
    expect(requestBody(edited(base, '90', { action: 'expire_now' }), base).existing_tokens).toEqual({ action: 'expire_now' });
    expect(requestBody(edited(with90, '365', { action: 'expire_now' }), with90)).toEqual({ max_token_lifetime_days: 365 });
  });

  it('undoing the change leaves nothing to save, and choosing it again asks again', () => {
    const f = edited(base, '90', { action: 'expire_now' });
    chooseMaximum(f, 'none');
    expect(requestBody(f, base)).toEqual({});
    chooseMaximum(f, '90');
    expect(f.existing_tokens.action).toBe('');
  });

  it('after a save, does not repeat the decision', () => {
    const f = toForm(with90);
    f.instance_name = 'Acme';
    expect(requestBody(f, with90)).toEqual({ instance_name: 'Acme' });
  });

  it('an error goes away once the maximum or the decision changes', () => {
    const f = edited(base, '90');
    const errors = fieldErrors(localErrors(f, base)).byField;
    expect(hiddenFieldErrors(errors, f, base)).toEqual([]);
    expect(currentErrors(errors, structuredClone(f), f)).toEqual(errors);
    expect(currentErrors(errors, structuredClone(f), edited(base, '90', { action: 'keep' }))).toEqual({});
    expect(currentErrors(errors, structuredClone(f), edited(base, '30'))).toEqual({});
    expect(fieldErrors({ existing_tokens: ['x'] }).byField).toEqual({ 'existing_tokens.action': ['x'] });
  });

  it('keeps the decision when other settings change underneath, drops it when the maximum does', () => {
    const f = edited(base, '30', { action: 'grace', days: '7' });
    const named = { ...base, instance_name: 'Theirs' };
    expect(maximumMoved(base, named, f)).toBe(false);
    expect(requestBody(rebaseForm(f, base, named), named)).toEqual(requestBody(f, base));

    expect(maximumMoved(base, with90, f)).toBe(true);
    const moved = rebaseForm(f, base, with90);
    expect(moved.max_token_lifetime).toBe('30');
    expect(localErrors(moved, with90)).toHaveProperty(['existing_tokens.action']);
  });

  it('saves the decision on top of theirs, and none for a maximum only they changed', () => {
    const f = edited(base, '30', { action: 'expire_now' });
    expect(requestBody(f, base, { ...base, instance_name: 'Theirs' })).toEqual({ max_token_lifetime_days: 30, existing_tokens: { action: 'expire_now' } });
    const other = toForm(with90);
    other.instance_name = 'Mine';
    expect(requestBody(other, with90, base)).toEqual({ instance_name: 'Mine' });
  });

  it('notices a decision that became necessary or pointless meanwhile', () => {
    const looser = edited(with90, '365');
    expect(mustDecide(looser, with90)).toBe(false);
    expect(maximumMoved(with90, base, looser)).toBe(true);
    expect(mustDecide(rebaseForm(looser, with90, base), base)).toBe(true);

    const same = edited(base, '90', { action: 'expire_now' });
    expect(requestBody(rebaseForm(same, base, with90), with90)).toEqual({});

    const other = toForm(base);
    other.instance_name = 'Mine';
    expect(maximumMoved(base, with90, other)).toBe(false);
  });

  it('is no difference to review when both chose the same', () => {
    expect(conflictRows(base, with90, edited(base, '90', { action: 'keep' }))).toEqual([]);
    const mine = edited(base, '90', { action: 'keep' });
    mine.instance_name = 'Mine';
    expect(conflictRows(base, with90, mine).map((r) => r.key)).toEqual(['instance_name']);
  });

  it('is described in words', () => {
    expect([null, 30, 365].map((v) => describeValue('max_token_lifetime_days', v))).toEqual(['No maximum', '30 days', '1 year']);
    expect(conflictRows(base, with90, edited(base, '30'))).toMatchObject([{ label: 'Maximum API token lifetime', theirs: '90 days', mine: '30 days', clash: true }]);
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

  it('collapses one-per-entry domain messages into a single sentence', () => {
    const tail = '(use acme.com or *.acme.com; IP addresses are not allowed)';
    const { byField } = fieldErrors({
      'signup.allowed_domains': [`"10.0.0.1" is not a domain name ${tail}`, `"bad domain" is not a domain name ${tail}`, 'must list at most 100 domains'],
    });
    expect(byField['signup.allowed_domains']).toEqual([`"10.0.0.1" and "bad domain" are not domain names ${tail}`, 'must list at most 100 domains']);
    const one = fieldErrors({ 'signup.allowed_domains': [`"x" is not a domain name ${tail}`] }).byField['signup.allowed_domains'];
    expect(one).toEqual([`"x" is not a domain name ${tail}`]);
  });

  it('shows each message once, even when a bare key and its field say the same', () => {
    const { byField } = fieldErrors({ signup: ['must list at least one domain'], 'signup.mode': ['must list at least one domain'], 'signup.allowed_domains': ['bad', 'bad'] });
    expect(byField['signup.mode']).toEqual(['must list at least one domain']);
    expect(byField['signup.allowed_domains']).toEqual(['bad']);
  });
});

describe('hiddenFieldErrors', () => {
  it('collects errors for fields the form is not showing', () => {
    const f = toForm(base);
    const byField = { 'banner.expires_at': ['must be in the future'], instance_name: ['x'], 'signup.allowed_domains': ['bad'] };
    expect(hiddenFieldErrors(byField, f, base).map((e) => e.path)).toEqual(['banner.expires_at', 'signup.allowed_domains']);
    f.banner_on = true;
    f.signup_source = 'settings';
    f.signup.mode = 'domains';
    expect(hiddenFieldErrors(byField, f, base)).toEqual([]);
  });
});

describe('localErrors', () => {
  const form = () => {
    const f = toForm(base);
    f.banner_on = true;
    f.banner.message = 'Upgrade tonight';
    return f;
  };
  it('checks the banner message as the server does (length, control characters)', () => {
    expect(localErrors(form(), base)).toEqual({});
    const empty = form();
    empty.banner.message = '   ';
    expect(localErrors(empty, base)).toEqual({ 'banner.message': ['must be 1 to 4000 characters'] });
    const long = form();
    long.banner.message = '😀'.repeat(4001);
    expect(localErrors(long, base)).toEqual({ 'banner.message': ['must be 1 to 4000 characters'] });
    long.banner.message = '😀'.repeat(4000); // characters, not UTF-16 units
    expect(localErrors(long, base)).toEqual({});
    const ctrl = form();
    ctrl.banner.message = 'Hi\u0007 there\nand\ttabs';
    expect(localErrors(ctrl, base)).toEqual({ 'banner.message': ['must not contain control characters'] });
  });
  it('ignores a banner that is off and checks a non-empty maintenance message', () => {
    const f = form();
    f.banner_on = false;
    f.banner.message = '';
    f.maintenance.message = 'x'.repeat(1001);
    expect(localErrors(f, base)).toEqual({ 'maintenance.message': ['must be 1 to 1000 characters'] });
    f.maintenance.message = '  ';
    expect(localErrors(f, base)).toEqual({});
  });
});

describe('currentErrors', () => {
  it('drops a field error once that field changes, and keeps the others', () => {
    const atSave = toForm(base);
    atSave.banner_on = true;
    atSave.banner.message = '';
    atSave.instance_name = '';
    const byField = { 'banner.message': ['must be 1 to 4000 characters'], instance_name: ['is required'] };
    const now = structuredClone(atSave);
    expect(currentErrors(byField, atSave, now)).toEqual(byField);
    now.banner.message = 'Upgrade tonight';
    expect(currentErrors(byField, atSave, now)).toEqual({ instance_name: ['is required'] });
  });
  it('drops errors for a section that has been switched off', () => {
    const atSave = toForm(base);
    atSave.banner_on = true;
    atSave.maintenance.enabled = true;
    const byField = { 'banner.message': ['x'], 'maintenance.message': ['y'], 'maintenance.expected_end_at': ['z'] };
    const now = structuredClone(atSave);
    now.banner_on = false;
    now.maintenance.enabled = false;
    expect(currentErrors(byField, atSave, now)).toEqual({});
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

  it('shows one row per nested field', () => {
    const withM = { ...base, maintenance: { enabled: false, message: 'Old note', expected_end_at: null } };
    const theirs = { ...withM, maintenance: { enabled: true, message: 'Old note', expected_end_at: null } };
    const mine = toForm(withM);
    mine.maintenance.message = 'Back at five';
    const rows = conflictRows(withM, theirs, mine);
    expect(rows.map((r) => r.key)).toEqual(['maintenance.enabled', 'maintenance.message']);
    expect(rows[0]).toMatchObject({ label: 'Maintenance mode', theirs: 'On', changedBy: 'them' });
    expect(rows[1]).toMatchObject({ label: 'Maintenance message', mine: '“Back at five”', changedBy: 'you' });
  });
});

describe('mergePatch (save mine on top)', () => {
  // The validator's scenario: admin A switches maintenance on while admin B
  // edits the maintenance message. B's "save mine on top" must keep it on.
  const withM = { ...base, maintenance: { enabled: false, message: null, expected_end_at: null } };
  const theirs = { ...withM, maintenance: { enabled: true, message: null, expected_end_at: '2031-01-01T10:00:00.000Z' }, version: 4 };

  it('keeps their nested changes and applies only the fields you changed', () => {
    const mine = toForm(withM);
    mine.maintenance.message = 'Back at five';
    expect(mergePatch(withM, theirs, mine)).toEqual({
      maintenance: { enabled: true, message: 'Back at five', expected_end_at: '2031-01-01T10:00:00.000Z' },
    });
  });

  it('lets your own change to the same field win', () => {
    const mine = toForm(withM);
    mine.maintenance.enabled = false;
    mine.maintenance.message = 'Cancelled';
    // You turned it off explicitly (base was off too, so enabled is unchanged by you): theirs stays on.
    expect(mergePatch(withM, theirs, mine).maintenance.enabled).toBe(true);
    const on = { ...withM, maintenance: { enabled: true, message: null, expected_end_at: null } };
    const mine2 = toForm(on);
    mine2.maintenance.enabled = false;
    expect(mergePatch(on, theirs, mine2).maintenance).toEqual({ enabled: false, message: null, expected_end_at: '2031-01-01T10:00:00.000Z' });
  });

  it('merges the banner field by field and leaves untouched keys alone', () => {
    const b = { ...base, banner: { message: 'Hello', severity: 'info', expires_at: null } };
    const t = { ...b, instance_name: 'Theirs', banner: { message: 'Hello', severity: 'critical', expires_at: null } };
    const mine = toForm(b);
    mine.banner.message = 'Hello, world';
    expect(mergePatch(b, t, mine)).toEqual({ banner: { message: 'Hello, world', severity: 'critical', expires_at: null } });
  });

  it('takes your whole object when you switched it on or off', () => {
    const t = { ...base, banner: { message: 'Theirs', severity: 'info', expires_at: null } };
    const mine = toForm(base);
    mine.banner_on = true;
    mine.banner.message = 'Mine';
    expect(mergePatch(base, t, mine).banner).toEqual({ message: 'Mine', severity: 'info', expires_at: null });
  });

  it('omits keys whose merged value is already theirs', () => {
    const mine = toForm(withM);
    mine.maintenance.enabled = true;
    mine.maintenance.end = isoToLocal('2031-01-01T10:00:00.000Z');
    expect(mergePatch(withM, theirs, mine)).toEqual({});
  });
});

describe('rebaseForm', () => {
  it('moves unsaved edits onto a newer document', () => {
    const mine = toForm(base);
    mine.instance_name = 'Draft name';
    const next = { ...base, maintenance: { enabled: true, message: null, expected_end_at: null }, version: 9 };
    const f = rebaseForm(mine, base, next);
    expect(f.maintenance.enabled).toBe(true);
    expect(f.instance_name).toBe('Draft name');
    expect(toPatch(f, next)).toEqual({ instance_name: 'Draft name' });
  });
});

describe('maintenanceChange', () => {
  it('says whether a patch switches maintenance on or off', () => {
    expect(maintenanceChange({ maintenance: { enabled: true } }, base)).toBe('on');
    expect(maintenanceChange({ maintenance: { enabled: false, message: 'x' } }, base)).toBeNull();
    expect(maintenanceChange({ instance_name: 'x' }, base)).toBeNull();
    expect(maintenanceChange({ maintenance: { enabled: false } }, { ...base, maintenance: { enabled: true } })).toBe('off');
  });
});

describe('describeValue', () => {
  it('turns values into short human text', () => {
    expect(describeValue('signup', null)).toBe('Follow the environment');
    expect(describeValue('signup', { mode: 'domains', allowed_domains: ['a.com', 'b.com'] })).toBe('Allowed domains: a.com, b.com');
    expect(describeValue('banner', null)).toBe('No banner');
    expect(describeValue('maintenance', { enabled: false })).toBe('Off');
    expect(describeValue('maintenance', { enabled: true, message: 'Upgrading', expected_end_at: null })).toBe('On, “Upgrading”');
    expect(describeValue('banner', { message: 'Hi', severity: 'warning', expires_at: null })).toBe('Warning: “Hi”');
    expect(describeValue('session_ttl_hours', 24)).toBe('24 hours');
    expect(describeValue('logo_url', null)).toBe('None');
    expect(describeValue('default_project_visibility', 'private')).toBe('Members only');
    expect(describeValue('default_project_visibility', 'internal')).toBe('Everyone signed on');
  });
});
