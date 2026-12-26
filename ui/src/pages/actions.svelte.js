// SPDX-License-Identifier: MPL-2.0

// What you can do with a page, wherever it is listed: one menu for the tree,
// the outline and the page itself.
import { homeOf } from './home.svelte.js';
import { onForget } from '../lib/forget.js';
import { copyText } from '../lib/clipboard.js';
import { buildPath, pagesHref, permanentPath } from '../lib/pages/paths.js';
import { findPages } from '../lib/pages/tree.js';
import { writesPaused, WRITES_PAUSED } from '../state/instance.svelte.js';
import { currentProject } from '../state/issueUi.svelte.js';
import { nav, navigate } from '../state/nav.svelte.js';
import { projects } from '../state/projects.svelte.js';
import { toast } from '../state/toasts.svelte.js';
import { canWritePages, hasPages } from '../lib/projects.js';

/** @typedef {import('./home.svelte.js').Home} Home */

export const pageUi = $state({
  /** The page on the screen (its id), for the tree in the sidebar. @type {string|null} */ openId: null,
  /** The name of the personal space on the screen. @type {string|null} */ space: null,
  /** The paragraph an editor should open at. @type {null | import('../lib/pages/place.js').Place} */ place: null,
  /** The page the move dialog is about. @type {null | { id: string, title: string }} */ moving: null,
});

onForget(() => Object.assign(pageUi, { openId: null, space: null, place: null, moving: null }));

/** Start a new page. @param {Home} home @param {{ parent?: any, after?: any }} [at] the page to put it in, or after */
export const newPage = (home, { parent, after } = {}) => navigate(pagesHref(home.base, { view: 'new', parent: parent?.short_id, after: after?.short_id }));

/** What the pages in view belong to: a personal space or a project. @returns {import('../lib/pages/paths.js').Base | null} */
function baseInView() {
  if (nav.route?.name === 'page' && pageUi.space) return { space: pageUi.space };
  const project = currentProject();
  return project ? { project } : null;
}

/** Why a page can't be created in the project (or space) in view, or null when it can. */
export function newPageRefusal(key) {
  const base = key === undefined ? baseInView() : { project: key };
  if (base?.space) return homeOf(base)?.mayWrite ? null : `You can't write pages here: you can only read them.`;
  key = base?.project;
  const p = projects.items.find((x) => x.key === key);
  if (!p) return 'Open a project first: pages belong to one.';
  if (canWritePages(p)) return null;
  if (!hasPages(p)) return `Pages are off in ${p.name}.`;
  return p.is_archived ? `${p.name} is archived, so it takes no new pages.` : `You can't write pages in ${p.name}: you can only read them.`;
}

/** Create a page in the project or space in view (the shortcut and the palette): inside the open page, if there is one. */
export function createPageHere() {
  const refusal = writesPaused() ? WRITES_PAUSED : newPageRefusal();
  if (refusal) return void toast.info(refusal, { claim: true });
  const home = homeOf(baseInView());
  newPage(home, { parent: home.store.tree.byId.get(pageUi.openId) });
}

/** The palette is opening: have the pages of the project in view ready. */
export function loadPageCommands() {
  const base = baseInView();
  if (base?.space || (base && hasPages(projects.items.find((p) => p.key === base.project)))) homeOf(base)?.store.load();
}

/** Palette entries for pages of the project in view whose titles match. The search of all pages (search/palette.svelte.js) comes later and leaves these out. */
export function pageCommands(query) {
  const here = baseInView();
  const home = here && query.trim() ? homeOf(here) : null;
  if (!home) return [];
  const { store, base, name } = home;
  return findPages(store.tree, query, { limit: 20 }).map(({ node, line }) => ({
    id: `page-${node.id}`,
    pageId: node.id,
    title: node.title,
    group: 'Pages',
    icon: 'page',
    subtitle: line.length ? `in ${line.map((n) => n.title).join(' / ')}` : `Page in ${name}`,
    run: () => navigate(buildPath(base, [...line, node].map((n) => n.slug), node.short_id)),
  }));
}

export const copyLink = (page) => copyText(`${location.origin}${permanentPath(page.short_id)}`, `Copied a permanent link to ${page.title}`);

/**
 * @param {Home} home @param {any} page a page, or its entry in the tree
 * @param {{ href: string, rename?: () => void, trash: () => void }} here
 */
export function pageMenu(home, page, { href, rename, trash }) {
  const read = [
    { label: 'Copy permanent link', icon: 'link', onSelect: () => copyLink(page) },
    { label: 'History', icon: 'history', href: `${href}?view=history` },
  ];
  if (!home.canEdit) return read;
  return [
    { label: 'New page inside', icon: 'plus', onSelect: () => newPage(home, { parent: page }) },
    { label: 'New page after this', icon: 'plus', onSelect: () => newPage(home, { after: page }) },
    { separator: true },
    ...(rename ? [{ label: 'Rename', icon: 'pencil', shortcut: 'F2', onSelect: rename }] : []),
    { label: 'Move…', icon: 'arrow-right', onSelect: () => (pageUi.moving = { id: page.id, title: page.title }) },
    ...read,
    { separator: true },
    { label: 'Move to trash', icon: 'trash', danger: true, onSelect: trash },
  ];
}
