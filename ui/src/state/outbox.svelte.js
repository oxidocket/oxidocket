// SPDX-License-Identifier: MPL-2.0

// New things on their way to the server (a comment, a page). Someone may leave
// the screen meanwhile, and be back before the answer: then the text is in the
// box again, still on its way. So this is kept apart from the screens, and the
// answer goes to the one that shows the draft now, or to none.

import { onForget } from '../lib/forget.js';

/** What is on its way, by the key of its draft. @type {Record<string, { what: any, tell: (made: any) => void }>} */
let out = $state.raw({});
/** The screens that show a draft. @type {Map<string, (made: any, what: any) => void>} */
const screens = new Map();

/** What was sent from this draft and has no answer yet. */
export const onItsWay = (draft) => out[draft]?.what ?? null;

/** Take the answers for a draft while its screen is open. Returns the cleanup. */
export function takeAnswers(draft, take) {
  screens.set(draft, take);
  return () => screens.get(draft) === take && screens.delete(draft);
}

/**
 * What was sent from this draft is there, though the answer is not: nobody waits for it any more.
 * @returns {boolean} whether something was on its way
 */
export function hasArrived(draft, made) {
  out[draft]?.tell(made);
  return !!out[draft];
}

/**
 * Send something new, once per draft. Rejects as `request` does.
 * @param {string} draft @param {any} what @param {() => Promise<any>} request
 * @param {(made: any, what: any) => void} otherwise takes the answer when no screen shows the draft
 */
export async function sendNew(draft, what, request, otherwise) {
  if (out[draft]) return;
  let tell;
  const arrival = new Promise((resolve) => (tell = resolve));
  const mine = { what, tell };
  out = { ...out, [draft]: mine };
  try {
    const made = await Promise.race([request(), arrival]);
    // Another person signed in: this is not theirs.
    if (out[draft] === mine) (screens.get(draft) ?? otherwise)(made, what);
  } finally {
    if (out[draft] === mine) {
      const { [draft]: _, ...rest } = out;
      out = rest;
    }
  }
}

/** Forget all: nobody, or another person, is signed in. */
export const resetOutbox = onForget(() => (out = {}));
