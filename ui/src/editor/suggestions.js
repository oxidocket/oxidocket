// SPDX-License-Identifier: MPL-2.0

// What can be picked while writing: people after `@`, pages and issues after
// `[[`, and issues while a key is typed. Each kind says where it starts, looks
// up what fits, and writes what was picked as ordinary Markdown.
import { api } from '../lib/api.js';
import { linkTo } from '../lib/asMarkdown.js';
import { mentionAtCaret } from '../lib/mentions.js';
import { shortIdIn } from '../lib/pages/paths.js';
import { titleOf } from '../pages/cards.js';
import { loadViewed } from '../search/recent.js';
import { issueStore } from '../state/issues.svelte.js';
import { suggestMentions } from '../state/mentions.svelte.js';
import { nav } from '../state/nav.svelte.js';
import { projects } from '../state/projects.svelte.js';

/**
 * @typedef {{ start: number, query: string }} At where it starts in the text before the caret, and what was typed after the sign
 * @typedef {{ id: string, user?: any, page?: import('../pages/cards.js').PageCard, issue?: any }} Item
 * @typedef {{ text: string, href?: string }} Picked `text` is not Markdown yet
 * @typedef {{
 *   id: string, name: string, one: string, many: string, none: string,
 *   at: (before: string) => At | null,
 *   look: (query: string) => Promise<Item[]>,
 *   write: (item: Item) => Picked,
 *   isWhole?: (query: string) => boolean,
 *   sure?: boolean,
 * }} Source
 *   `none`: said when nothing fits, if anything. `sure`: its sign means nothing else, so it says that it is looking, and Enter waits for the answer. `isWhole`: this may be all there is to write, so nothing is marked until someone chooses.
 */

const MOST = 8;
/** Longer is prose. */
const LONGEST = 60;

/** @param {() => string} project the people who can see it @returns {Source} */
const people = (project) => ({
  id: 'people',
  name: 'People to mention',
  one: 'person',
  many: 'people',
  none: 'No one by that name can see this project',
  at: (before) => (project() ? mentionAtCaret(before, before.length) : null),
  look: async (query) => (await suggestMentions(project(), query)).map((user) => ({ id: user.id, user })),
  write: ({ user }) => ({ text: `@${user.username}` }),
});

/** @param {() => ReturnType<typeof loadViewed>} viewed @returns {Source} */
const pages = (viewed) => ({
  id: 'pages',
  name: 'Pages and issues to link to',
  one: 'page or issue',
  many: 'pages and issues',
  none: 'No page or issue by that name',
  sure: true,
  at(before) {
    const start = before.lastIndexOf('[[');
    const query = before.slice(start + 2);
    return start < 0 || query.length > LONGEST || /^\s|[[\]\n]/.test(query) ? null : { start, query };
  },
  async look(query) {
    const q = query.trim();
    // Few link a page to itself.
    const here = shortIdIn(nav.path ?? '');
    const isHere = (i) => !!here && i.page?.short_id === here;
    const listed = (items) => [...items.filter((i) => !isHere(i)), ...items.filter(isHere)].slice(0, MOST).map((i) => ({ ...i, id: (i.page ?? i.issue).id }));
    // Too little to search for: what you had open last.
    if (q.length < 2) return listed((await viewed()).filter(({ page, issue }) => (page ? page.title : `${issue.key} ${issue.summary}`).toLowerCase().includes(q.toLowerCase())));
    const { pages: found, issues } = await api.get(`/search?q=${encodeURIComponent(q)}&limit=${MOST}&kinds=pages,issues`);
    return listed([...found.slice(0, MOST - Math.min(3, issues.length)), ...issues]);
  },
  write: ({ page, issue }) => (page ? { text: titleOf(page), href: `/p/${page.short_id}` } : { text: issue.key }),
});

const TYPING_KEY = /(?<![A-Za-z0-9_/-])([A-Z][A-Z0-9]{1,9})-(\d{0,8})$/;

/** @param {() => ReturnType<typeof loadViewed>} viewed @returns {Source} */
const issues = (viewed) => ({
  id: 'issues',
  name: 'Issues',
  one: 'issue',
  many: 'issues',
  none: '',
  isWhole: (query) => !query.endsWith('-'),
  at(before) {
    const m = TYPING_KEY.exec(before);
    // `UTF-8` is no key of yours.
    return m && projects.items.some((p) => p.key === m[1]) ? { start: m.index, query: m[0] } : null;
  },
  async look(query) {
    const [key, digits] = query.split('-');
    if (digits.startsWith('0')) return [];
    const mine = (i) => i.key.startsWith(query);
    const seen = [...(await viewed()).map((v) => v.issue).filter((i) => i && mine(i)), ...issueStore.known(mine)];
    // Every number that starts like this one, as far as one request goes.
    const n = Number(digits);
    const numbers = digits ? [n, ...Array.from({ length: 10 }, (_, i) => 10 * n + i), ...Array.from({ length: 89 }, (_, i) => 100 * n + i)] : [];
    const found = numbers.length ? (await api.get(`/references?issues=${numbers.map((i) => `${key}-${i}`).join(',')}`)).issues : [];
    const byKey = new Map([...seen, ...found].map((issue) => [issue.key, issue]));
    byKey.delete(query);
    return [...byKey.values()].slice(0, MOST).map((issue) => ({ id: issue.key, issue }));
  },
  write: ({ issue }) => ({ text: issue.key }),
});

/** For one editor. @param {() => string} project */
export function sourcesFor(project) {
  /** Asked for once. */
  let asked = null;
  const viewed = () => (asked ??= loadViewed(20).catch(() => ((asked = null), [])));
  return [people(project), pages(viewed), issues(viewed)];
}

/** What was picked, as Markdown. @param {Picked} picked */
export const markdownOf = ({ text, href }) => (href ? linkTo(text, href) : text);

/**
 * Put `markdown` in for what stands before the caret from `start`, with a space
 * after it unless a space or punctuation follows; and where the caret goes.
 */
export function putIn(value, start, caret, markdown) {
  const rest = value.slice(caret);
  const spaced = /^\s/.test(rest);
  const insert = markdown + (spaced || /^[.,;:!?)\]}'"]/.test(rest) ? '' : ' ');
  return { value: value.slice(0, start) + insert + rest, caret: start + insert.length + (spaced ? 1 : 0) };
}
