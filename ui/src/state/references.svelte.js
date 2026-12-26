// SPDX-License-Identifier: MPL-2.0

// The pages, issues and files that the texts on the screen refer to, as they are now
// (GET /references). Lookups are batched and remembered for the session. What
// does not exist and what you may not see are both left out by the server, so
// they look the same here: nothing is known about them. Of files it only says
// which ones are there for you.
import { untrack } from 'svelte';
import { api, itemsOf, onAnswer } from '../lib/api.js';
import { onForget } from '../lib/forget.js';
import { onAccessLost } from './access.svelte.js';
import { issueStore } from './issues.svelte.js';

/** @typedef {{ issues?: Set<string>, pages?: Set<string>, files?: Set<string> }} Refs issue keys, short ids of pages, ids of files */

/** Something looked up this long ago (ms) is asked for again when a text refers to it. */
const FRESH = 30_000;
/** The same for a file that was not there: someone may just have put it into something you can read. */
const FRESH_GONE = 3_000;
const WAIT = 30;
/** The most the API takes of each. */
const MOST = 100;
/** Events come in bursts. */
const SETTLE = 400;

const KINDS = /** @type {const} */ (['issues', 'pages', 'files']);
/** What each `kind id` is, or null; and when we asked (0: there was no answer). @type {Map<string, { value: any, at: number }>} */
const known = new Map();
/** Moves on with every change to `known`. */
let rev = $state(0);
/** Also inside someone's effect, which must not run again for it. */
const moveOn = () => untrack(() => rev++);
/** What the texts on the screen refer to. @type {Set<Refs>} */
const shown = new Set();
/** @type {Set<string>} */ const queued = new Set();
/** @type {Set<string>} */ const asking = new Set();
let timer = null;

const nameOf = (kind, id) => `${kind} ${id}`;

onForget(() => {
  known.clear();
  queued.clear();
  asking.clear();
  moveOn();
});

function flushSoon(wait = WAIT) {
  timer ??= setTimeout(flush, wait);
}

async function flush() {
  timer = null;
  const names = [...queued];
  queued.clear();
  names.forEach((name) => asking.add(name));
  const wanted = (kind) => names.filter((n) => n.startsWith(`${kind} `)).map((n) => n.slice(kind.length + 1));
  const all = KINDS.map((kind) => [kind, wanted(kind)]);
  for (let i = 0; i < Math.max(...all.map(([, ids]) => ids.length)); i += MOST) {
    const part = Object.fromEntries(all.map(([kind, ids]) => [kind, ids.slice(i, i + MOST)]));
    const query = new URLSearchParams(KINDS.filter((k) => part[k].length).map((k) => [k, part[k].join(',')]));
    const at = Date.now();
    const found = await api.get(`/references?${query}`).catch(() => null);
    const byName = new Map([...(found?.issues ?? []).map((x) => [nameOf('issues', x.key), x]), ...(found?.pages ?? []).map((x) => [nameOf('pages', x.short_id), x]), ...(found?.files ?? part.files.filter((id) => !isGone(id))).map((id) => [nameOf('files', id), true])]);
    for (const name of KINDS.flatMap((k) => part[k].map((id) => nameOf(k, id)))) {
      asking.delete(name);
      // Without an answer, what we knew stays, and the next text asks again.
      // An answer that was overtaken by a newer one, or by your own change, is old.
      if (found && !(known.get(name)?.at > at)) known.set(name, { value: byName.get(name) ?? null, at });
      else if (!known.has(name)) known.set(name, { value: null, at: 0 });
    }
    moveOn();
  }
}

/** Ask for what is not known, or for all of it. */
function ask(refs, { again = false } = {}) {
  const now = Date.now();
  for (const kind of KINDS) {
    for (const id of refs[kind] ?? []) {
      const name = nameOf(kind, id);
      const fresh = kind === 'files' && untrack(() => isGone(id)) ? FRESH_GONE : FRESH;
      if (!again && (asking.has(name) || now - (known.get(name)?.at ?? -Infinity) < fresh)) continue;
      queued.add(name);
    }
  }
  if (queued.size) flushSoon(again ? SETTLE : WAIT);
}

/** Keep what a text refers to known for as long as it is on the screen. @param {Refs} refs @returns {() => void} the cleanup */
export function showRefs(refs) {
  shown.add(refs);
  ask(refs);
  return () => shown.delete(refs);
}

/** An issue by its key, if there is one for you (reactive). */
export const issueRef = (key) => (void rev, known.get(nameOf('issues', key))?.value ?? null);
/** A page by its short id, if there is one for you (reactive). @returns {import('../pages/cards.js').PageCard | null} */
export const pageRef = (id) => (void rev, known.get(nameOf('pages', id))?.value ?? null);
/** Whether a file is not there for you: hidden and deleted are the same. Without an answer it is not said (reactive). */
export const isGone = (id) => (void rev, known.get(nameOf('files', id))?.value === null && known.get(nameOf('files', id)).at > 0);
/**
 * What an answer says of the files of its texts, for all that show them: a
 * page, version, single ticket or comment has `attachments`, `{ id, available }`.
 * Only what is listed is known: the list can end early (`attachments_complete`
 * is false then), and lists of tickets have none.
 */
export function noteFiles(answer) {
  const said = [answer, ...itemsOf(answer)].flatMap((x) => (Array.isArray(x?.attachments) ? x.attachments : [])).filter((f) => f?.id);
  if (!said.length) return;
  for (const { id, available } of said) known.set(nameOf('files', id), { value: available === false ? null : true, at: Date.now() });
  moveOn();
}
onAnswer(noteFiles);
/** The server just said that a file is not there for you. */
export function fileLost(id) {
  known.set(nameOf('files', id), { value: null, at: Date.now() });
  moveOn();
}
/** Call `draw` whenever a file goes or comes back, for those who are not reactive. @returns {() => void} the cleanup */
export function watchFile(id, draw) {
  const hide = showRefs({ files: new Set([id]) });
  const stop = $effect.root(() => {
    $effect(() => {
      isGone(id);
      untrack(draw);
    });
  });
  return () => (hide(), stop());
}
/** Whether all of it was looked up (reactive). @param {Refs} refs */
export const refsKnown = (refs) => (void rev, KINDS.every((kind) => [...(refs[kind] ?? [])].every((id) => known.has(nameOf(kind, id)))));

/** Look again at what is on the screen. */
const again = (only = () => true) => {
  for (const refs of shown) {
    const some = Object.fromEntries(KINDS.map((kind) => [kind, new Set([...(refs[kind] ?? [])].filter((id) => only(kind, id)))]));
    ask(/** @type {Refs} */ (some), { again: true });
  }
};

/** A live event that the screen hears of: does it change something its texts refer to? */
export function refsHeard({ kind, data }) {
  if (['resync', 'revoked', 'project.updated', 'member.updated', 'status.updated'].includes(kind)) return again();
  if (kind.startsWith('issue.') || kind === 'board.card_moved') return again((k, id) => k === 'issues' && id === data?.key);
  // A page is told by its id; its place can change with the pages above it.
  if (kind.startsWith('page.') && !(kind === 'page.updated' && data?.fields?.every((f) => f === 'body'))) {
    const about = data?.page_id;
    again((k, id) => {
      const page = k === 'pages' && known.get(nameOf('pages', id))?.value;
      return k === 'pages' && (!page || page.id === about || page.ancestors.some((a) => a.id === about));
    });
  }
}

// Your own changes show at once, and those that lists and boards hear of.
issueStore.subscribe((_, issue) => {
  const name = issue && nameOf('issues', issue.key);
  const was = name && known.get(name)?.value;
  if (!was || (was.summary === issue.summary && was.status.name === issue.status.name && was.status.category === issue.status.category)) return;
  known.set(name, { value: { ...was, summary: issue.summary, status: issue.status }, at: Date.now() });
  moveOn();
});

$effect.root(() => onAccessLost(() => again()));

// What happened in other projects while nobody looked at this tab.
globalThis.document?.addEventListener('visibilitychange', () => {
  if (document.visibilityState === 'visible') for (const refs of shown) ask(refs);
});
