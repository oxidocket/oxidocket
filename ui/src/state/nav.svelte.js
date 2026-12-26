// SPDX-License-Identifier: MPL-2.0

// Reactive router state. Components read `nav`; everything navigates via `navigate`.
import { createRouter } from '../lib/router.js';
import { routes } from '../routes.js';

export const nav = $state({
  path: '/',
  href: '/',
  /** @type {Record<string, string|undefined>} */ params: {},
  /** @type {Record<string, string>} */ query: {},
  /** @type {any} */ route: null,
  /** Only the address changed, not the screen (`correctAddress`). */ corrected: false,
});

/** Per-page details a screen learns after loading (e.g. a project name for the tab title). */
export const page = $state({ title: '', /** the project a screen belongs to, by name */ project: '', /** and by key, where the address doesn't say */ projectKey: '', /** the name of the personal space it belongs to */ space: '', /** the screen found nothing (titled "Not found") */ missing: false, /** which of its views a screen shows, where the address may ask for another */ view: /** @type {string|null} */ (null) });

const router = createRouter(routes, {
  onChange: (loc) => {
    if (loc.path !== nav.path && !loc.corrected) Object.assign(page, { title: '', project: '', projectKey: '', space: '', missing: false, view: null });
    Object.assign(nav, loc);
  },
  guard: (href) => [...leaveGuards].every((may) => may(href)),
});

/** @param {string} href @param {{ replace?: boolean, scroll?: boolean, force?: boolean, backIf?: (from: string) => boolean }} [opts] */
export const navigate = (href, opts) => router.navigate(href, opts);
/** The path (and view) of what is shown changed: only the address bar follows. @param {string} to */
export const correctAddress = (to) => router.correct(to);
export const startRouter = () => router.start();
/** The text of a screen is in place: Back can settle where one was reading. */
export const contentReady = () => router.memory?.ready();
/** Whether Back is returning to a place on this screen, so nothing else should scroll. */
export const returningToPlace = () => !!router.memory?.holding();

const leaveGuards = new Set();
/**
 * A screen with unsaved edits vetoes leaving: `fn(href)` returns false to
 * stay (and asks the user); continue with `navigate(href, { force: true })`.
 * Returns a function that removes the guard.
 */
export function setLeaveGuard(fn) {
  leaveGuards.add(fn);
  return () => leaveGuards.delete(fn);
}

/** Is `href` the current section? Used for nav highlighting. */
export const isActive = (href) => (href === '/' ? nav.path === '/' : nav.path === href || nav.path.startsWith(href + '/'));
