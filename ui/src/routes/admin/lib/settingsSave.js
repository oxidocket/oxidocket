// SPDX-License-Identifier: MPL-2.0

// The order of things when a save can expire people's API tokens: count,
// confirm, save. Everything sent is fixed before the question is asked, so a
// change by someone else meanwhile makes the save fail with a 409 instead of
// doing more than what was confirmed.
import { maximumMoved, requestBody, tokenAction } from './settingsForm.js';
import { expireConfirm, overText } from './tokenPolicy.js';

/**
 * @typedef {{ settings: any, etag: string }} Doc
 * @typedef {{
 *   preview: (days: number) => Promise<{ tokens: number, owners: number }>,
 *   confirm: (question: any) => Promise<boolean>,
 *   save: (body: any, etag: string) => Promise<any>,
 *   busy: (on: boolean) => void,
 * }} Steps
 * @typedef {{ status: 'saved', action?: any, [result: string]: any } | { status: 'canceled' | 'review' } | { status: 'uncounted', error: any }} Outcome
 */

/** Expiring tokens at once is confirmed with a fresh count, never without one. Throws what `save` throws. */
async function send(body, maximum, etag, { preview, confirm, save, busy }) {
  const during = async (work) => {
    busy(true);
    try {
      return await work();
    } finally {
      busy(false);
    }
  };
  const action = body.existing_tokens;
  if (action?.action === 'expire_now') {
    let count;
    try {
      count = await during(() => preview(maximum));
    } catch (error) {
      return { status: 'uncounted', error };
    }
    if (!(await confirm(expireConfirm(count, maximum)))) return { status: 'canceled' };
  }
  return { status: 'saved', action, ...(await during(() => save(body, etag))) };
}

/**
 * Save the form, edited since `base`, on top of `over` (the same document, or
 * the newer one from a 409). 'review' when the decision about existing tokens
 * was made for another maximum: nothing was sent.
 * @param {any} form @param {Doc} base @param {Doc} over @param {Steps} steps @returns {Promise<Outcome>}
 */
export async function saveForm(form, base, over, steps) {
  if (maximumMoved(base.settings, over.settings, form)) return { status: 'review' };
  const body = requestBody(form, base.settings, over.settings);
  return send(body, body.max_token_lifetime_days, over.etag, steps);
}

/**
 * What "Apply the maximum…" works with from the moment it opens: the maximum
 * and the version it was opened on, whatever the page loads after that.
 * @param {Doc} doc @param {{ tokens: number, owners: number }} count
 */
export const openMaximum = ({ settings, etag }, count) => ({
  maximum: settings.max_token_lifetime_days,
  etag,
  about: overText(count, settings.max_token_lifetime_days),
  decision: { action: '', days: '30' },
});

/** @param {ReturnType<typeof openMaximum>} dialog @param {Steps} steps @returns {Promise<Outcome>} */
export const applyMaximum = ({ maximum, etag, decision }, steps) => send({ existing_tokens: tokenAction(decision) }, maximum, etag, steps);
