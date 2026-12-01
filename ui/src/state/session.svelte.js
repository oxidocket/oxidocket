// The signed-in user and their preferences.
import { api, ApiError, onBeforeWrite, onIdentityChanged, onUnauthorized, setDisplayedUser } from '../lib/api.js';
import { setDraftOwner } from '../lib/drafts.js';
import { forgetExports, localStore } from '../lib/portability/jobs.js';
import { createSessionSync, noteSignedInUser } from '../lib/sessionSync.js';
import { adoptTheme, onThemePersist } from './theme.svelte.js';
import { toast } from './toasts.svelte.js';

export const session = $state({
  /** @type {'loading'|'anon'|'authed'|'unreachable'} */ status: 'loading',
  /** @type {any} */ user: null,
  /** @type {Record<string, any>} */ prefs: {},
  /** True when a signed-in session expired underneath the user. */
  expired: false,
  /** Another tab signed in as someone else: who the server now says we are. */
  /** @type {any} */ switchedTo: null,
});

const sync = typeof window === 'undefined' ? null : createSessionSync();
/** While we re-check who we are (another tab signed in or out), writes wait for it. */
let verifying = null;

function adopt(me) {
  const { preferences, ...user } = me;
  // Drafts belong to one person: a different user in this tab clears them.
  setDraftOwner(user.id);
  // The server refuses writes naming someone else (another tab switched accounts).
  setDisplayedUser(user.id);
  // A different person than this browser last showed (including sign-ins
  // that arrive as a page load, like SSO): other tabs must re-check.
  if (typeof window !== 'undefined' && noteSignedInUser(user.id)) sync?.announce('signin', user.id);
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
      // Signed in already: the session ended underneath us. Ask for the
      // password in place (shell/ReauthDialog) rather than leaving the page.
      if (session.status === 'authed' && e instanceof ApiError && e.status === 401) session.expired = true;
      // 404: the server answered but has no /me (identity API not deployed); offer sign-in.
      else session.status = e instanceof ApiError && [401, 403, 404].includes(e.status) ? 'anon' : 'unreachable';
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
  adopt(await api.get('/me', { auth: false }));
  sync?.announce('signin', session.user.id);
}

/**
 * Create an account (self-registration) and sign in as it.
 * @param {{ username: string, password: string, email?: string|null, display_name?: string|null }} body
 */
export async function signup(body) {
  await api.post('/auth/signup', body, { auth: false });
  adopt(await api.get('/me', { auth: false }));
  sync?.announce('signin', session.user.id);
}

/** After the forced change at sign-in: the account may use everything again. */
export function passwordChanged() {
  if (session.user) session.user = { ...session.user, must_change_password: false };
}

export async function logout() {
  try {
    await api.post('/auth/logout', undefined, { auth: false });
  } finally {
    forgetExports(localStore(), session.user?.id);
    session.status = 'anon';
    session.user = null;
    session.prefs = {};
    setDraftOwner(null);
    setDisplayedUser(null);
    sync?.announce('signout');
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
  // Someone else may sign in next in this tab: drafts go.
  setDraftOwner(null);
  setDisplayedUser(null);
}

/**
 * Who does the server say we are? Called when another tab signs in or out
 * and when this tab comes back into view. Writes wait until it answers; if
 * the account changed, they stay blocked and the page reloads as the new user.
 */
export function verifyIdentity() {
  if (session.status !== 'authed') return Promise.resolve();
  verifying ??= (async () => {
    try {
      const me = await api.get('/me', { auth: false });
      if (me.id !== session.user?.id) session.switchedTo = me;
    } catch (e) {
      if (e instanceof ApiError && e.status === 401) session.expired = true;
    }
  })().finally(() => (verifying = null));
  return verifying;
}

const switchedMessage = () =>
  session.switchedTo
    ? `This tab is no longer signed in as ${session.user?.display_name || session.user?.username}. Reload to continue as ${session.switchedTo.display_name || session.switchedTo.username}.`
    : null;
// Never write as someone other than the person this tab shows.
onBeforeWrite(() => (verifying ? verifying.then(switchedMessage) : switchedMessage()));
// The server caught a write from this tab naming the previous account: find
// out who we are now (shows "You're now signed in as ...").
onIdentityChanged(() => verifyIdentity());

if (typeof window !== 'undefined') {
  sync?.listen(() => verifyIdentity());
  document.addEventListener('visibilitychange', () => document.visibilityState === 'visible' && verifyIdentity());
}
