// SPDX-License-Identifier: MPL-2.0

// Tabs of one browser share the session cookie: signing in or out in one tab
// changes who every other tab acts as. Tabs announce sign-in and sign-out to
// each other (BroadcastChannel, or `storage` events where that is missing),
// so the others can re-check who they are before sending anything.

const CHANNEL = 'oxidocket.session';
const TYPES = new Set(['signin', 'signout']);

const LAST_USER = 'oxidocket.lastUser';

/**
 * Record who this browser shows now; true if that differs from the last user
 * seen here. Sign-ins that arrive as a fresh page load (SSO callbacks) never
 * go through `login()`, so this is how they get announced to other tabs.
 * Unknown (storage blocked) counts as changed: announcing is harmless.
 * @param {string} userId
 * @param {Storage|null} [storage]
 */
export function noteSignedInUser(userId, storage = globalThis.localStorage) {
  try {
    if (storage?.getItem(LAST_USER) === userId) return false;
    storage?.setItem(LAST_USER, userId);
  } catch {
    /* storage blocked */
  }
  return true;
}

/**
 * @param {{ BroadcastChannel?: any, win?: any }} [env]
 * @returns {{ announce: (type: 'signin'|'signout', userId?: string|null) => void,
 *             listen: (fn: (m: { type: string, userId: string|null }) => void) => () => void }}
 */
export function createSessionSync(env = {}) {
  // An explicit `BroadcastChannel: undefined` means "not available".
  const BroadcastChannel = 'BroadcastChannel' in env ? env.BroadcastChannel : globalThis.BroadcastChannel;
  const win = 'win' in env ? env.win : globalThis.window;
  const valid = (m) => m && TYPES.has(m.type) ? { type: m.type, userId: m.userId ?? null } : null;

  if (BroadcastChannel) {
    const channel = new BroadcastChannel(CHANNEL);
    const listeners = new Set();
    channel.onmessage = (e) => {
      const m = valid(e.data);
      if (m) listeners.forEach((fn) => fn(m));
    };
    return {
      announce: (type, userId = null) => channel.postMessage({ type, userId }),
      listen(fn) {
        listeners.add(fn);
        return () => listeners.delete(fn);
      },
    };
  }

  // Fallback: a localStorage write fires `storage` in the other tabs. A nonce
  // makes repeated identical announcements still count as changes.
  let nonce = 0;
  return {
    announce(type, userId = null) {
      try {
        win?.localStorage?.setItem(CHANNEL, JSON.stringify({ type, userId, n: `${Date.now()}-${++nonce}` }));
      } catch {
        /* storage blocked: tabs re-check on focus instead */
      }
    },
    listen(fn) {
      const onStorage = (e) => {
        if (e.key !== CHANNEL || !e.newValue) return;
        try {
          const m = valid(JSON.parse(e.newValue));
          if (m) fn(m);
        } catch {
          /* not ours */
        }
      };
      win?.addEventListener('storage', onStorage);
      return () => win?.removeEventListener('storage', onStorage);
    },
  };
}
