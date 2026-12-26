// SPDX-License-Identifier: MPL-2.0

// When API tokens expire: the choices the instance's maximum lifetime allows
// (`GET /me/token-policy`), and the warning before the end. Pure; the rules
// are the server's (crates/oxidocket/src/auth/token_policy.rs). `max` is the
// maximum in days, or null; `now` is in milliseconds.

import { isoDate, parseIso } from './dates.js';
import { formatDate } from './format.js';

export const DAY = 864e5;
/** Warn this many days before a token expires (as the email does). */
export const WARN_DAYS = 7;
/** The lifetimes offered, which are also the maximums an administrator can set. */
export const LIFETIMES = [30, 90, 365];

/** "30 days", "1 year". */
export const lifetimeText = (days) => (days === 365 ? '1 year' : `${days} days`);

const endOf = (token) => (token.expires_at ? Date.parse(token.expires_at) : null);
const toIso = (t) => new Date(t).toISOString();

export const isExpired = (token, now = Date.now()) => endOf(token) !== null && endOf(token) <= now;
export const isExpiringSoon = (token, now = Date.now()) => endOf(token) !== null && !isExpired(token, now) && endOf(token) - now <= WARN_DAYS * DAY;

/** "in 3 days", for a token that has not expired: to the nearest day, so a week just chosen reads as 7 days. */
export function expiresIn(token, now = Date.now()) {
  const left = endOf(token) - now;
  if (left < DAY) return 'in less than a day';
  const days = Math.round(left / DAY);
  return `in ${days} ${days === 1 ? 'day' : 'days'}`;
}

/**
 * How far the server's clock is ahead of this computer's (negative: behind),
 * from the `Date` header of a response `asked` for and `received` at these
 * times. The header has whole seconds and was written somewhere in between,
 * so this is the smallest difference that explains it. The server judges
 * expiries by its own clock, so ours are counted from it.
 */
export function clockOffset(date, asked, received) {
  const server = Date.parse(date ?? '');
  return Number.isNaN(server) ? 0 : Math.min(Math.max(0, server - received), server + 1000 - asked);
}

// ---- a new token

const NEVER = { value: 'never', label: 'Never' };

/** The options of "Expires after". */
export const createChoices = (max) => [
  ...LIFETIMES.filter((d) => max === null || d <= max).map((d) => ({ value: String(d), label: lifetimeText(d) })),
  ...(max === null ? [NEVER] : []),
];
export const defaultChoice = (max) => String(Math.min(90, max ?? 90));

/** Why the chosen lifetime is another one all of a sudden. */
export const choiceChanged = (choice, max) => `Changed from “${choice === 'never' ? NEVER.label : lifetimeText(Number(choice))}”: tokens on this instance can now last ${lifetimeText(max)} at most.`;

/** The `expires_at` of a choice from [`createChoices`]. */
export const createExpiry = (choice, now = Date.now()) => (choice === 'never' ? null : toIso(now + Number(choice) * DAY));

// ---- another expiry for an existing token

/** The maximum counts from the creation of the token. */
const limitOf = (token, max) => Date.parse(token.created_at) + max * DAY;

/**
 * The latest expiry the server accepts, or null when any will do. A token
 * kept over the limit keeps what it has: it can be shortened, not extended.
 */
function latest(token, max) {
  const current = endOf(token);
  if (max === null || current === null) return null;
  return Math.max(limitOf(token, max), current);
}

/** A choice this close to the current expiry changes nothing (clocks differ, requests take time). */
const SAME = 5 * 60_000;

const IN_FUTURE = 'Choose a date in the future.';
const endOfDay = (d) => new Date(d.getFullYear(), d.getMonth(), d.getDate(), 23, 59, 59).getTime();

/** What the owner can choose for this token; empty when nothing would be accepted. */
export function editChoices(token, max, now = Date.now()) {
  const until = latest(token, max);
  const current = endOf(token);
  const fits = (t) => until === null || t <= until;
  const differs = (t) => current === null || Math.abs(t - current) > SAME;
  const limit = max === null ? null : limitOf(token, max);
  const out = [7, ...LIFETIMES].filter((d) => fits(now + d * DAY) && differs(now + d * DAY)).map((d) => ({ value: String(d), label: `In ${lifetimeText(d)}` }));
  if (limit !== null && limit > now && differs(limit)) out.push({ value: 'limit', label: `At its maximum (${formatDate(toIso(limit))})` });
  if (max === null && token.expires_at) out.push(NEVER);
  if (fits(endOfDay(new Date(now)))) out.push({ value: 'date', label: 'On a date…' });
  return out;
}

/** Bounds for the date field (`YYYY-MM-DD`, local). */
export function customDates(token, max, now = Date.now()) {
  const until = latest(token, max);
  return { min: isoDate(new Date(now)), max: until === null ? undefined : isoDate(new Date(until)) };
}

/**
 * The `expires_at` to send for a choice from [`editChoices`], or what is
 * wrong with the date. A date lasts to the end of that day.
 * @returns {{ expires_at?: string|null, error?: string }}
 */
export function editExpiry(choice, date, token, max, now = Date.now()) {
  if (choice === 'never') return { expires_at: null };
  if (choice === 'limit') return { expires_at: toIso(limitOf(token, max)) };
  const until = latest(token, max);
  let at = now + Number(choice) * DAY;
  if (choice === 'date') {
    const day = parseIso(date);
    if (!day) return { error: 'Choose a date.' };
    at = endOfDay(day);
    if (at <= now) return { error: IN_FUTURE };
    if (until !== null && day.getTime() > until) return { error: `Choose a date no later than ${formatDate(toIso(until))}.` };
  }
  return { expires_at: toIso(until === null ? at : Math.min(at, until)) };
}

/**
 * Why the server refused `expires_at`, worked out from the token and the
 * maximum as they are now: its own message has a UTC timestamp.
 */
export function expiryRefused(expires_at, token, max, now = Date.now()) {
  if (expires_at !== null && Date.parse(expires_at) <= now) return IN_FUTURE;
  const until = latest(token, max);
  const rule = max === null ? '' : `Tokens can last ${lifetimeText(max)} at most on this instance`;
  if (until !== null && (expires_at === null || Date.parse(expires_at) > until)) return `${rule}, so this one until ${formatDate(toIso(until))}. Choose an earlier expiry.`;
  if (rule && expires_at === null) return `${rule}. Choose when this one expires.`;
  return "The server didn't accept this expiry. Choose another one.";
}

/** What limits the choices, in a sentence or two. */
export function editNote(token, max, now = Date.now()) {
  if (max === null) return undefined;
  const maximum = `the maximum of ${lifetimeText(max)}`;
  if (!token.expires_at) return `This token never expires, which is over ${maximum}. Once it has an expiry, it can't go back to never.`;
  const limit = limitOf(token, max);
  if (endOf(token) > limit) return `This token lasts longer than ${maximum}, so its expiry can only be shortened. To go on for longer, create a new token.`;
  return `A token can last ${lifetimeText(max)} from its creation, so this one until ${formatDate(toIso(Math.max(limit, now)))} at most. To go on for longer, create a new token.`;
}

/**
 * The dialog for token `id` (null: closed), from the list as it is now: the
 * token and its choices, or why there is nothing left to change.
 */
export function editState(items, id, max, now = Date.now()) {
  const token = items.find((t) => t.id === id) ?? null;
  if (token && !isExpired(token, now)) return { token, ended: null, choices: editChoices(token, max, now) };
  return { token: null, ended: id === null ? null : token ? 'This token has expired.' : 'This token was revoked.', choices: [] };
}

/** Would the server take `previous` back as the expiry of this token? */
export function canRestore(token, previous, max, now = Date.now()) {
  if (previous === null) return max === null;
  const at = Date.parse(previous);
  const until = latest(token, max);
  return at > now && (until === null || at <= until);
}

// ---- the notice above every page

/** Identifies a warning: a token with another expiry is worth another one. */
const warningKey = (token) => `${token.id}|${endOf(token)}`;

/** When the next of these tokens expires, or Infinity. */
export const nextExpiry = (tokens, now = Date.now()) => Math.min(...tokens.map(endOf).filter((t) => t !== null && t > now));

/** The tokens to warn about, the first to expire first. */
export const toWarnAbout = (tokens, dismissed, now = Date.now()) =>
  tokens.filter((t) => isExpiringSoon(t, now) && !dismissed.includes(warningKey(t))).sort((a, b) => endOf(a) - endOf(b));

/** `dismissed` with these tokens, without those that have expired since. */
export const addDismissed = (dismissed, tokens, now = Date.now()) => [...new Set([...dismissed, ...tokens.map(warningKey)])].filter((k) => Number(k.split('|')[1]) > now);

/** The stored dismissals; none when they are unreadable. */
export function parseDismissed(raw) {
  try {
    const keys = JSON.parse(raw ?? '[]');
    return Array.isArray(keys) ? keys.filter((k) => typeof k === 'string') : [];
  } catch {
    return [];
  }
}

/** @param {any[]} tokens from [`toWarnAbout`], at least one */
export function noticeText(tokens, now = Date.now()) {
  const [first] = tokens;
  if (tokens.length === 1) return `Your API token “${first.name}” expires ${expiresIn(first, now)}.`;
  return `${tokens.length} of your API tokens expire within ${WARN_DAYS} days, the first (“${first.name}”) ${expiresIn(first, now)}.`;
}
