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

let sessionLoad = null;
/** Load the signed-in user; concurrent calls share one request. */
export function loadSession() {
  sessionLoad ??= (async () => {
    try {
      adopt(await api.get('/me', { auth: false }));
    } catch (e) {
      // 404: the server answered but has no /me (identity API not deployed); offer sign-in.
      session.status = e instanceof ApiError && [401, 403, 404].includes(e.status) ? 'anon' : 'unreachable';
    }
  })().finally(() => (sessionLoad = null));
  return sessionLoad;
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

// PUT replaces the whole object, so saves are serialised: one request in
// flight, and changes made meanwhile go out in a single follow-up PUT. Local
// state is the source of truth; responses never overwrite newer local edits.
let saving = null;
let dirty = false;

async function flushPrefs() {
  if (saving) {
    dirty = true;
    return saving;
  }
  saving = (async () => {
    do {
      dirty = false;
      try {
        await api.put('/me/preferences', $state.snapshot(session.prefs));
      } catch (e) {
        toast.error(`Preferences weren't saved: ${e.message}`);
        dirty = false;
      }
    } while (dirty && session.status === 'authed');
  })().finally(() => (saving = null));
  return saving;
}

/** Merge into the user's free-form preferences and save them. */
export function savePrefs(patch) {
  session.prefs = { ...session.prefs, ...patch };
  if (session.status !== 'authed') return Promise.resolve();
  return flushPrefs();
}

export function updateUser(me) {
  adopt({ preferences: session.prefs, ...me });
}

onThemePersist((pref) => savePrefs({ theme: pref, picked_theme: true }));

// A 401 on an authenticated call means the session ended (expired, revoked or
// signed out elsewhere). Drop to the sign-in screen, remembering where we were.
//
// The screen stays as it is: shell/ReauthDialog.svelte asks for the password
// in a modal, so unsaved work survives. Signing in as someone else goes
// through the sign-in page instead (endSession).
onUnauthorized(() => {
  if (session.status !== 'authed') return;
  session.expired = true;
});

/** Leave the expired session for the sign-in page (another account or SSO). */
export function endSession() {
  session.status = 'anon';
  session.user = null;
  session.prefs = {};
  session.expired = true;
}
