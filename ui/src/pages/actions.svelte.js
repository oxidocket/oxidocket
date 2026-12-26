// SPDX-License-Identifier: MPL-2.0

// What you can do with a page, wherever it is listed: one menu for the tree,
// the outline and the page itself.
import { projectHome } from './home.svelte.js';
import { copyText } from '../lib/clipboard.js';
import { buildPath, pagesHref, permanentPath } from '../lib/pages/paths.js';
import { findPages } from '../lib/pages/tree.js';
import { writesPaused, WRITES_PAUSED } from '../state/instance.svelte.js';
import { currentProject } from '../state/issueUi.svelte.js';
import { navigate } from '../state/nav.svelte.js';
import { projects } from '../state/projects.svelte.js';
import { toast } from '../state/toasts.svelte.js';
import { canWritePages, hasPages } from '../lib/projects.js';

/** @typedef {import('./home.svelte.js').Home} Home */

export const pageUi = $state({
  /** The page on the screen (its id), for the tree in the sidebar. @type {string|null} */ openId: null,
  /** The paragraph an editor should open at. @type {null | import('../lib/pages/place.js').Place} */ place: null,
  /** The page the move dialog is about. @type {null | { id: string, title: string }} */ moving: null,
});

/** Start a new page. @param {Home} home @param {{ parent?: any, after?: any }} [at] the page to put it in, or after */
export const newPage = (home, { parent, after } = {}) => navigate(pagesHref(home.base, { view: 'new', parent: parent?.short_id, after: after?.short_id }));

/** Why a page can't be created in the project in view, or null when it can. */
export function newPageRefusal(key = currentProject()) {
  const p = projects.items.find((x) => x.key === key);
  if (!p) return 'Open a project first: pages belong to one.';
  if (canWritePages(p)) return null;
  if (!hasPages(p)) return `Pages are off in ${p.name}.`;
  return p.is_archived ? `${p.name} is archived, so it takes no new pages.` : `You can't write pages in ${p.name}: you can only read them.`;
}

/** Create a page in the project in view (the shortcut and the palette): inside the open page, if there is one. */
export function createPageHere() {
  const key = currentProject();
  const refusal = writesPaused() ? WRITES_PAUSED : newPageRefusal(key);
  if (refusal) return void toast.info(refusal, { claim: true });
  const home = projectHome(key);
  newPage(home, { parent: home.store.tree.byId.get(pageUi.openId) });
}

/** The palette is opening: have the pages of the project in view ready. */
export function loadPageCommands() {
  const key = currentProject();
  if (key && hasPages(projects.items.find((p) => p.key === key))) projectHome(key).store.load();
}

/** Palette entries for pages of the project in view whose titles match. (Search over all pages comes with the search index.) */
export function pageCommands(query) {
  const key = currentProject();
  if (!key || !query.trim()) return [];
  const { store, base, name } = projectHome(key);
  return findPages(store.tree, query, { limit: 20 }).map(({ node, line }) => ({
    id: `page-${node.id}`,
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
