// SPDX-License-Identifier: MPL-2.0

// Puts what belongs to the files of a text into it: sizes and previews. The
// text itself is plain HTML from lib/markdown.js, or a block of the editor.
import { mount, unmount } from 'svelte';
import { fileIdIn } from '../lib/attachments.js';
import { publicFileIn } from '../public/files.js';
import FileView from './FileView.svelte';

/**
 * Show the file in `host`.
 * @param {HTMLElement} host its block: `.md-file`
 * @param {{ card: HTMLElement, id: string, label: string, preview: boolean, visitor?: any[]|null }} file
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

/**
 * The files of a rendered text. The text is drawn anew when it changes, but a
 * document that someone is reading stays open: the first block for a file goes
 * on where the first one was, and so on.
 * @param {any[]|null} [visitor] the files, for someone who only sees what is public
 */
export function fileViews(visitor = null) {
  let views = new Map();
  return {
    /** @param {HTMLElement|null} box holds the rendered text */
    update(box) {
      const now = new Map();
      const seen = new Map();
      for (const host of box?.querySelectorAll('.md-file') ?? []) {
        // Without its file, a card is no link: lib/referenceChips.js.
        const card = /** @type {HTMLElement|null} */ (host.querySelector(':scope > :is(a, .gone)'));
        const id = card?.dataset.file ?? (visitor ? publicFileIn : fileIdIn)(card?.getAttribute('href'));
        if (!id) continue;
        const preview = host.classList.contains('md-view-preview');
        const label = card.querySelector('.md-file-name')?.firstChild?.data ?? '';
        const name = JSON.stringify([id, preview, label]);
        const nth = seen.get(name) ?? 0;
        seen.set(name, nth + 1);
        const key = `${name}${nth}`;
        const view = views.get(key);
        if (view?.host !== host) view?.move(host, card);
        now.set(key, Object.assign(view ?? showFile(host, { card, id, label, preview, visitor }), { host }));
      }
      for (const [key, view] of views) if (!now.has(key)) view.destroy();
      views = now;
    },
    destroy() {
      this.update(null);
    },
  };
}
