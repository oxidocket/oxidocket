// SPDX-License-Identifier: MPL-2.0

// The page a screen shows: found by its address, then followed wherever it
// goes. Its address holds the names of the pages above it, so changes to those
// matter as much as changes to the page itself.
import { api } from '../lib/api.js';
import { samePath, shortIdIn } from '../lib/pages/paths.js';
import { createRetry } from '../lib/retry.js';
import { stripBidi } from '../lib/text.js';
import { correctAddress } from './nav.svelte.js';

const decoded = (path) => {
  try {
    return decodeURIComponent(path);
  } catch {
    return path;
  }
};
// The server reads both; decoded, a path is encoded only once here.
const resolveUrl = (path) => `/pages/resolve?path=${encodeURIComponent(decoded(path))}`;
const cleanTitle = (p) => ({ ...p, title: stripBidi(p.title) });

export class OpenPage {
  page = $state.raw(null);
  /** `missing`: not there, or not for you, which look the same. `deleted` and `noaccess`: it was open, and went away.
   * @type {'idle'|'loading'|'ready'|'missing'|'off'|'error'|'deleted'|'noaccess'} */
  status = $state('idle');
  error = $state('');
  /** Who deleted it (a user id), when we know. */
  by = $state(/** @type {string|null} */ (null));
  /** What is shown may be out of date: asking again keeps failing. */
  stale = $state(false);
  #asked = 0;
  #gone = /** @type {'deleted'|'noaccess'} */ ('noaccess');
  #retry = createRetry(() => this.refresh(this.#gone), (on) => (this.stale = on));

  /** Open the page at a path. */
  async load(path) {
    // Also by a name it had before: it is followed, so what we have is current.
    if (this.status === 'ready' && shortIdIn(path) === this.page.short_id) return this.#correct();
    this.stop();
    this.page = null;
    this.status = 'loading';
    this.by = null;
    await this.#ask(resolveUrl(path), 'missing');
  }

  /** Ask again for the page that is open. @param {'deleted'|'noaccess'} gone what it means if it is not there any more */
  refresh(gone = 'noaccess') {
    this.#gone = gone;
    return this.page ? this.#ask(`/pages/${this.page.id}`, gone) : Promise.resolve();
  }

  /** A page that went away may be back: nothing tells us. What is shown stays until there is an answer. */
  recheck(path) {
    if (['missing', 'deleted', 'noaccess'].includes(this.status)) return this.#ask(resolveUrl(path), /** @type {any} */ (this.status));
  }

  async #ask(url, gone) {
    const mine = ++this.#asked;
    try {
      const page = await api.get(url);
      if (mine !== this.#asked) return;
      // Asked before a save of ours, and answered after it. The same version may have moved.
      if (this.#shows(page) && page.version < this.page.version) return this.#retry.worked();
      this.#show(page);
    } catch (e) {
      if (mine !== this.#asked) return;
      if (e?.status === 404) {
        this.stop();
        this.status = e.problem?.type === 'pages_disabled' ? 'off' : gone;
        this.page = null;
      } else if (this.status !== 'ready') {
        this.status = 'error';
        this.error = e?.message ?? '';
      } else this.#retry.failed(e);
    }
  }

  #shows = (page) => this.status === 'ready' && this.page.id === page.id;

  /**
   * Show what a save of ours returned, unless there is something newer. That
   * is anything asked for since the save (its version was there by then), also
   * the same version: a move keeps it.
   */
  adopt(page) {
    // A page on its way may be newer still, so that goes on.
    if (!this.#shows(page)) this.#asked++;
    else if (page.version <= this.page.version) return;
    this.#show(page);
  }
  #show(page) {
    this.page = { ...cleanTitle(page), ancestors: page.ancestors.map(cleanTitle) };
    this.status = 'ready';
    this.#retry.worked();
    this.#correct();
  }
  #correct() {
    if (!samePath(location.pathname, this.page.path)) correctAddress(this.page.path);
  }

  /** Nobody looks at it any more. */
  stop() {
    this.#asked++;
    this.#retry.stop();
    this.stale = false;
  }

  /** A live event of the page's project. */
  receive({ kind, data }) {
    const { page } = this;
    if (!page) return;
    if (kind === 'resync' || kind === 'revoked' || kind === 'project.updated') return this.refresh();
    const own = data?.page_id === page.id;
    if (!own && !page.ancestors.some((a) => a.id === data?.page_id)) return;
    switch (kind) {
      case 'page.updated':
        // Our own save, or a change to the text of a page above.
        if (own ? data.version <= page.version && !data.fields.includes('slug') : data.fields.every((f) => f === 'body')) return;
        return this.refresh();
      case 'page.deleted':
        this.by = data.actor_id ?? null;
        return this.refresh('deleted');
      case 'page.moved':
      case 'page.restored':
        return this.refresh();
      default:
    }
  }
}
