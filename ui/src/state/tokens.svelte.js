// SPDX-License-Identifier: MPL-2.0

// Your API tokens and the rules for their expiry: one copy for the settings
// page and the "expires soon" notice above every page, so a change on the
// page shows in the notice at once.
import { api } from '../lib/api.js';
import { withNew } from '../lib/lists.js';
import { addDismissed, clockOffset, nextExpiry, parseDismissed, toWarnAbout } from '../lib/tokenExpiry.js';
import { live } from './live.svelte.js';
import { session } from './session.svelte.js';

const DISMISSED = 'oxidocket.tokens.dismissed';
const MINUTE = 60_000;
/** No event tells of a token created elsewhere (another tab, a script), and this computer's clock can drift: look now and then. */
const REFRESH_MINUTES = 60;

const empty = () => ({ status: 'idle', items: [], max: null });

export const tokens = $state({
  /** @type {string|null} whose tokens these are */ owner: null,
  /** @type {'idle'|'loading'|'ready'|'error'} */ status: 'idle',
  /** @type {any[]} */ items: [],
  /** @type {number|null} the maximum lifetime in days */ max: null,
  /** Moves on while a page stays open, so tokens expire on screen too. */
  now: Date.now(),
  /** @type {string[]} */ dismissed: [],
});

/** How far the server's clock is ahead of this computer's. */
let offset = 0;
/** The time by the server's clock: what an expiry is counted from and judged by. */
export const serverNow = () => Date.now() + offset;

/** The policy; its response also tells the server's time. */
async function loadPolicy() {
  const asked = Date.now();
  const { data, headers } = await api.get('/me/token-policy', { full: true });
  offset = clockOffset(headers.get('date'), asked, Date.now());
  return data;
}

/** The person this page shows, unless another tab signed on as someone else. */
const viewer = () => (session.status === 'authed' && !session.switchedTo ? (session.user?.id ?? null) : null);

/** The load under way; an older one's answer is ignored. */
let inflight = null;

/** Moves `now` on again when the next token expires, if that is before the next minute. */
let expiring;
function moveOn() {
  clearTimeout(expiring);
  tokens.now = serverNow();
  const left = nextExpiry(tokens.items, tokens.now) - tokens.now;
  if (left < MINUTE) expiring = setTimeout(moveOn, left);
}

function show(owner) {
  inflight = null;
  clearTimeout(expiring);
  Object.assign(tokens, empty(), { owner });
}

/** Load the tokens and the policy. A load under way is shared, unless `force` says its answer is out of date. */
export function loadTokens({ force = false } = {}) {
  const owner = viewer();
  if (!owner) return Promise.resolve();
  if (tokens.owner !== owner) show(owner);
  if (inflight && !force) return inflight;
  if (tokens.status !== 'ready') tokens.status = 'loading';
  const mine = (async () => {
    let next;
    try {
      const [items, policy] = await Promise.all([api.list('/me/tokens?limit=200'), loadPolicy()]);
      next = { status: 'ready', items, max: policy.max_lifetime_days };
    } catch {
      // What was loaded before is still worth showing.
      next = tokens.status === 'ready' ? {} : { status: 'error' };
    }
    if (inflight !== mine) return;
    inflight = null;
    if (viewer() !== owner) return;
    Object.assign(tokens, next);
    moveOn();
  })();
  inflight = mine;
  return mine;
}

/** Send a change, then show it. */
async function change(request, apply) {
  const owner = viewer();
  const result = await request;
  if (tokens.owner === owner) {
    tokens.items = apply(tokens.items, result);
    moveOn();
    // A list asked for before the change may not have it.
    if (inflight || tokens.status !== 'ready') loadTokens({ force: true });
  }
  return result;
}

const path = (id) => `/me/tokens/${encodeURIComponent(id)}`;

/** Create a token. Its secret is only in the answer, never in the store. */
export async function createToken(body) {
  const { token: secret, ...info } = await change(api.post('/me/tokens', body), (items, { token: _secret, ...created }) => withNew(items, created, { first: true }));
  return { secret, info };
}

/** @param {string} id @param {string|null} expires_at @returns {Promise<any>} the token as it is now */
export const setTokenExpiry = (id, expires_at) => change(api.patch(path(id), { expires_at }), (items, updated) => items.map((t) => (t.id === id ? updated : t)));

export const revokeToken = (id) => change(api.delete(path(id)), (items) => items.filter((t) => t.id !== id));

/** The tokens to warn about now. */
export const warnings = () => (tokens.owner && tokens.owner === viewer() ? toWarnAbout(tokens.items, tokens.dismissed, tokens.now) : []);

const stored = () => {
  try {
    return parseDismissed(localStorage.getItem(DISMISSED));
  } catch {
    return []; // storage blocked
  }
};

/** Hide the current warnings on this device, until one of the tokens gets another expiry. */
export function dismissWarnings() {
  tokens.dismissed = addDismissed([...stored(), ...tokens.dismissed], warnings(), serverNow());
  try {
    localStorage.setItem(DISMISSED, JSON.stringify(tokens.dismissed));
  } catch {
    /* storage blocked: hidden until reload */
  }
}

/** The settings changed, maybe not the maximum: ask for that alone, and for the tokens only if it did. */
async function followSettings() {
  const { owner } = tokens;
  // What is on its way may be from before the change.
  if (inflight || tokens.status !== 'ready') return loadTokens({ force: true });
  const policy = await loadPolicy().catch(() => null);
  if (!policy || tokens.owner !== owner || policy.max_lifetime_days === tokens.max) return;
  tokens.max = policy.max_lifetime_days;
  return loadTokens({ force: true });
}

/** Tokens revoked or expired at once; another expiry (an edit, a grace period); events missed. */
const CHANGED = new Set(['token.revoked', 'token.updated', 'resync']);

/** Keep one person's tokens current until the returned function is called (the shell does this). */
export function followTokens(userId) {
  tokens.dismissed = stored();
  loadTokens();
  const stop = live.subscribe([`user:${userId}`, 'instance'], (ev) => {
    if (CHANGED.has(ev.kind)) loadTokens({ force: true });
    else if (ev.kind === 'settings.updated') followSettings();
  });
  let minutes = 0;
  const timer = setInterval(() => {
    moveOn();
    if (++minutes % REFRESH_MINUTES === 0) loadTokens({ force: true });
  }, MINUTE);
  return () => {
    stop();
    clearInterval(timer);
    show(null);
  };
}
