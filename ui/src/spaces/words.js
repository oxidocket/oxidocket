// SPDX-License-Identifier: MPL-2.0

// What the screens of personal spaces say, where more than one says it.
import { serverNow } from '../lib/clock.js';
import { VISIBILITY } from '../lib/projects.js';

export const SPACE_VISIBILITY = [
  { id: 'private', ...VISIBILITY.private, label: 'Only people I choose', short: 'Chosen people', body: 'Nobody else can read it.' },
  { id: 'internal', ...VISIBILITY.internal, body: 'They can read it. Only people you choose can write.' },
];
export const SPACE_ROLE = { viewer: 'Can read', member: 'Can write', admin: 'Owner' };

/** Who can read your space, in a few words. @param {number|null} people it is shared with, null if we do not know */
export function sharedText(space, people) {
  if (space.visibility === 'internal') return 'Everyone signed on can read this';
  if (people === null) return 'Only you and people you choose can read this';
  if (!people) return 'Only you can read this';
  return `Shared with ${people} ${people === 1 ? 'person' : 'people'}`;
}

export const NOT_AVAILABLE = 'This name is not available.';
/** The errors of a name: why it is not available is nobody's business. */
export const nameErrors = (errors = []) => errors.map((e) => (/taken|reserved/.test(e) ? NOT_AVAILABLE : e));

/** Names to suggest to someone, best first. */
export const suggestions = (username) => ['', '-personal', '-pages', '-2'].map((end) => username.slice(0, 64 - end.length) + end);

/** The time left until `iso`, in words that change once a minute. */
export function timeLeft(iso, now = serverNow()) {
  const minutes = Math.floor((Date.parse(iso) - now) / 60_000);
  return minutes < 1 ? 'Less than a minute left' : `${minutes} ${minutes === 1 ? 'minute' : 'minutes'} left`;
}

/** What administrators can and cannot do with a space, for its owner. */
export const HONEST = [
  'An administrator can open your personal project for an hour, with a reason. You always get a notification with their name and the reason.',
  'Someone who resets your password, controls how you sign on, or runs this server could still read it as you, and you would get no notification. Don’t keep anything here that nobody who runs this server may ever see.',
];
