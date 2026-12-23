// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { formatDate } from './format.js';
import {
  DAY,
  addDismissed,
  canRestore,
  choiceChanged,
  clockOffset,
  createChoices,
  createExpiry,
  customDates,
  defaultChoice,
  editChoices,
  editExpiry,
  editNote,
  editState,
  expiryRefused,
  expiresIn,
  isExpired,
  isExpiringSoon,
  lifetimeText,
  noticeText,
  parseDismissed,
  toWarnAbout,
} from './tokenExpiry.js';

const ms = (iso) => Date.parse(iso);
const iso = (t) => new Date(t).toISOString();
const values = (choices) => choices.map((c) => c.value);

describe('a new token', () => {
  it('offers only what the policy allows, and Never only without a maximum', () => {
    expect(values(createChoices(null))).toEqual(['30', '90', '365', 'never']);
    expect(values(createChoices(365))).toEqual(['30', '90', '365']);
    expect(values(createChoices(90))).toEqual(['30', '90']);
    expect(values(createChoices(30))).toEqual(['30']);
  });
  it('starts within the limit', () => {
    expect([null, 365, 90, 30].map(defaultChoice)).toEqual(['90', '90', '90', '30']);
  });
  it('turns a choice into a time', () => {
    const now = ms('2026-01-10T12:00:00Z');
    expect(createExpiry('30', now)).toBe('2026-02-09T12:00:00.000Z');
    expect(createExpiry('never', now)).toBeNull();
  });
  it('names a lifetime', () => {
    expect([30, 90, 365].map(lifetimeText)).toEqual(['30 days', '90 days', '1 year']);
  });
});

describe('expired and expiring', () => {
  const now = ms('2026-06-01T00:00:00Z');
  const at = (t) => ({ id: 'a', name: 'CI', expires_at: t == null ? null : iso(now + t) });
  it('warns from 7 days before the end until the end', () => {
    expect(isExpiringSoon(at(7 * DAY), now)).toBe(true);
    expect(isExpiringSoon(at(7 * DAY + 1), now)).toBe(false);
    expect(isExpiringSoon(at(1), now)).toBe(true);
    expect(isExpiringSoon(at(0), now)).toBe(false);
    expect(isExpired(at(0), now)).toBe(true);
    expect(isExpired(at(1), now)).toBe(false);
    expect(isExpired(at(null), now)).toBe(false);
    expect(isExpiringSoon(at(null), now)).toBe(false);
  });
  it('says how long is left', () => {
    expect(expiresIn(at(7 * DAY), now)).toBe('in 7 days');
    expect(expiresIn(at(7 * DAY - 60_000), now)).toBe('in 7 days');
    expect(expiresIn(at(2.4 * DAY), now)).toBe('in 2 days');
    expect(expiresIn(at(DAY), now)).toBe('in 1 day');
      expect(expiresIn(at(DAY - 1), now)).toBe('in less than a day');
  });
  it('is never off by more than half a day', () => {
    for (let hours = 24; hours <= 168; hours++) {
      const said = Number(/\d+/.exec(expiresIn(at(hours * 36e5), now))[0]);
      expect(Math.abs(said - hours / 24), `${hours} h`).toBeLessThanOrEqual(0.5);
    }
  });
});

// The cases of `for_existing` in crates/oxidocket/src/auth/token_policy.rs.
describe('changing the expiry of a token', () => {
  const now = ms('2026-06-01T12:00:00Z');
  const token = (created, expires) => ({ id: 'a', name: 'CI', created_at: created, expires_at: expires });
  const sent = (choice, t, max, date) => editExpiry(choice, date, t, max, now);

  it('without a maximum, offers everything', () => {
    const t = token('2026-05-01T00:00:00Z', '2026-07-01T00:00:00Z');
    expect(values(editChoices(t, null, now))).toEqual(['7', '30', '90', '365', 'never', 'date']);
    expect(sent('never', t, null)).toEqual({ expires_at: null });
    expect(sent('30', t, null)).toEqual({ expires_at: iso(now + 30 * DAY) });
    expect(editNote(t, null, now)).toBeUndefined();
  });
  it('does not offer Never to a token that has no expiry', () => {
    expect(values(editChoices(token('2026-05-01T00:00:00Z', null), null, now))).not.toContain('never');
  });

  it('counts the limit from the creation, not from today', () => {
    // 60 of its 90 days are gone.
    const t = token(iso(now - 60 * DAY), iso(now + 10 * DAY));
    expect(values(editChoices(t, 90, now))).toEqual(['7', '30', 'limit', 'date']);
    expect(sent('limit', t, 90)).toEqual({ expires_at: iso(now + 30 * DAY) });
    const older = token(iso(now - 61 * DAY), iso(now + 10 * DAY));
    expect(values(editChoices(older, 90, now))).toEqual(['7', 'limit', 'date']);
    expect(editNote(older, 90, now)).toContain('90 days from its creation');
  });
  it('at its limit, only offers less', () => {
    const t = token(iso(now - 60 * DAY), iso(now + 30 * DAY));
    expect(values(editChoices(t, 90, now))).toEqual(['7', 'date']);
    // Just created: the browser asked for 90 days a moment before the server's clock said so.
    const fresh = token(iso(now), iso(now + 90 * DAY - 300));
    expect(values(editChoices(fresh, 90, now))).toEqual(['7', '30', 'date']);
    const almost = token(iso(now - 61 * DAY), iso(now + 29 * DAY));
    expect(values(editChoices(almost, 90, now))).toEqual(['7', 'date']);
  });

  it('a kept token over the limit can only be shortened', () => {
    const t = token('2026-01-01T00:00:00Z', '2026-08-20T00:00:00Z'); // the limit has passed
    expect(values(editChoices(t, 90, now))).toEqual(['7', '30', 'date']);
    expect(customDates(t, 90, now).max).toBe(new Date(ms('2026-08-20T00:00:00Z')).toLocaleDateString('en-CA'));
    expect(sent('date', t, 90, '2026-12-01').error).toMatch(/no later than/);
    expect(editNote(t, 90, now)).toMatch(/only be shortened/);
  });
  it('a kept token over the limit may also be cut to the limit while that is ahead', () => {
    const t = token(iso(now - 10 * DAY), iso(now + 300 * DAY));
    expect(values(editChoices(t, 30, now))).toEqual(['7', '30', '90', 'limit', 'date']);
    expect(sent('limit', t, 30)).toEqual({ expires_at: iso(now + 20 * DAY) });
  });
  it('a kept token without an expiry takes any end, but not Never', () => {
    const t = token('2024-01-01T00:00:00Z', null);
    expect(values(editChoices(t, 30, now))).toEqual(['7', '30', '90', '365', 'date']);
    expect(customDates(t, 30, now).max).toBeUndefined();
    expect(sent('date', t, 30, '2027-12-01').error).toBeUndefined();
    expect(editNote(t, 30, now)).toMatch(/never expires/);
  });

  it('a chosen day lasts to its end, but never past the latest time allowed', () => {
    const t = token(iso(now - 60 * DAY), iso(now + 10 * DAY));
    const day = new Date(2026, 5, 20, 23, 59, 59).toISOString();
    expect(sent('date', t, 90, '2026-06-20')).toEqual({ expires_at: day });
    const latest = now + 30 * DAY;
    const last = new Date(latest).toLocaleDateString('en-CA');
    expect(ms(sent('date', t, 90, last).expires_at)).toBeLessThanOrEqual(latest);
  });
  it('refuses no date and past dates', () => {
    const t = token(iso(now - DAY), iso(now + 10 * DAY));
    expect(sent('date', t, 90, '').error).toBe('Choose a date.');
    expect(sent('date', t, 90, '2026-05-01').error).toBe('Choose a date in the future.');
  });
  it('a preset is cut to the latest time allowed when the dialog stayed open', () => {
    const t = token(iso(now - 60 * DAY), iso(now + 10 * DAY));
    expect(editExpiry('30', '', t, 90, now + 60_000)).toEqual({ expires_at: iso(now + 30 * DAY) });
  });
  it('has nothing to offer when a token at its limit ends today', () => {
    const t = token(iso(now - 90 * DAY + 60_000), iso(now + 60_000));
    expect(editChoices(t, 90, now)).toEqual([]);
  });

  it('knows whether the previous expiry can be put back', () => {
    const t = token(iso(now - 10 * DAY), iso(now + 5 * DAY));
    expect(canRestore(t, iso(now + 80 * DAY), 90, now)).toBe(true);
    expect(canRestore(t, iso(now + 81 * DAY), 90, now)).toBe(false);
    expect(canRestore(t, iso(now + 81 * DAY), null, now)).toBe(true);
    expect(canRestore(t, null, 90, now)).toBe(false);
    expect(canRestore(t, null, null, now)).toBe(true);
    expect(canRestore(t, iso(now - 1), null, now)).toBe(false);
  });
});

describe('the dialog while things change underneath', () => {
  const now = ms('2026-06-01T12:00:00Z');
  const t = { id: 'a', name: 'CI', created_at: iso(now - 200 * DAY), expires_at: null };

  it('follows the token, not the copy it was opened with', () => {
    expect(editState([t], 'a', 30, now).choices.map((c) => c.value)).toContain('365');
    const shortened = { ...t, expires_at: iso(now + 7 * DAY) };
    expect(editState([shortened], 'a', 30, now)).toMatchObject({ token: shortened, ended: null });
    expect(editState([shortened], 'a', 30, now).choices.map((c) => c.value)).toEqual(['date']);
  });
  it('says when there is nothing left to edit', () => {
    expect(editState([], 'a', 30, now)).toEqual({ token: null, ended: 'This token was revoked.', choices: [] });
    expect(editState([{ ...t, expires_at: iso(now) }], 'a', 30, now)).toMatchObject({ token: null, ended: 'This token has expired.' });
    expect(editState([], null, 30, now)).toEqual({ token: null, ended: null, choices: [] });
  });
  it('says why a chosen lifetime changed', () => {
    expect(choiceChanged('never', 30)).toBe('Changed from “Never”: tokens on this instance can now last 30 days at most.');
    expect(choiceChanged('365', 90)).toBe('Changed from “1 year”: tokens on this instance can now last 90 days at most.');
  });
});

describe("the server's clock", () => {
  const now = ms('2026-06-01T12:00:00Z');
  const header = (t) => new Date(t).toUTCString();
  it('is how far this computer is off, from the Date header', () => {
    expect(clockOffset(header(now - 10 * 60_000), now, now)).toBe(-10 * 60_000 + 1000);
    expect(clockOffset(header(now + 3 * 36e5), now, now)).toBe(3 * 36e5);
  });
  it('notices a clock that is only seconds slow', () => {
    expect(clockOffset(header(now + 12_000), now - 200, now)).toBe(12_000);
  });
  it('does not take the time a response needs, or the missing milliseconds, for a wrong clock', () => {
    expect(clockOffset(header(now - 20_000), now - 20_000, now)).toBe(0);
    expect(clockOffset(header(now + 900), now + 850, now + 950)).toBe(0);
    for (const none of [null, undefined, '', 'soon']) expect(clockOffset(none, now, now)).toBe(0);
  });
});

describe('an expiry the server refused', () => {
  const now = ms('2026-06-01T12:00:00Z');
  const t = { id: 'a', name: 'CI', created_at: iso(now - 10 * DAY), expires_at: iso(now + 5 * DAY) };
  it('is explained in local dates, from the token and the maximum as they are now', () => {
    const text = expiryRefused(iso(now + 60 * DAY), t, 30, now);
    expect(text).toBe(`Tokens can last 30 days at most on this instance, so this one until ${formatDate(iso(now + 20 * DAY))}. Choose an earlier expiry.`);
    expect(expiryRefused(iso(now + 60 * DAY), { ...t, created_at: iso(now - 90 * DAY) }, 30, now)).toContain(formatDate(t.expires_at));
    expect(expiryRefused(null, t, 30, now)).toContain('Choose an earlier expiry.');
  });
  it('has an answer for a date in the past, and for the unexpected', () => {
    expect(expiryRefused(iso(now - 1), t, 30, now)).toBe('Choose a date in the future.');
    expect(expiryRefused(iso(now + DAY), t, 30, now)).toBe("The server didn't accept this expiry. Choose another one.");
    expect(expiryRefused(null, { ...t, expires_at: null }, 30, now)).toBe('Tokens can last 30 days at most on this instance. Choose when this one expires.');
  });
});

describe('the notice', () => {
  const now = ms('2026-06-01T00:00:00Z');
  const t = (id, days, name = id) => ({ id, name, expires_at: days == null ? null : iso(now + days * DAY) });
  const all = [t('later', 20), t('b', 5), t('gone', -1), t('a', 2), t('never', null)];

  it('is about working tokens that end within 7 days, the first one first', () => {
    expect(toWarnAbout(all, [], now).map((x) => x.id)).toEqual(['a', 'b']);
  });
  it('is dismissed per token and expiry', () => {
    const seen = addDismissed([], toWarnAbout(all, [], now), now);
    expect(toWarnAbout(all, seen, now)).toEqual([]);
    // One token got another expiry, and a new one comes near its end.
    const next = [t('a', 3), t('b', 5), t('c', 6)];
    expect(toWarnAbout(next, seen, now).map((x) => x.id)).toEqual(['a', 'c']);
  });
  it('reads the same time written differently as the same expiry', () => {
    const seen = addDismissed([], [{ id: 'a', expires_at: '2026-06-03T00:00:00Z' }], now);
    expect(toWarnAbout([{ id: 'a', name: 'a', expires_at: '2026-06-03T00:00:00.000+00:00' }], seen, now)).toEqual([]);
  });
  it('forgets dismissals of tokens that have ended', () => {
    const seen = addDismissed([], [t('a', 2)], now);
    expect(addDismissed(seen, [t('b', 5)], now + 3 * DAY)).toHaveLength(1);
  });
  it('survives unreadable storage', () => {
    for (const raw of [null, '', '{', '{"a":1}', '3']) expect(parseDismissed(raw)).toEqual([]);
    expect(parseDismissed('["x", 1]')).toEqual(['x']);
  });
  it('says which token ends first', () => {
    expect(noticeText([t('a', 2, 'CI')], now)).toBe('Your API token “CI” expires in 2 days.');
    expect(noticeText([t('a', 2, 'CI'), t('b', 5)], now)).toBe('2 of your API tokens expire within 7 days, the first (“CI”) in 2 days.');
  });
});
