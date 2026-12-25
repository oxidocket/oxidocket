// SPDX-License-Identifier: MPL-2.0

// The page a screen shows: found by its address, then followed wherever it
// goes. Its address holds the names of the pages above it, so changes to those
// matter as much as changes to the page itself.
import { api } from '../lib/api.js';
import { samePath } from '../lib/pages/paths.js';
import { stripBidi } from '../lib/text.js';
import { correctAddress } from './nav.svelte.js';

const decoded = (path) => {
  try {
    return decodeURIComponent(path);
  } catch {
    return path;
  }
};
const cleanTitle = (p) => ({ ...p, title: stripBidi(p.title) });

export class OpenPage {
  page = $state.raw(null);
  /** `missing`: not there, or not for you, which look the same. `deleted` and `noaccess`: it was open, and went away.
   * @type {'idle'|'loading'|'ready'|'missing'|'off'|'error'|'deleted'|'noaccess'} */
  status = $state('idle');
  error = $state('');
  /** Who deleted it (a user id), when we know. */
  by = $state(/** @type {string|null} */ (null));
  #asked = 0;

  /** Open the page at a path. */
  async load(path) {
    if (this.status === 'ready' && samePath(path, this.page.path)) return;
    this.page = null;
    this.status = 'loading';
    this.by = null;
    // The server reads both; decoded, a path is encoded only once here.
    await this.#ask(`/pages/resolve?path=${encodeURIComponent(decoded(path))}`, 'missing');
  }

  /** Ask again for the page that is open. @param {'deleted'|'noaccess'} gone what it means if it is not there any more */
  refresh(gone = 'noaccess') {
    return this.page ? this.#ask(`/pages/${this.page.id}`, gone) : Promise.resolve();
  }

  async #ask(url, gone) {
    const mine = ++this.#asked;
    try {
      const page = await api.get(url);
      if (mine === this.#asked) this.adopt(page);
    } catch (e) {
      if (mine !== this.#asked) return;
      if (e?.status === 404) {
        this.status = e.problem?.type === 'pages_disabled' ? 'off' : gone;
        this.page = null;
      } else if (this.status !== 'ready') {
        this.status = 'error';
        this.error = e?.message ?? '';
      }
    }
  }

  /** Show this state of the page (what a save or a move returned). */
  adopt(page) {
    // Answers asked for before this one are older.
    this.#asked++;
    this.page = { ...cleanTitle(page), ancestors: page.ancestors.map(cleanTitle) };
    this.status = 'ready';
    if (!samePath(location.pathname, page.path)) correctAddress(page.path);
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
