// SPDX-License-Identifier: MPL-2.0

// How images and layout blocks look while editing. They use the classes of the
// reading view (styles/markdown.css), so they stand where they will stand.
//
// The later image and table controls belong here: a view gets its node, the
// view and getPos, and changes attributes with `setAttrs`.
import '../styles/editor.css';
import { $view } from '@milkdown/utils';
import { extensionOf } from '../lib/fileNames.js';
import { imagePolicy } from '../lib/markdown.js';
import { showFile } from '../files/fileViews.svelte.js';
import { orderInWords } from '../lib/tableSort.js';
import { columnName } from './tableCommands.js';

const el = (tag, className = '', text = '') => {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text;
  return node;
};

/** What stands for an image: the image, or its name when it is not to be loaded. */
function imageDom({ src, alt }, remoteImages) {
  const show = imagePolicy(src, alt, remoteImages);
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
  img.onerror = () => img.replaceWith(el('span', 'image-chip', `Image: ${alt || 'untitled'} (not available)`));
  img.src = show.src;
  return img;
}

const placed = ({ align, width }) => `md-align-${align} md-w-${width}`;
const sameMarkup = (a, b) => a.type === b.type && JSON.stringify(a.attrs) === JSON.stringify(b.attrs);

/** A node view that is drawn again when its attributes change and otherwise left alone, but for what `refresh` does. */
const block = (draw) => (node) => {
  const { dom, contentDOM, refresh, ...own } = draw(node);
  refresh?.(node);
  dom.dataset.block = node.type.name;
  return {
    dom,
    contentDOM,
    update: (next) => sameMarkup(node, next) && ((node = next), refresh?.(next), true),
    ignoreMutation: (m) => m.type !== 'selection' && !contentDOM?.contains(m.target),
    ...own,
  };
};

/** @param {{ remoteImages: () => boolean, node: (name: string) => any }} options `node`: the schema plugin of a node */
export function nodeViews({ remoteImages, node }) {
  const views = {
    image: block(({ attrs }) => {
      const dom = el('span', 'image');
      dom.contentEditable = 'false';
      dom.append(imageDom(attrs, remoteImages()));
      return { dom };
    }),
    layout_figure: block(({ attrs }) => {
      const dom = el('figure', `md-figure ${placed(attrs)}`);
      const picture = el('div', 'picture');
      picture.contentEditable = 'false';
      picture.append(imageDom(attrs, remoteImages()));
      const contentDOM = el('figcaption');
      contentDOM.dataset.placeholder = 'Add a caption…';
      dom.append(picture, contentDOM);
      return { dom, contentDOM };
    }),
    layout_file: block(({ attrs }) => {
      const dom = el('div', `md-file md-view-${attrs.view} ${placed(attrs)}`);
      dom.contentEditable = 'false';
      const card = el('div', 'md-file-card');
      card.append(el('span', 'md-file-type', extensionOf(attrs.label)), el('span', 'md-file-name', attrs.label));
      dom.append(card);
      const file = showFile(dom, { card, id: attrs.ref, label: attrs.label, preview: attrs.view === 'preview' });
      // What happens in the viewer, selecting its text too, is not editing.
      const inViewer = (target) => dom !== target && !card.contains(target);
      return { dom, destroy: file.destroy, stopEvent: (e) => inViewer(e.target) && !/^drag|^drop/.test(e.type), ignoreMutation: (m) => m.type !== 'selection' || inViewer(m.target) };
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
