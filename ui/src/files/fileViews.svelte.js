// SPDX-License-Identifier: MPL-2.0

// Puts what belongs to the files of a text into it: sizes and previews. The
// text itself is plain HTML from lib/markdown.js, or a block of the editor.
import { mount, unmount } from 'svelte';
import FileView from './FileView.svelte';

/**
 * Show the file in `host`.
 * @param {HTMLElement} host its block: `.md-file`
 * @param {{ card: HTMLElement, id: string, label: string, preview: boolean }} file
 */
export function showFile(host, file) {
  const props = $state({ host, ...file });
  const holder = document.createElement('div');
  holder.className = 'md-file-view';
  host.append(holder);
  const app = mount(FileView, { target: holder, props });
  return {
    /** Go on in another block, for the same file. */
    move(to, card) {
      to.append(holder);
      Object.assign(props, { host: to, card });
    },
    destroy() {
      unmount(app);
      holder.remove();
    },
  };
}

const ID = /\/attachments\/([\da-f-]{36})\/content$/i;

/**
 * The files of a rendered text. The text is drawn anew when it changes, but a
 * document that someone is reading stays open: the first block for a file goes
 * on where the first one was, and so on.
 */
export function fileViews() {
  let views = new Map();
  // The link of a file that is gone leads nowhere any more.
  const ids = new WeakMap();
  return {
    /** @param {HTMLElement|null} box holds the rendered text */
    update(box) {
      const now = new Map();
      const seen = new Map();
      for (const host of box?.querySelectorAll('.md-file') ?? []) {
        const card = host.querySelector('a');
        const id = ids.get(host) ?? ID.exec(card?.getAttribute('href') ?? '')?.[1];
        if (!id) continue;
        ids.set(host, id);
        const preview = host.classList.contains('md-view-preview');
        const label = card.querySelector('.md-file-name')?.firstChild?.data ?? '';
        const name = JSON.stringify([id, preview, label]);
        const nth = seen.get(name) ?? 0;
        seen.set(name, nth + 1);
        const key = `${name}${nth}`;
        const view = views.get(key);
        if (view?.host !== host) view?.move(host, card);
        now.set(key, Object.assign(view ?? showFile(host, { card, id, label, preview }), { host }));
      }
      for (const [key, view] of views) if (!now.has(key)) view.destroy();
      views = now;
    },
    destroy() {
      this.update(null);
    },
  };
}
