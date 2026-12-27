// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0
import { GapCursor } from '@milkdown/prose/gapcursor';
import { NodeSelection, TextSelection } from '@milkdown/prose/state';
import { CellSelection } from '@milkdown/prose/tables';
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { contentUrl } from '../lib/attachments.js';
import { widthFor } from './blockCommands.js';
import { mountRich } from './rich.js';
import { fakeLayout } from './testing.js';

const A = '0197f0a2-1111-4abc-8def-0123456789ab';
const B = '0197f0a2-2222-4abc-8def-0123456789ab';
const PIC = `![A](${contentUrl(A)})`;
const NEW = `![](${contentUrl(A)})`;
const CARD = `::file[r.pdf]{ref=${B}}`;
const image = { id: A, name: 'a.png', isImage: true };
const file = { id: B, name: 'r.pdf', isImage: false };

let rich;
let format;
beforeAll(fakeLayout);
afterEach(() => {
  rich?.destroy();
  document.body.replaceChildren();
});
async function mount(value, options = {}) {
  const root = document.body.appendChild(document.createElement('div'));
  rich = await mountRich({ root, value, attributes: () => ({}), remoteImages: () => false, lookup: () => null, onkey: () => false, onselect: (f) => (format = f), onchange: () => {}, ...options });
  return rich;
}
/** Select the nth block or image of a type. */
function pick(type, nth = 0) {
  const found = [];
  rich.view.state.doc.descendants((node, pos) => void (node.type.name === type && found.push(pos)));
  rich.view.dispatch(rich.view.state.tr.setSelection(NodeSelection.create(rich.view.state.doc, found[nth])));
}
function caret(word, offset = 0) {
  let at = null;
  rich.view.state.doc.descendants((node, pos) => void (at === null && node.isText && node.text.includes(word) && (at = pos + node.text.indexOf(word) + offset)));
  rich.view.dispatch(rich.view.state.tr.setSelection(TextSelection.create(rich.view.state.doc, at)));
}
const text = () => rich.getMarkdown().trimEnd();

it('below a table at the end, ArrowDown stays there: Firefox would go back into it', async () => {
  await mount('| a |\n| - |\n| b |');
  const { view } = rich;
  const press = (more) => view.dom.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true, ...more }));
  view.dispatch(view.state.tr.setSelection(new GapCursor(view.state.doc.resolve(view.state.doc.content.size))));
  expect(press()).toBe(false);
  expect(view.state.selection).toBeInstanceOf(GapCursor);
  view.dispatch(view.state.tr.setSelection(new GapCursor(view.state.doc.resolve(0))));
  expect(press()).toBe(true);
});

describe('putting files into the text', () => {
  it('takes the place of an empty text, and leaves a line to write on', async () => {
    await mount('');
    rich.insertFiles([image, file]);
    expect(text()).toBe(`${NEW}\n\n${CARD}`);
    rich.insertText('more');
    expect(text()).toBe(`${NEW}\n\n${CARD}\n\nmore`);
  });
  it('divides the paragraph at the caret', async () => {
    await mount('one two\n\nend');
    caret('two');
    rich.insertFiles([image]);
    expect(text()).toMatch(new RegExp(`^one\\s+${NEW.replace(/[[\]()!]/g, '\\$&')}\\s+two\\n\\nend$`));
  });
  it.each([
    ['- a item\n- b', `- a item${NEW} [r.pdf](${contentUrl(B)})\n- b`],
    ['> a item', `> a item${NEW} [r.pdf](${contentUrl(B)})`],
    ['| h |\n| --- |\n| a item |', `| h |\n| --- |\n| a item${NEW} [r.pdf](${contentUrl(B)}) |`],
  ])('stays in the line in %j', async (before, after) => {
    await mount(before);
    caret('item', 4);
    rich.insertFiles([image, file]);
    expect(text().replace(/ {2,}/g, ' ').replace(/-{3,}/, '---')).toBe(after);
  });
  it('goes below a selected block, and into a column', async () => {
    await mount(`::::columns\n:::column\nleft\n:::\n:::column\n${CARD}\n:::\n::::`);
    pick('layout_file');
    rich.insertFiles([image]);
    expect(text()).toBe(`::::columns\n:::column\nleft\n:::\n:::column\n${CARD}\n\n${NEW}\n:::\n::::`);
  });
  it('leaves selected cells as they are', async () => {
    await mount('| h |\n| --- |\n| a |\n| b |');
    const { doc, tr } = rich.view.state;
    const cells = [];
    doc.descendants((node, pos) => void (/^table_(cell|header)$/.test(node.type.name) && cells.push(pos)));
    rich.view.dispatch(tr.setSelection(CellSelection.create(doc, cells[0], cells[1])));
    rich.insertFiles([image]);
    expect(text()).toBe(`| h |\n| --- |\n| a${NEW} |\n| b |`);
  });
  it('is undone at once', async () => {
    await mount('one');
    rich.insertFiles([image, file]);
    rich.view.someProp('handleKeyDown', (f) => f(rich.view, new KeyboardEvent('keydown', { key: 'z', ctrlKey: true })));
    expect(text()).toBe('one');
  });
});

describe('arranging', () => {
  it('makes a figure of an image with a place or a width, and an image again', async () => {
    await mount(`one\n\n${PIC}\n\ntwo`);
    pick('image');
    expect(format.block).toMatchObject({ kind: 'image', alone: true, file: A, alt: 'A' });
    rich.run('set', { align: 'left', width: 50 });
    expect(text()).toBe(`one\n\n:::figure{align=left width=50}\n${PIC}\n:::\n\ntwo`);
    expect(format.block).toMatchObject({ kind: 'figure', align: 'left', width: 50 });
    rich.run('naturalSize');
    expect(text()).toBe(`one\n\n${PIC}\n\ntwo`);
  });
  it('keeps the caption in the text when it is an image again', async () => {
    await mount(`:::figure\n${PIC}\nSome *words*\n:::`);
    pick('layout_figure');
    rich.run('naturalSize');
    expect(text()).toBe(`${PIC}\n\nSome *words*`);
  });
  it('writes the alt text of a figure as it is', async () => {
    await mount(`:::figure\n${PIC}\n:::`);
    pick('layout_figure');
    rich.run('set', { alt: 'What [it] *shows* <b> _x_' });
    const saved = rich.getMarkdown();
    rich.setMarkdown(saved);
    pick('layout_figure');
    expect(format.block.alt).toBe('What [it] *shows* <b> _x_');
  });
  it('writes a caption', async () => {
    await mount(PIC);
    pick('image');
    rich.run('caption', 33);
    rich.insertText('Hello');
    expect(text()).toBe(`:::figure{width=33}\n${PIC}\nHello\n:::`);
    expect(format.block).toMatchObject({ kind: 'figure', hasCaption: true });
  });
  it('leaves an image between words where it is, but for its alt text', async () => {
    await mount(`see ${PIC} here`);
    pick('image');
    expect(format.block.alone).toBe(false);
    for (const [action, what] of [['set', { align: 'left' }], ['caption'], ['moveUp'], ['besideNext'], ['naturalSize']]) rich.run(action, what);
    expect(text()).toBe(`see ${PIC} here`);
    rich.run('set', { alt: 'New' });
    expect(text()).toBe(`see ![New](${contentUrl(A)}) here`);
    rich.run('removeBlock');
    expect(text()).toMatch(/^see {1,2}here$/);
  });
  it('changes a file', async () => {
    await mount(CARD);
    pick('layout_file');
    rich.run('set', { view: 'preview', width: 75 });
    rich.run('set', { label: 'Report' });
    expect(text()).toBe(`::file[Report]{ref=${B} view=preview width=75}`);
    rich.run('caption');
    rich.run('naturalSize');
    expect(text()).toBe(`::file[Report]{ref=${B} view=preview width=75}`);
  });
  it('moves up and down, with the selection', async () => {
    await mount(`one\n\n${CARD}\n\ntwo`);
    pick('layout_file');
    rich.run('moveDown');
    expect(text()).toBe(`one\n\ntwo\n\n${CARD}`);
    expect(format.block).toMatchObject({ kind: 'file', canMoveUp: true, canMoveDown: false });
    rich.run('moveUp');
    rich.run('moveUp');
    rich.run('moveUp');
    expect(text()).toBe(`${CARD}\n\none\n\ntwo`);
  });
  it('is the nearest width that does not blow a picture up', () => {
    expect([10, 200, 203, 400, 480, 800, 4000].map((n) => widthFor(n, 800))).toEqual([25, 25, 33, 50, 66, 100, 100]);
  });
});

describe('columns', () => {
  const two = (a, b) => `::::columns\n:::column\n${a}\n:::\n:::column\n${b}\n:::\n::::`;
  it('puts blocks beside each other, and below each other again', async () => {
    await mount(`one\n\n${CARD}\n\n${PIC}`);
    pick('image');
    rich.run('besidePrevious');
    expect(text()).toBe(`one\n\n${two(CARD, PIC)}`);
    expect(format.block.columns).toEqual({ index: 1, count: 2 });
    rich.run('columnLeft');
    expect(text()).toBe(`one\n\n${two(PIC, CARD)}`);
    expect(format.block).toMatchObject({ kind: 'image', columns: { index: 0, count: 2 } });
    rich.run('stackColumns');
    expect(text()).toBe(`one\n\n${PIC}\n\n${CARD}`);
    expect(format.block.kind).toBe('image');
  });
  it('joins columns that are there, up to four', async () => {
    await mount(`${CARD}\n\n${two('a', 'b')}`);
    pick('layout_file');
    rich.run('besideNext');
    expect(format.columns).toBe(3);
    rich.run('addColumn');
    expect(format.columns).toBe(4);
    rich.run('addColumn');
    expect(format.columns).toBe(4);
    rich.run('deleteColumns');
    expect(format.columns).toBe(3);
  });
  it('leaves four columns alone: a fifth would be too narrow', async () => {
    const four = `::::columns\n${['a', 'b', 'c', 'd'].map((t) => `:::column\n${t}\n:::`).join('\n')}\n::::`;
    await mount(`${CARD}\n\n${four}`);
    pick('layout_file');
    expect(format.block.after).toBeFalsy();
    rich.run('besideNext');
    expect(text()).toBe(`${CARD}\n\n${four}`);
  });
  it('starts two empty ones, and is gone with the last but one', async () => {
    await mount('');
    rich.run('columns');
    rich.insertText('left');
    expect(text()).toBe(two('left', '').replace('\n\n:::', '\n:::'));
    rich.run('deleteColumns');
    expect(text()).toBe('');
  });
  it('closes the column that a removed block leaves empty', async () => {
    await mount(two(CARD, 'b'));
    pick('layout_file');
    rich.run('removeBlock');
    expect(text()).toBe('b');
  });
});

describe('a file that is taken out', () => {
  it('goes everywhere, and its caption stays', async () => {
    await mount(`one ${PIC} two\n\n${PIC}\n\n:::figure\n${PIC}\nWords\n:::\n\n- ${PIC}\n- [r](${contentUrl(A)}) x\n\n${CARD}`);
    rich.removeFile(A);
    expect(text()).not.toContain(A);
    expect(text()).toContain('Words');
    expect(text()).toContain(CARD);
    rich.removeFile(B);
    expect(text()).not.toContain('::file');
  });
});

describe('a file on its way', () => {
  function uploads(state) {
    const upload = { id: A, file: {}, name: 'a.png', isImage: true, preview: 'blob:x', state, progress: 0.4, get isUnderWay() { return ['waiting', 'running'].includes(this.state); }, stop: vi.fn(), start: vi.fn() };
    const listeners = new Set();
    return { upload, listeners, files: { get: (id) => (id === A ? upload : null), now: (address) => address, watch: (l) => (listeners.add(l), () => listeners.delete(l)), onalt: vi.fn() }, tell: () => listeners.forEach((l) => l(upload)) };
  }
  it('shows the picture and how far it is, with a way to stop and to try again', async () => {
    const { upload, files, tell, listeners } = uploads('running');
    await mount(NEW, { files });
    const { dom } = rich.view;
    const said = () => dom.querySelector('.upload')?.textContent;
    expect(dom.querySelector('.image img').getAttribute('src')).toBe('blob:x');
    expect(said()).toBe('40%Cancel');
    dom.querySelector('.upload button').click();
    expect(upload.stop).toHaveBeenCalledOnce();
    upload.state = 'failed';
    tell();
    expect(said()).toBe('Not uploadedTry again');
    dom.querySelector('.upload button').click();
    expect(upload.start).toHaveBeenCalledOnce();
    upload.state = 'done';
    tell();
    expect(dom.querySelector('.upload')).toBeNull();
    expect(dom.querySelector('.uploading')).toBeNull();
    expect(rich.getMarkdown()).toBe(NEW);
    rich.setMarkdown('');
    expect(listeners.size).toBe(0);
  });
  it('asks for alt text where there is none', async () => {
    const { files } = uploads('done');
    await mount(`one\n\n${NEW}`, { files });
    rich.view.dom.querySelector('.no-alt').click();
    expect(files.onalt).toHaveBeenCalledOnce();
    expect(format.block).toMatchObject({ kind: 'image', alt: '' });
    rich.run('set', { alt: 'A' });
    expect(rich.view.dom.querySelector('.no-alt')).toBeNull();
  });
  it('is found in the text', async () => {
    await mount(`one\n\n${CARD}`);
    rich.showFile(B);
    expect(format.block).toMatchObject({ kind: 'file', file: B });
    rich.showFile(A);
    expect(format.block.file).toBe(B);
  });
});
