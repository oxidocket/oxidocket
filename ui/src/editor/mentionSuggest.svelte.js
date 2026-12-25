// SPDX-License-Identifier: MPL-2.0

// @mention suggestions for a text field, whichever kind it is: the rich
// surface and the Markdown source tell this what stands before the caret and
// put in what was picked. MentionList.svelte shows the result.
import { mentionAtCaret } from '../lib/mentions.js';
import { suggestMentions } from '../state/mentions.svelte.js';

export class MentionSuggest {
  /** @type {{ start: number, query: string, items: any[], active: number, searched?: boolean }|null} */
  current = $state(null);
  open = $derived(!!this.current?.items.length);
  /** Looked up, and nobody who can see the project matches what was typed. */
  nobody = $derived(!!this.current?.searched && !!this.current.query && !this.current.items.length);

  #project;
  #onpick;
  #lookup = null;
  #timer = null;

  /**
   * @param {{ id: string, project: () => string, onpick: (user: any, at: { start: number, query: string }) => void }} options
   *   `id`: of the listbox. No project: no suggestions.
   */
  constructor({ id, project, onpick }) {
    this.id = id;
    this.#project = project;
    this.#onpick = onpick;
  }

  /** What the field says about the list, for assistive technology. */
  get aria() {
    if (!this.#project()) return {};
    return {
      'aria-haspopup': 'listbox',
      'aria-autocomplete': 'list',
      ...(this.open ? { 'aria-controls': this.id, 'aria-activedescendant': `${this.id}-${this.current.active}` } : {}),
    };
  }

  close = () => {
    clearTimeout(this.#timer);
    this.#lookup?.abort();
    this.current = null;
  };

  /** Look at the text before the caret (null: nobody can be mentioned here). */
  check(before) {
    const project = this.#project();
    if (!project) return;
    const at = before === null ? null : mentionAtCaret(before, before.length);
    if (!at) return this.current && this.close();
    const was = this.current;
    if (was && was.start === at.start && was.query === at.query) return;
    this.current = { ...at, items: was?.start === at.start ? was.items : [], active: 0 };
    clearTimeout(this.#timer);
    this.#timer = setTimeout(async () => {
      this.#lookup?.abort();
      const ctrl = (this.#lookup = new AbortController());
      try {
        const items = await suggestMentions(project, at.query, { signal: ctrl.signal });
        if (this.current?.start === at.start && this.current.query === at.query) this.current = { ...this.current, items, active: 0, searched: true };
      } catch {
        /* aborted or failed: no suggestions */
      }
    }, 120);
  }

  pick(user) {
    const at = this.current;
    if (!at) return;
    this.close();
    this.#onpick(user, at);
  }

  /** Whether the list used the key. */
  key(e) {
    if (!this.open || e.isComposing) return false;
    const { items, active } = this.current;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') this.current.active = (active + (e.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length;
    else if ((e.key === 'Enter' && !e.metaKey && !e.ctrlKey) || e.key === 'Tab') this.pick(items[active]);
    else if (e.key === 'Escape') {
      e.stopPropagation();
      this.close();
    } else return false;
    e.preventDefault();
    return true;
  }
}
