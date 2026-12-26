// SPDX-License-Identifier: MPL-2.0

// Suggestions while writing (suggestions.js), whichever kind of field it is:
// the rich surface and the Markdown source tell this what stands before the
// caret and put in what was picked. SuggestList.svelte shows the result.
import { Lookup } from '../search/lookup.svelte.js';
import { sourcesFor } from './suggestions.js';

/** After the last key (ms). */
const PAUSE = 120;
/** Longer (ms), and we say that we are looking. */
const SLOW = 400;

const NOTHING = { query: null, items: [] };

/**
 * What happened before the caret: `insert` and `delete` as someone types;
 * `change` by anything else (a paste, undo, a button); `caret`: it only moved.
 * @typedef {'insert' | 'delete' | 'change' | 'caret'} How
 */

export class Suggest {
  /** What is being written, and which of the items is marked (-1: none). @type {(import('./suggestions.js').At & { source: import('./suggestions.js').Source, active: number }) | null} */
  current = $state.raw(null);
  /** The last answer for it, perhaps from before the last letters. @type {{ query: string|null, items: import('./suggestions.js').Item[], failed?: boolean }} */
  #found = $state.raw(NOTHING);
  items = $derived(this.current ? this.#found.items : []);
  open = $derived(this.items.length > 0);
  /** Nothing is listed yet, and something will be. */
  #looking = $derived(!!this.current?.source.sure && !this.#isFresh() && !this.open);
  #slow = $state(false);
  /** What to say while nothing is listed. */
  says = $derived.by(() => {
    if (!this.current || this.open) return '';
    if (!this.#isFresh()) return this.#looking && this.#slow ? 'Looking…' : '';
    if (this.#found.failed) return this.current.source.sure ? 'The search didn’t work' : '';
    return this.current.query && this.current.source.none;
  });

  #sources;
  #lookups;
  #onpick;
  #onclose;
  #timer = null;
  #slowTimer = null;
  /** Enter came before the answer. */
  #eager = false;
  /** Closed with Escape: it stays so for this one. */
  #dismissed = '';
  /** Where the caret was at the last look: in the text, and in what could be picked for, if anything. */
  #at = -1;
  #place = '';
  #before = '';

  /**
   * @param {{ id: string, project: () => string, onpick: (picked: import('./suggestions.js').Picked, at: { start: number, length: number }) => void,
   *   onclose?: (at: { query: string, length: number }) => void }} options
   *   `id`: of the listbox. No project: no people. `length`: of what is replaced, up to the caret. `onclose`: with Escape.
   */
  constructor({ id, project, onpick, onclose }) {
    this.id = id;
    this.#sources = sourcesFor(project);
    this.#onpick = onpick;
    this.#onclose = onclose;
    this.#lookups = new Map(this.#sources.map((s) => [s, new Lookup(s.look)]));
  }

  #isFresh() {
    return this.current?.query === this.#found.query;
  }

  /** How wide the list may get (px). */
  get room() {
    return this.current?.source.id === 'people' ? 240 : 440;
  }

  /** What the field says about the list, for assistive technology. */
  get aria() {
    return {
      'aria-haspopup': 'listbox',
      'aria-autocomplete': 'list',
      ...(this.open ? { 'aria-controls': this.id, 'aria-activedescendant': this.current.active < 0 ? undefined : `${this.id}-${this.current.active}` } : {}),
    };
  }

  close = () => {
    clearTimeout(this.#timer);
    clearTimeout(this.#slowTimer);
    this.#eager = this.#slow = false;
    this.current = null;
    this.#found = NOTHING;
  };

  /**
   * Look at the text before the caret (null: nothing can be picked here). The
   * list has the arrow keys and Enter while it is open, so only typing opens it.
   * @param {string | null} before @param {How} [how]
   * @param {{ at?: number, after?: string }} [caret] where it is in the whole text, and what follows it
   */
  check(before, how = 'insert', { at: caret = before?.length ?? -1, after = '' } = {}) {
    let at = null;
    const source = before === null ? null : this.#sources.find((s) => (at = s.at(before)));
    const place = source ? `${source.id} ${at.start}` : '';
    const wasThere = place === this.#place;
    const stood = caret === this.#at && before === this.#before;
    // A new paragraph, a list: the words before the caret are the same.
    if (how !== 'caret' && before === this.#before) how = 'change';
    [this.#at, this.#place, this.#before] = [caret, place, before];
    if (place !== this.#dismissed) this.#dismissed = '';
    if (!source || this.#dismissed) return this.current && this.close();
    const was = this.current;
    if (how === 'caret') return stood || this.close();
    const same = was?.source === source && was.start === at.start;
    if (same && was.query === at.query) return;
    if (!same && how === 'change') return was && this.close();
    // Back at the end of a word that was there, or in the middle of one.
    if (!same && ((how === 'delete' && !wasThere) || (wasThere && /^[\p{L}\p{N}_]/u.test(after)))) return was && this.close();
    if (!same) {
      this.close();
      this.#slowTimer = setTimeout(() => (this.#slow = true), SLOW);
    }
    this.#eager = false;
    this.current = { ...at, source, active: source.isWhole?.(at.query) ? -1 : 0, length: before.length - at.start };
    clearTimeout(this.#timer);
    this.#timer = setTimeout(() => this.#look(source, at), PAUSE);
  }

  // One at a time, and the newest waits: see Lookup.
  async #look(source, at) {
    const items = await this.#lookups.get(source).get(at.query);
    if (this.current?.source !== source || this.current.start !== at.start || this.current.query !== at.query) return;
    this.#found = { query: at.query, items: items ?? [], failed: !items };
    if (this.#eager && items?.length) this.pick(items[0]);
    this.#eager = false;
  }

  pick(item) {
    const at = this.current;
    if (!at) return;
    this.close();
    this.#onpick(at.source.write(item), { start: at.start, length: at.length });
  }

  /** Whether the list used the key. */
  key(e) {
    // 229: it belongs to the input method; WebKit has ended the composition by then.
    if (e.isComposing || e.keyCode === 229 || !(this.open || (this.#looking && ['Enter', 'Escape'].includes(e.key)))) return false;
    const { active, source } = this.current;
    const { items } = this;
    const to = { ArrowDown: active + 1, ArrowUp: active < 1 ? items.length - 1 : active - 1 }[e.key];
    if (to !== undefined) this.current = { ...this.current, active: to % items.length };
    else if ((e.key === 'Enter' && !e.metaKey && !e.ctrlKey) || e.key === 'Tab') {
      if (active < 0) return this.close(), false;
      if (this.#isFresh()) this.pick(items[active]);
      // What is listed is for fewer letters: the best of the right ones, in a moment.
      else this.#eager = true;
    } else if (e.key === 'Escape') {
      e.stopPropagation();
      this.#dismissed = `${source.id} ${this.current.start}`;
      const at = this.current;
      this.close();
      this.#onclose?.(at);
    } else return false;
    e.preventDefault();
    return true;
  }
}
