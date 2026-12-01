// The signed-in user and their preferences.
import { api, ApiError, onUnauthorized } from '../lib/api.js';
import { adoptTheme, onThemePersist } from './theme.svelte.js';
import { toast } from './toasts.svelte.js';

export const session = $state({
  /** @type {'loading'|'anon'|'authed'|'unreachable'} */ status: 'loading',
  /** @type {any} */ user: null,
  /** @type {Record<string, any>} */ prefs: {},
  /** True when a signed-in session expired underneath the user. */
  expired: false,
});

function adopt(me) {
  const { preferences, ...user } = me;
  session.user = user;
  session.prefs = preferences ?? {};
  session.status = 'authed';
  session.expired = false;
  adoptTheme(session.prefs.theme ?? 'dark');
}

export async function loadSession() {
  try {
    adopt(await api.get('/me', { auth: false }));
  } catch (e) {
    session.status = e instanceof ApiError && (e.status === 401 || e.status === 403) ? 'anon' : 'unreachable';
  }
}

/**
 * @param {string} username
 * @param {string} password
 * @param {string|null} [ldapProvider] id of an LDAP provider, or null for local accounts
 */
export async function login(username, password, ldapProvider = null) {
  const path = ldapProvider ? `/auth/ldap/${encodeURIComponent(ldapProvider)}/login` : '/auth/login';
  await api.post(path, { username, password }, { auth: false });
  adopt(await api.get('/me'));
}

export async function logout() {
  try {
    await api.post('/auth/logout', undefined, { auth: false });
  } finally {
    session.status = 'anon';
    session.user = null;
    session.prefs = {};
  }
}

/** Merge into the user's free-form preferences and save them (PUT replaces the whole object). */
export async function savePrefs(patch) {
  const previous = session.prefs;
  session.prefs = { ...previous, ...patch };
  if (session.status !== 'authed') return;
  try {
    session.prefs = (await api.put('/me/preferences', session.prefs)) ?? session.prefs;
  } catch (e) {
    toast.error(`Preferences weren't saved: ${e.message}`);
  }
}

export function updateUser(me) {
  adopt({ preferences: session.prefs, ...me });
}

onThemePersist((pref) => savePrefs({ theme: pref }));

// A 401 on an authenticated call means the session ended (expired, revoked or
// signed out elsewhere). Drop to the sign-in screen, remembering where we were.
onUnauthorized(() => {
  if (session.status !== 'authed') return;
  session.status = 'anon';
  session.user = null;
  session.expired = true;
});
