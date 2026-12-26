// SPDX-License-Identifier: MPL-2.0

// The server's clock. It decides when something is over, and this computer's
// clock may be wrong, so what ends is counted from the time there. Every
// answer of the API says it (lib/api.js).

/**
 * How far the server's clock is ahead of this computer's (negative: behind),
 * from the `Date` header of a response `asked` for and `received` at these
 * times. The header has whole seconds and was written somewhere in between,
 * so this is the smallest difference that explains it.
 */
export function clockOffset(date, asked, received) {
  const server = Date.parse(date ?? '');
  return Number.isNaN(server) ? 0 : Math.min(Math.max(0, server - received), server + 1000 - asked);
}

let offset = 0;

/** @param {string|null|undefined} date the `Date` header @param {number} asked */
export function noteServerTime(date, asked) {
  if (date) offset = clockOffset(date, asked, Date.now());
}

/** The time by the server's clock. */
export const serverNow = () => Date.now() + offset;
