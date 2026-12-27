// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

// Pictures and files that are dropped stand between blocks, where the line shows.
import { NodeSelection } from '@milkdown/prose/state';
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
beforeAll(fakeLayout);
afterEach(() => {
  rich?.destroy();
  document.body.replaceChildren();
});
async function mount(value) {
  const root = document.body.appendChild(document.createElement('div'));
  rich = await mountRich({ root, value, attributes: () => ({}), remoteImages: () => false, lookup: () => null, onkey: () => false, onselect: () => {}, onchange: () => {} });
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
  const at = node === null ? find((n) => n.attrs.ref === B || n.type.name === 'paragraph' && !n.childCount) : node + rich.view.state.doc.nodeAt(node).text.indexOf(word) + 2;
  rich.view.posAtCoords = () => ({ pos: at, inside: node === null ? at : -1 });
  rich.view.nodeDOM = () => ({ getBoundingClientRect: () => new DOMRect(0, 0, 100, 100) });
  return { left: 5, top: half === 'upper' ? 20 : 80 };
}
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
  it('the line shows that place', async () => {
    await mount('# One\n\n## Shelves\n\nText');
    const parent = document.body.firstChild;
    Object.defineProperty(rich.view.dom, 'offsetParent', { value: parent });
    const at = point('Shelves', 'lower');
    rich.aim(at);
    const line = document.querySelector('.drop-cursor');
    expect(line.classList.contains('prosemirror-dropcursor-block')).toBe(true);
    rich.aim(null);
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
  });
  it('a card goes before the text, out of a column too', async () => {
    await mount(`Shelves\n\n::::columns\n:::column\n${CARD}\n:::\n:::column\nTwo\n:::\n::::`);
    move((n) => n.attrs.ref === B, 'Shelves', 'upper');
    expect(text()).toMatch(new RegExp(`^${CARD.replace(/[[\]{}]/g, '\\$&')}\n\nShelves\n\n::::columns`));
    expect(text().match(/:::column\n/g)).toHaveLength(2);
  });
  it('words go where they are dropped', async () => {
    await mount('One word\n\nShelves');
    const { view } = rich;
    const from = find((n) => n.isText);
    const { TextSelection } = await import('@milkdown/prose/state');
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
