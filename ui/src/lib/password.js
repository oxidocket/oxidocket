// SPDX-License-Identifier: MPL-2.0

// Password policy and strength feedback shared by every "new password" form
// (settings, sign-up, the forced change at sign-in, admin resets).
import { api } from './api.js';

/** The server's minimum when it can't be asked (matches auth::password::MIN_LENGTH). */
export const DEFAULT_MIN_LENGTH = 10;

export const STRENGTH_LABELS = ['', 'Too short', 'Okay', 'Strong', 'Excellent'];

/**
 * A 0..4 score for live feedback: length first (the server's only rule),
 * then extra credit for a long passphrase and for mixing character kinds.
 */
export function strengthOf(pw, min) {
  if (!pw) return 0;
  const kinds = [/[a-z]/, /[A-Z]/, /\d/, /[^\w\s]/, /\s/].filter((r) => r.test(pw)).length;
  // Characters (code points), as the server counts them, not UTF-16 units.
  const len = [...pw].length;
  const base = len >= min ? 2 : len >= 8 ? 1 : 0;
  if (base < 2) return base;
  return Math.min(4, base + (len >= 20 ? 1 : 0) + (kinds >= 3 ? 1 : 0));
}

/** Client-side checks before submitting a new password (the server re-checks). */
export function newPasswordErrors(next, confirm, min) {
  /** @type {Record<string, string[]>} */
  const errors = {};
  if ([...next].length < min) errors.new_password = [`Use at least ${min} characters.`];
  else if (confirm !== next) errors.confirm = ['The passwords don’t match.'];
  return errors;
}

/** @type {Promise<{ minLength: number }> | null} */
let cached = null;

/** The password policy, from the public `GET /auth/signup` (fetched once). */
export function passwordPolicy() {
  cached ??= api
    .get('/auth/signup', { auth: false, anyone: true })
    .then((s) => ({ minLength: Number(s?.password_min_length) || DEFAULT_MIN_LENGTH }))
    .catch(() => ({ minLength: DEFAULT_MIN_LENGTH }));
  return cached;
}

/** For tests. */
export function resetPasswordPolicy() {
  cached = null;
}
