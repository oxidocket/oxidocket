// SPDX-License-Identifier: MPL-2.0

// How images and layout blocks look while editing. They use the classes of the
// reading view (styles/markdown.css), so they stand where they will stand.
//
// A picture or file that is still on its way (uploads/uploads.svelte.js) shows
// how far it is. The controls to arrange blocks stand beside the text
// (BlockBar.svelte).
import '../styles/editor.css';
import { $view } from '@milkdown/utils';
import { NodeSelection } from '@milkdown/prose/state';
import { contentUrl, fileIdIn } from '../lib/attachments.js';
import { extensionOf, visibleName } from '../lib/fileNames.js';
import { imagePolicy } from '../lib/markdown.js';
import { showFile } from '../files/fileViews.svelte.js';
import { goneImage, goneNote } from '../lib/referenceChips.js';
import { orderInWords } from '../lib/tableSort.js';
import { isGone, watchFile } from '../state/references.svelte.js';
import { columnName } from './tableCommands.js';

const el = (tag, className = '', text = '') => {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text;
  return node;
};

/** What stands for an image: the image, or its name when it is not to be loaded. */
function imageDom({ src, alt, shown }, remoteImages, gone) {
  if (gone) return goneImage(alt);
  // `shown`: the picture as it is in this tab, before the server has it.
  const show = shown ? { src: shown } : imagePolicy(src, alt, remoteImages);
  if (!show?.src) {
    const chip = el('span', 'image-chip', show ? 'Image: ' : `Image: ${alt || src || 'untitled'}`);
    if (show) {
      chip.append(el('bdi', '', show.name), ' (', el('bdi', '', show.host), ')');
      chip.title = show.href;
    }
    return chip;
  }
  const img = el('img');
  img.referrerPolicy = 'no-referrer';
  img.alt = alt;
  img.draggable = false;
  img.onerror = () => img.replaceWith(goneImage(alt));
  img.src = show.src;
  return img;
}

const placed = ({ align, width }) => `md-align-${align} md-w-${width}`;
const sameMarkup = (a, b) => a.type === b.type && JSON.stringify(a.attrs) === JSON.stringify(b.attrs);

/** What is said over a block while its file is not there. */
const STATES = { waiting: ({ isChecking }) => (isChecking ? 'Checking for a place…' : 'Waiting'), running: ({ progress }) => `${Math.floor(progress * 100)}%`, asking: () => 'Not uploaded yet', failed: () => 'Not uploaded', canceled: () => 'Not uploaded' };

/** The state of an upload, with the one thing to do about it. The list below the text (UploadList.svelte) has the same for the keyboard. */
function uploadState(upload) {
  const state = el('span', `upload is-${upload.state}`);
  const words = el('span', 'upload-words');
  const bar = el('span', 'upload-bar');
  const button = el('button');
  button.type = 'button';
  button.tabIndex = -1;
  button.onclick = (e) => (e.preventDefault(), upload.isUnderWay ? upload.stop() : upload.start());
  state.append(words, bar, button);
  const refresh = () => {
    state.className = `upload is-${upload.state}`;
    words.textContent = STATES[upload.state]?.(upload) ?? '';
    bar.style.setProperty('--done', upload.progress);
    // The question is in the list.
    button.hidden = upload.state === 'asking';
    button.textContent = upload.isUnderWay ? 'Cancel' : 'Try again';
  };
  refresh();
  return { state, refresh };
}

/** A node view that is drawn again when its attributes change and otherwise left alone, but for what `refresh` does. */
const block = (draw) => (node, view, getPos) => {
  const { dom, contentDOM, refresh, ...own } = draw(node, view, getPos);
  refresh?.(node);
  dom.dataset.block = node.type.name;
  return {
    dom,
    contentDOM,
    update: (next) => sameMarkup(node, next) && ((node = next), refresh?.(next), true),
    ignoreMutation: (m) => m.type !== 'selection' && !contentDOM?.contains(m.target),
    stopEvent: (e) => !!e.target.closest?.('.upload button, .no-alt'),
    ...own,
  };
};

/** Bring the whole cell of the caret into the box of its table, if it fits: its text can be selected, and the caret is only the end of that. */
export function showCell(view) {
  const { node } = view.domAtPos(view.state.selection.head);
  const cell = (node.nodeType === Node.ELEMENT_NODE ? node : node.parentElement)?.closest('td, th');
  const box = cell?.closest('.tableWrapper');
  if (!box) return;
  const [at, room] = [cell, box].map((n) => n.getBoundingClientRect());
  if (at.width > room.width) return;
  if (at.left < room.left) box.scrollLeft -= room.left - at.left;
  else if (at.right > room.right) box.scrollLeft += at.right - room.right;
}

/**
 * @param {{ remoteImages: () => boolean, node: (name: string) => any, files?: Files }} options `node`: the schema plugin of a node
 * @typedef {{ get: (id: string|null) => any, now: (address: string) => string, watch: (listener: (upload: any) => void) => () => void, onalt: () => void }} Files the uploads of this text
 */
export function nodeViews({ remoteImages, node, files }) {
  /** The id of a file since its page moved. */
  const idNow = (id) => fileIdIn(files?.now(contentUrl(id)) ?? contentUrl(id));
  /** Fill `box` with `show(upload, gone)` and the state of the upload, now and whenever that changes. `gone`: the file is not there for you. */
  function follow(box, id, show) {
    let shown;
    let drawn = null;
    const draw = () => {
      const upload = files?.get(id) ?? null;
      const isBusy = !!upload && upload.state !== 'done';
      const gone = !upload && isGone(idNow(id));
      if (upload === shown?.upload && upload?.file === shown?.file && isBusy === !!drawn && gone === shown?.gone) return drawn?.refresh();
      shown = { upload, file: upload?.file, gone };
      drawn = isBusy ? uploadState(upload) : null;
      box.replaceChildren(...show(upload, gone), ...(drawn ? [drawn.state] : []));
      box.classList.toggle('uploading', isBusy);
    };
    draw();
    if (!id) return;
    const stop = files?.watch((upload) => upload.id === id && draw());
    // The server knows nothing of what is on its way from here.
    const forget = shown.upload ? null : watchFile(idNow(id), draw);
    return () => (stop?.(), forget?.());
  }
  /** Fill `box` with a picture; without words for those who cannot see it, it asks for them. */
  const picture = (box, attrs, view, getPos) =>
    follow(box, fileIdIn(attrs.src), (upload, gone) => {
      const img = imageDom({ ...attrs, src: files?.now(attrs.src) ?? attrs.src, shown: upload?.preview }, remoteImages(), gone);
      if (attrs.alt || !files || img.tagName !== 'IMG') return [img];
      const ask = el('button', 'no-alt', 'Add alt text');
      ask.type = 'button';
      ask.tabIndex = -1;
      ask.onclick = (e) => {
        e.preventDefault();
        view.dispatch(view.state.tr.setSelection(NodeSelection.create(view.state.doc, getPos())));
        files.onalt();
      };
      return [img, ask];
    });

  const views = {
    image: block(({ attrs }, view, getPos) => {
      const dom = el('span', 'image');
      dom.contentEditable = 'false';
      return { dom, destroy: picture(dom, attrs, view, getPos) };
    }),
    layout_figure: block(({ attrs }, view, getPos) => {
      const dom = el('figure', `md-figure ${placed(attrs)}`);
      const box = el('div', 'picture');
      box.contentEditable = 'false';
      const contentDOM = el('figcaption');
      contentDOM.dataset.placeholder = 'Add a caption…';
      dom.append(box, contentDOM);
      return { dom, contentDOM, destroy: picture(box, attrs, view, getPos) };
    }),
    layout_file: block(({ attrs }) => {
      const dom = el('div', `md-file md-view-${attrs.view} ${placed(attrs)}`);
      dom.contentEditable = 'false';
      const card = el('div', 'md-file-card');
      dom.append(card);
      // Its size and preview, once the server has it.
      let shown = null;
      const stop = follow(card, attrs.ref, (upload, gone) => {
        shown?.destroy();
        const id = upload ? upload.state === 'done' && upload.attachment.id : !gone && idNow(attrs.ref);
        shown = id ? showFile(dom, { card, id, label: attrs.label, preview: attrs.view === 'preview' }) : null;
        return [el('span', 'md-file-type', extensionOf(attrs.label)), el('span', 'md-file-name', visibleName(attrs.label)), ...(gone ? [goneNote()] : [])];
      });
      // What happens in the viewer, selecting its text too, is not editing.
      const inViewer = (target) => dom !== target && !card.contains(target);
      return {
        dom,
        destroy: () => (stop?.(), shown?.destroy()),
        stopEvent: (e) => (inViewer(e.target) ? !/^drag|^drop/.test(e.type) : !!e.target.closest?.('.upload button')),
        ignoreMutation: (m) => m.type !== 'selection' || inViewer(m.target),
      };
    }),
    // Scrolls by itself: the page never goes sideways for a wide table.
    table: block(() => {
      const dom = el('div', 'tableWrapper');
      const contentDOM = el('tbody');
      const table = el('table');
      table.append(contentDOM);
      dom.append(table);
      return { dom, contentDOM };
    }),
    layout_table: block(({ attrs }) => {
      const dom = el('div', 'md-table');
      const contentDOM = el('div');
      dom.append(contentDOM);
      if (!attrs.sort) return { dom, contentDOM };
      const note = el('p', 'table-note');
      note.contentEditable = 'false';
      dom.append(note);
      const refresh = (node) => (note.textContent = `Readers see this sorted by ${columnName(node.firstChild, attrs.sort - 1)}, ${orderInWords(attrs.type, attrs.dir)}.`);
      return { dom, contentDOM, refresh };
    }),
    layout_columns: block(() => {
      const dom = el('div', 'md-columns');
      return { dom, contentDOM: dom };
    }),
    layout_column: block(() => {
      const dom = el('div', 'md-column');
      return { dom, contentDOM: dom };
    }),
  };
  return Object.entries(views).map(([name, view]) => $view(node(name), () => view));
}
