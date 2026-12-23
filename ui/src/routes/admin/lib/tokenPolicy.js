// SPDX-License-Identifier: MPL-2.0

// Words for what a maximum API token lifetime does to existing tokens.
import { formatCount } from '../../../lib/format.js';
import { lifetimeText } from '../../../lib/tokenExpiry.js';

const count = (n, one, many) => `${formatCount(n)} ${n === 1 ? one : many}`;
const tokenCount = (n) => count(n, 'API token', 'API tokens');

/** "3 API tokens of 2 people", from `GET /admin/token-policy/preview`. */
export const affected = ({ tokens, owners }) => `${tokenCount(tokens)} of ${count(owners, 'person', 'people')}`;

/** "3 API tokens of 2 people are over the maximum of 90 days." */
export const overText = (preview, days) => {
  const maximum = `over the maximum of ${lifetimeText(days)}`;
  return preview.tokens ? `${affected(preview)} ${preview.tokens === 1 ? 'is' : 'are'} ${maximum}.` : `No API token is ${maximum} right now.`;
};

/** The options of `confirmAction` before tokens expire at once. */
export function expireConfirm(preview, days) {
  const one = preview.tokens === 1;
  const none = !preview.tokens;
  return {
    title: none ? 'Expire API tokens now?' : `Expire ${tokenCount(preview.tokens)} now?`,
    body: `${overText(preview, days)} ${
      none
        ? 'One created before you confirm would stop working at once.'
        : `${one ? 'It' : 'They'} will stop working at once, and so will the scripts and tools that use ${one ? 'it' : 'them'}. This can't be undone.`
    }`,
    confirmLabel: 'Expire now',
    danger: true,
  };
}

/**
 * What happened to existing tokens, for the toast. Empty when the server
 * doesn't say (`tokens_changed` is absent unless an action was sent).
 */
export function changedText(action, changed) {
  if (!action || changed === undefined) return '';
  if (action.action === 'keep') return 'Existing API tokens keep their expiry.';
  if (action.action === 'expire_now') return changed ? `${tokenCount(changed)} expired.` : 'No API token was over the maximum.';
  return changed ? `${tokenCount(changed)} got an earlier expiry.` : 'No API token needed an earlier expiry.';
}
