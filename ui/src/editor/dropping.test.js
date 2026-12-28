// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

// Pictures and files that are dropped stand between blocks, where the line shows.
import { undoDepth } from '@milkdown/prose/history';
import { NodeSelection, TextSelection } from '@milkdown/prose/state';
import { afterEach, beforeAll, describe, expect, it } from 'vitest';
import { contentUrl } from '../lib/attachments.js';
import { mountRich } from './rich.js';
import { fakeLayout } from './testing.js';

const A = '0197f0a2-1111-4abc-8def-0123456789ab';
const B = '0197f0a2-2222-4abc-8def-0123456789ab';
const PIC = `![A](${contentUrl(A)})`;
const NEW = `![](${contentUrl(A)})`;
const CARD = `::file[r.pdf]{ref=${B}}`;
const picture = { id: A, name: 'a.png', isImage: true };

let rich;
let lastHow;
beforeAll(fakeLayout);
afterEach(() => {
  rich?.destroy();
  document.body.replaceChildren();
});
async function mount(value) {
  const root = document.body.appendChild(document.createElement('div'));
  rich = await mountRich({ root, value, attributes: () => ({}), remoteImages: () => false, lookup: () => null, onkey: () => false, onselect: (_, how) => (lastHow = how), onchange: () => {} });
}
const text = () => rich.getMarkdown().trimEnd();
const find = (is) => {
  let at = null;
  rich.view.state.doc.descendants((node, pos) => void (at ??= is(node) ? pos : null));
  return at;
};
/**
 * Point into `word`, in the upper or lower half of the blocks around it. The
 * smaller a block, the nearer its edges: those of an outer one are 100 away.
 */
function point(word, half) {
  const node = find((n) => n.isText && n.text.includes(word));
  const at = node === null ? find((n) => n.type.name === 'image' || n.attrs.ref === B || n.type.name === 'paragraph' && !n.childCount) : node + rich.view.state.doc.nodeAt(node).text.indexOf(word) + 2;
  rich.view.posAtCoords = () => ({ pos: at, inside: node === null ? at : -1 });
  rich.view.nodeDOM = () => ({ getBoundingClientRect: () => new DOMRect(0, 0, 100, 100) });
  return { left: 5, top: half === 'upper' ? 45 : 55 };
}
/** Where the line is that shows the place, or null. */
const lineAt = () => rich.view.pluginViews.find((v) => 'cursorPos' in v).cursorPos;
const drop = (files, ...where) => rich.insertFiles(files, rich.holdPlace(point(...where)));

describe('files from outside', () => {
  it.each([
    ['upper', `# One\n\n${NEW}\n\n## Shelves\n\nText`],
    ['lower', `# One\n\n## Shelves\n\n${NEW}\n\nText`],
  ])('stand before or after a heading, whichever edge is nearer (%s)', async (half, now) => {
    await mount('# One\n\n## Shelves\n\nText');
    drop([picture], 'Shelves', half);
    expect(text()).toBe(now);
  });
  it.each([
    ['the first block', 'One', 'upper', `${NEW}\n\nOne\n\nTwo`],
    ['the last', 'Two', 'lower', `One\n\nTwo\n\n${NEW}`],
  ])('at %s', async (_, word, half, now) => {
    await mount('One\n\nTwo');
    drop([picture], word, half);
    expect(text()).toBe(now);
    // What is typed next replaces nothing.
    rich.insertText('x');
    expect(text()).toContain(NEW);
    expect(text()).toContain('x');
  });
  it.each([
    ['a list', '- Eins\n- Shelves\n\nEnd', `- Eins\n- Shelves\n\n${NEW}\n\nEnd`],
    ['a quote', '> Shelves\n\nEnd', `> Shelves\n\n${NEW}\n\nEnd`],
    ['a table', '| Shelves | b |\n| ------- | - |\n| c       | d |\n\nEnd', `| Shelves | b |\n| ------- | - |\n| c       | d |\n\n${NEW}\n\nEnd`],
    ['a column', '::::columns\n:::column\nShelves\n:::\n:::column\nTwo\n:::\n::::', `::::columns\n:::column\nShelves\n\n${NEW}\n:::\n:::column\nTwo\n:::\n::::`],
  ])('over %s: at the nearest place where a block can stand', async (_, value, now) => {
    await mount(value);
    const before = text();
    drop([picture], 'Shelves', 'lower');
    expect(text()).toBe(now.replace(value, before));
  });
  it('after a card, in its lower half', async () => {
    await mount(`One\n\n${CARD}\n\nTwo`);
    drop([picture], 'none', 'lower');
    expect(text()).toBe(`One\n\n${CARD}\n\n${NEW}\n\nTwo`);
  });
  it('before an empty line, wherever it is hit, and before what has no box', async () => {
    await mount('One');
    rich.focus('end');
    rich.insertText('\n');
    drop([picture], 'none', 'lower');
    expect(rich.view.state.doc.content.content.map((n) => n.childCount)).toEqual([1, 1, 0]);
    const at = point('One', 'lower');
    rich.view.nodeDOM = () => null;
    rich.aim(null);
    rich.insertFiles([picture], rich.holdPlace(at));
    expect(text()).toMatch(/^!\[\]\([^)]*\)\n\nOne/);
  });
  it('between blocks when it is no block that is hit; at the caret when nothing is', async () => {
    await mount('One\n\nTwo');
    rich.view.posAtCoords = () => ({ pos: 5, inside: -1 });
    rich.insertFiles([picture], rich.holdPlace({ left: 5, top: 5 }));
    expect(text()).toBe(`One\n\n${NEW}\n\nTwo`);
    rich.view.posAtCoords = () => null;
    const nowhere = rich.holdPlace({ left: 5, top: 5 });
    rich.focus('end');
    rich.insertText('!');
    rich.insertFiles([{ id: B, name: 'r.pdf', isImage: false }], nowhere);
    expect(text()).toBe(`One\n\n${NEW}\n\nTwo!\n\n${CARD}`);
  });
  it('several stand in their order', async () => {
    await mount('One\n\nTwo');
    drop([picture, { id: B, name: 'r.pdf', isImage: false }], 'One', 'lower');
    expect(text()).toBe(`One\n\n${NEW}\n\n${CARD}\n\nTwo`);
  });
  it('take the place that was shown, also when someone wrote meanwhile', async () => {
    await mount('One\n\nTwo\n\nThree');
    const place = rich.holdPlace(point('Two', 'lower'));
    rich.focus('start');
    rich.insertText('And a line\nbefore ');
    rich.insertFiles([picture], place);
    expect(text()).toBe(`And a line\n\nbefore One\n\nTwo\n\n${NEW}\n\nThree`);
  });
  it.each([['One', 'upper', 0], ['One', 'lower', 5], ['Shelves', 'upper', 5], ['Shelves', 'lower', 14], ['Text', 'lower', 20]])('the line shows that place (%s, %s)', async (word, half, place) => {
    await mount('# One\n\n## Shelves\n\nText');
    Object.defineProperty(rich.view.dom, 'offsetParent', { value: document.body.firstChild });
    rich.aim(point(word, half));
    expect(lineAt()).toBe(place);
    expect(document.querySelector('.drop-cursor.prosemirror-dropcursor-block')).not.toBeNull();
    rich.aim(null);
    expect(lineAt()).toBeNull();
    expect(document.querySelector('.drop-cursor')).toBeNull();
  });
});

describe('what is moved in the text', () => {
  /** Drag the first block or image that `is` finds. */
  function move(is, word, half, { copy = false } = {}) {
    const { view } = rich;
    const node = NodeSelection.create(view.state.doc, find(is));
    view.dragging = { slice: node.content(), move: !copy, node };
    const { left, top } = point(word, half);
    const e = new Event('drop', { bubbles: true, cancelable: true });
    Object.assign(e, { clientX: left, clientY: top, altKey: copy, ctrlKey: copy });
    e.dataTransfer = { getData: () => '', files: [], types: ['text/html'] };
    view.dom.dispatchEvent(e);
    expect(e.defaultPrevented).toBe(true);
  }
  const isPicture = (n) => n.type.name === 'image';

  it.each([['lower', 5], ['upper', 0]])('the line shows where it goes (%s)', async (half, place) => {
    await mount(`One\n\nTwo ${PIC}`);
    const { view } = rich;
    Object.defineProperty(view.dom, 'offsetParent', { value: document.body.firstChild });
    const over = (slice) => {
      view.dragging = { slice, move: true };
      const { left, top } = point('One', half);
      view.dom.dispatchEvent(Object.assign(new Event('dragover', { bubbles: true, cancelable: true }), { clientX: left, clientY: top }));
      return lineAt();
    };
    expect(over(NodeSelection.create(view.state.doc, find(isPicture)).content())).toBe(place);
    // Words go into the words.
    expect(over(view.state.doc.slice(6, 9))).toBe(3);
  });
  it('a picture takes its line with it, and stands between blocks', async () => {
    await mount(`One\n\n${PIC}\n\n## Shelves\n\nText`);
    move(isPicture, 'Shelves', 'lower');
    expect(text()).toBe(`One\n\n## Shelves\n\n${PIC}\n\nText`);
    expect(rich.view.state.selection.node?.type.name).toBe('image');
    let steps = 0;
    rich.view.state.doc.forEach(() => steps++);
    expect(steps).toBe(4);
  });
  it('a copy leaves it there', async () => {
    await mount(`${PIC}\n\nOne\n\nTwo`);
    move(isPicture, 'One', 'lower', { copy: true });
    expect(text()).toBe(`${PIC}\n\nOne\n\n${PIC}\n\nTwo`);
  });
  it('the only block of a column leaves an empty one', async () => {
    await mount(`::::columns\n:::column\n${PIC}\n:::\n:::column\nTwo\n:::\n::::\n\nShelves`);
    move(isPicture, 'Shelves', 'lower');
    expect(rich.view.state.doc.firstChild.firstChild.firstChild.type.name).toBe('paragraph');
    expect(text()).toMatch(/Shelves\n\n!\[A\]/);
  });
  it('has the focus then, and suggests nothing', async () => {
    await mount(`One\n\n${PIC}`);
    expect(rich.view.hasFocus()).toBe(false);
    move(isPicture, 'One', 'upper');
    expect(document.activeElement).toBe(rich.view.dom);
    expect(lastHow).toBe('change');
  });
  it.each([
    ['two pictures, with the space between them', `${PIC} ${PIC}`, new RegExp(`^One\n\n!\\[A\\].*\n\n!\\[A\\].*\n\nTwo`)],
    ['a picture with words, as words', `Words ${PIC}`, /^OWords !\[A\]\(.*\)ne\n\nTwo/],
  ])('%s', async (_, line, now) => {
    await mount(`One\n\nTwo\n\n${line}`);
    const { view } = rich;
    const { doc } = view.state;
    const start = 10;
    view.dispatch(view.state.tr.setSelection(TextSelection.create(doc, start + 1, doc.content.size - 1)));
    const slice = view.state.selection.content();
    view.dragging = { slice, move: false };
    const { left, top } = point('One', 'lower');
    if (line.startsWith('W')) view.posAtCoords = () => ({ pos: 2, inside: 0 });
    view.dom.dispatchEvent(Object.assign(new Event('drop', { bubbles: true, cancelable: true }), { clientX: left, clientY: top, altKey: true, ctrlKey: true, dataTransfer: { getData: () => '', files: [], types: ['text/html'] } }));
    expect(text()).toMatch(now);
    expect(view.state.selection.node).toBeUndefined();
  });
  it('a picture between words leaves the words', async () => {
    await mount(`One ${PIC} more\n\nTwo`);
    move(isPicture, 'Two', 'lower');
    expect(text()).toMatch(/^One {1,2}more\n\nTwo\n\n!\[A\]/);
  });
  it('to where it is changes nothing', async () => {
    await mount(`One\n\n${PIC}\n\nTwo`);
    const { doc } = rich.view.state;
    move(isPicture, 'One', 'lower');
    expect(rich.view.state.doc.eq(doc)).toBe(true);
    move(isPicture, 'Two', 'upper');
    expect(rich.view.state.doc.eq(doc)).toBe(true);
    move(isPicture, 'A', 'upper');
    expect(rich.view.state.doc.eq(doc)).toBe(true);
    // It stays selected, and there is nothing to undo.
    expect(rich.view.state.selection.node?.type.name).toBe('image');
    expect(undoDepth(rich.view.state)).toBe(0);
  });
  it('a card goes before the text, out of a column too', async () => {
    await mount(`Shelves\n\n::::columns\n:::column\n${CARD}\n:::\n:::column\nTwo\n:::\n::::`);
    move((n) => n.attrs.ref === B, 'Shelves', 'upper');
    expect(text()).toMatch(new RegExp(`^${CARD.replace(/[[\]{}]/g, '\\$&')}\n\nShelves\n\n::::columns`));
    expect(text().match(/:::column\n/g)).toHaveLength(2);
  });
  it.each([['between blocks', 5], ['over words', 7]])('an item of a list stands nowhere by itself: it becomes a list (%s)', async (_, past) => {
    await mount('- Eins\n- Zwei\n\nOne\n\nTwo');
    const { view } = rich;
    const list = view.state.doc.firstChild.nodeSize;
    const item = NodeSelection.create(view.state.doc, 1);
    view.dragging = { slice: item.content(), move: true, node: item };
    view.posAtCoords = () => ({ pos: list + past, inside: -1 });
    view.dom.dispatchEvent(Object.assign(new Event('drop', { bubbles: true, cancelable: true }), { clientX: 5, clientY: 5, dataTransfer: { getData: () => '', files: [], types: ['text/html'] } }));
    view.state.doc.check();
    expect(text()).toBe('- Zwei\n\nOne\n\n- Eins\n\nTwo');
  });
  it('words go where they are dropped', async () => {
    await mount('One word\n\nShelves');
    const { view } = rich;
    const from = find((n) => n.isText);
    view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, from, from + 3)));
    view.dragging = { slice: view.state.selection.content(), move: true };
    const at = point('Shelves', 'lower');
    const e = new Event('drop', { bubbles: true, cancelable: true });
    Object.assign(e, { clientX: at.left, clientY: at.top });
    e.dataTransfer = { getData: () => '', files: [], types: ['text/html'] };
    view.dom.dispatchEvent(e);
    expect(text()).toMatch(/ShOneelves/);
  });
});
