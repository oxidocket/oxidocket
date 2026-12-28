// SPDX-License-Identifier: MPL-2.0

// The pages and issues that the texts on the screen refer to, as they are now
// (GET /references). Lookups are batched and remembered for the session. What
// does not exist and what you may not see are both left out by the server, so
// they look the same here: nothing is known about them.
//
// Files are not looked up: the answer that brings a text says which of its files
// are not there for you.
import { untrack } from 'svelte';
import { api, itemsOf, onAnswer } from '../lib/api.js';
import { onForget } from '../lib/forget.js';
import { onAccessLost } from './access.svelte.js';
import { issueStore } from './issues.svelte.js';

/** @typedef {{ issues: Set<string>, pages: Set<string> }} Refs issue keys and short ids of pages */

/** Something looked up this long ago (ms) is asked for again when a text refers to it. */
const FRESH = 30_000;
const WAIT = 30;
/** The most the API takes of each. */
const MOST = 100;
/** Events come in bursts. */
const SETTLE = 400;

const KINDS = /** @type {const} */ (['issues', 'pages']);
/** What each `kind id` is, or null; and when we asked. @type {Map<string, { value: any, at: number }>} */
const known = new Map();
/** The files that are not there for you, by id. @type {Set<string>} */
const gone = new Set();
/** Moves on with every change to `known` or `gone`. */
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
  gone.clear();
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
  const [issues, pages] = KINDS.map(wanted);
  for (let i = 0; i < Math.max(issues.length, pages.length); i += MOST) {
    const part = { issues: issues.slice(i, i + MOST), pages: pages.slice(i, i + MOST) };
    const query = new URLSearchParams(KINDS.filter((k) => part[k].length).map((k) => [k, part[k].join(',')]));
    const at = Date.now();
    const found = await api.get(`/references?${query}`).catch(() => null);
    const byName = new Map([...(found?.issues ?? []).map((x) => [nameOf('issues', x.key), x]), ...(found?.pages ?? []).map((x) => [nameOf('pages', x.short_id), x])]);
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
    for (const id of refs[kind]) {
      const name = nameOf(kind, id);
      if (!again && (asking.has(name) || now - (known.get(name)?.at ?? -Infinity) < FRESH)) continue;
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
/** Whether a file is not there for you: hidden and deleted are the same. One that nobody spoke of counts as there (reactive). */
export const isGone = (id) => (void rev, gone.has(id));
/**
 * What an answer says of the files of its texts, for all that show them: a
 * page, version, single ticket or comment has `attachments`, `{ id, available }`.
 * Only what is listed is known: the list can end early (`attachments_complete`
 * is false then), and lists of tickets have none.
 */
export function noteFiles(answer) {
  const said = [answer, ...itemsOf(answer)].flatMap((x) => (Array.isArray(x?.attachments) ? x.attachments : [])).filter((f) => f?.id);
  if (!said.length) return;
  for (const { id, available } of said) {
    if (available === false) gone.add(id);
    else gone.delete(id);
  }
  moveOn();
}
onAnswer(noteFiles);
/** The server just said that a file is not there for you. */
export function fileLost(id) {
  gone.add(id);
  moveOn();
}
/** Call `draw` now and whenever a file goes or comes back, for those who are not reactive. @returns {() => void} the cleanup */
export const watchFile = (id, draw) =>
  $effect.root(() => {
    $effect(() => {
      isGone(id);
      untrack(draw);
    });
  });
/** Whether all of it was looked up (reactive). @param {Refs} refs */
export const refsKnown = (refs) => (void rev, KINDS.every((kind) => [...refs[kind]].every((id) => known.has(nameOf(kind, id)))));

/** Look again at what is on the screen. */
const again = (only = () => true) => {
  for (const refs of shown) {
    const some = Object.fromEntries(KINDS.map((kind) => [kind, new Set([...refs[kind]].filter((id) => only(kind, id)))]));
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
