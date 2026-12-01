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

const router = createRouter(routes, { onChange: (loc) => Object.assign(nav, loc) });

/** @param {string} href @param {{ replace?: boolean }} [opts] */
export const navigate = (href, opts) => router.navigate(href, opts);
export const startRouter = () => router.start();

/** Is `href` the current section? Used for nav highlighting. */
export const isActive = (href) => (href === '/' ? nav.path === '/' : nav.path === href || nav.path.startsWith(href + '/'));
