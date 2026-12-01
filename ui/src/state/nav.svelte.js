// Reactive router state. Components read `nav`; everything navigates via `navigate`.
import { createRouter } from '../lib/router.js';
import { routes } from '../routes.js';

export const nav = $state({
  path: '/',
  href: '/',
  /** @type {Record<string, string|undefined>} */ params: {},
  /** @type {Record<string, string>} */ query: {},
  /** @type {any} */ route: null,
});

/** Per-page details a screen learns after loading (e.g. a project name for the tab title). */
export const page = $state({ title: '', /** the project a screen belongs to, by name */ project: '' });

const router = createRouter(routes, {
  onChange: (loc) => {
    if (loc.path !== nav.path) page.title = page.project = '';
    Object.assign(nav, loc);
  },
});

/** @param {string} href @param {{ replace?: boolean, scroll?: boolean }} [opts] */
export const navigate = (href, opts) => router.navigate(href, opts);
export const startRouter = () => router.start();

/** Is `href` the current section? Used for nav highlighting. */
export const isActive = (href) => (href === '/' ? nav.path === '/' : nav.path === href || nav.path.startsWith(href + '/'));
