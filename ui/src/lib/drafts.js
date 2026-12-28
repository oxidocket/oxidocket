// SPDX-License-Identifier: MPL-2.0

// Unsaved Markdown (descriptions, comments) survives a reload, a lost session
// or a lost connection: it is kept in sessionStorage per user, issue and
// field until it is saved or discarded.
//
// Drafts belong to one person. They are cleared on sign-out and whenever a
// different user signs in to the tab, so nobody ever sees someone else's
// unsent text. When a session ends by itself they wait for their owner
// (session.svelte.js calls setDraftOwner / parkDrafts).

/** Said when a save is done and writing went on meanwhile. */
export const STILL_UNSAVED = 'What you wrote since then is not saved yet.';

const PREFIX = 'oxidocket.draft.';
/** Other things that are kept for the person, not a text that waits to be saved. */
const KEPT = 'oxidocket.kept.';
const OWNER = 'oxidocket.draftOwner';
let owner = null;

const key = (issueKey, field) => `${PREFIX}${owner}.${String(issueKey).toUpperCase()}.${field}`;

function storage() {
  try {
    return globalThis.sessionStorage ?? null;
  } catch {
    return null;
  }
}

/** The names of the stored entries with this beginning. */
function stored(prefix) {
  const s = storage();
  return Array.from({ length: s?.length ?? 0 }, (_, i) => s.key(i)).filter((k) => k?.startsWith(prefix));
}

/** Whether anything unsaved is kept in this tab, for any screen. */
export function hasDrafts() {
  try {
    return !!owner && stored(`${PREFIX}${owner}.`).some((k) => !k.endsWith(baseField('')));
  } catch {
    return false;
  }
}

/** The fields of an issue that have a draft. @returns {string[]} */
export function draftFields(issueKey) {
  try {
    const start = key(issueKey, '');
    return owner ? stored(start).map((k) => k.slice(start.length)).filter((f) => !f.endsWith(baseField(''))).sort((a, b) => b.localeCompare(a)) : [];
  } catch {
    return [];
  }
}

/** The text of a field, as `KeptDraft` shows it. @returns {{ title: string, body: string } | null} */
export function keptText(issueKey, field) {
  const body = loadDraft(issueKey, field);
  return body === null ? null : { title: '', body };
}

/** Remove every draft in this tab and what else is kept for the person (sign-out, account switch). */
export function clearAllDrafts() {
  try {
    [...stored(PREFIX), ...stored(KEPT)].forEach((k) => storage()?.removeItem(k));
  } catch {
    /* nothing stored */
  }
}

/**
 * The signed-in user (null when signed out). Another user than the one the
 * drafts were written by clears them; the same user (re-authentication)
 * keeps them.
 */
export function setDraftOwner(userId) {
  try {
    const previous = storage()?.getItem(OWNER);
    if (previous && previous !== userId) clearAllDrafts();
    if (userId) storage()?.setItem(OWNER, userId);
    else storage()?.removeItem(OWNER);
  } catch {
    /* storage unavailable */
  }
  owner = userId ?? null;
}

/**
 * A session ended by itself: nobody is signed on, so nobody has drafts now.
 * They stay in the tab for the one who wrote them, until `setDraftOwner` hears
 * who signs on, perhaps after the page was loaded anew.
 */
export function parkDrafts() {
  owner = null;
}

const watchers = new Set();
/** Hear of every change to a draft: a late answer clears one under those who show it. Returns the cleanup. */
export function watchDrafts(fn) {
  watchers.add(fn);
  return () => watchers.delete(fn);
}

export function saveDraft(issueKey, field, text) {
  if (!owner) return;
  try {
    if (text?.trim()) storage()?.setItem(key(issueKey, field), text);
    else storage()?.removeItem(key(issueKey, field));
  } catch {
    /* storage unavailable: drafts just won't survive */
  }
  watchers.forEach((fn) => fn());
}

/** @returns {string|null} */
export function loadDraft(issueKey, field) {
  if (!owner) return null;
  try {
    return storage()?.getItem(key(issueKey, field)) ?? null;
  } catch {
    return null;
  }
}

export const clearDraft = (issueKey, field) => saveDraft(issueKey, field, '');

// A new text that was sent and has no answer (yet): `{ text, since }`, with the
// time of the server. Nobody knows whether it arrived, also after a reload.
export const noteSent = (issueKey, field, sent) => saveDraft(issueKey, baseField(field), JSON.stringify(sent));
export const clearSent = (issueKey, field) => clearDraft(issueKey, baseField(field));
/** @returns {{ text: string, since: number } | null} */
export const loadSent = (issueKey, field) => JSON.parse(loadDraft(issueKey, baseField(field)) ?? 'null');

/**
 * `sent` was saved, and more was written meanwhile: what is left to send, if
 * it only follows it. A text that changed in other ways stays whole.
 */
export function restAfter(sent, now) {
  const start = sent.trimEnd();
  if (now.trimEnd() === start) return '';
  return now.startsWith(start) && /^\s/.test(now.slice(start.length)) ? now.slice(start.length).trimStart() : now;
}

/**
 * Keep something for the person in this tab, also over a reload, and no longer
 * than drafts: the next person never sees it. Null removes it.
 */
export function keepForPerson(name, text) {
  if (!owner) return;
  try {
    if (text === null) storage()?.removeItem(KEPT + name);
    else storage()?.setItem(KEPT + name, text);
  } catch {
    /* storage unavailable: it just won't survive */
  }
}

/** @returns {string|null} */
export function keptForPerson(name) {
  try {
    return owner ? (storage()?.getItem(KEPT + name) ?? null) : null;
  } catch {
    return null;
  }
}

// A draft that remembers the version it was based on (`{ updatedAt, text }`),
// so a restored draft can still detect changes made since it started.
const baseField = (field) => `${field}-base`;

export function saveBasedDraft(issueKey, field, text, base) {
  saveDraft(issueKey, field, text);
  saveDraft(issueKey, baseField(field), JSON.stringify(base));
}

/** @returns {{ text: string, base: { updatedAt: string, text: string } } | null} */
export function loadBasedDraft(issueKey, field) {
  const text = loadDraft(issueKey, field);
  try {
    const base = JSON.parse(loadDraft(issueKey, baseField(field)) ?? 'null');
    return text !== null && base ? { text, base } : null;
  } catch {
    return null;
  }
}

export function clearBasedDraft(issueKey, field) {
  clearDraft(issueKey, field);
  clearDraft(issueKey, baseField(field));
}
