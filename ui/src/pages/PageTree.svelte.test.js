// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The tree as a keyboard and a screen reader meet it.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { fakeLayout } from '../editor/testing.js';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), post: vi.fn(), patch: vi.fn(), delete: vi.fn(), list: vi.fn(async () => []) } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));

const { api } = await import('../lib/api.js');
const { pageTree } = await import('../state/pageTrees.svelte.js');
const { default: PageTree } = await import('./PageTree.svelte');

const node = (id, parent_id, rank, title) => ({ id, short_id: `${id}2345678`.slice(0, 8), parent_id, rank, title, slug: title.toLowerCase(), updated_at: '2026-01-01T00:00:00Z' });
let n = 0;
let component;
let home;

async function open(more = {}, props = {}) {
  const key = `T${++n}`;
  home = { base: { project: key }, ref: key, name: 'Team', store: pageTree(key), canEdit: true, mayWrite: true, isAdmin: false, project: key, ...more };
  await home.store.load();
  component = mount(PageTree, { target: document.body, props: { home, label: 'Pages', ...props } });
  flushSync();
}
const items = () => [...document.querySelectorAll('[role=treeitem]')];
const names = () => items().sort((a, b) => parseInt(a.style.top) - parseInt(b.style.top)).map((e) => '.'.repeat(e.ariaLevel ? e.ariaLevel - 1 : e.getAttribute('aria-level') - 1) + e.getAttribute('aria-label'));
const item = (name) => items().find((e) => e.getAttribute('aria-label') === name);
const focused = () => document.activeElement.getAttribute('aria-label');
const spoken = () => document.querySelector('[aria-live=assertive]').textContent;
async function press(...keys) {
  for (const key of keys) {
    document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));
    flushSync();
    await new Promise((r) => setTimeout(r));
  }
}

beforeEach(() => {
  fakeLayout();
  localStorage.clear();
  window.scrollBy = vi.fn();
  api.get.mockResolvedValue([node('a', null, '10', 'Guide'), node('b', 'a', '10', 'Install'), node('c', 'a', '20', 'Backups'), node('d', null, '20', 'Notes')]);
  api.post.mockImplementation(async () => ({}));
});
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
  vi.clearAllMocks();
});

describe('walking the tree', () => {
  it('has one stop for Tab, and says levels, places and what is open', async () => {
    await open();
    expect(names()).toEqual(['Guide', 'Notes']);
    expect(items().filter((e) => e.tabIndex === 0)).toHaveLength(1);
    expect(['aria-level', 'aria-posinset', 'aria-setsize', 'aria-expanded'].map((a) => item('Guide').getAttribute(a))).toEqual(['1', '1', '2', 'false']);
    expect(item('Notes').hasAttribute('aria-expanded')).toBe(false);
  });
  it('opens, enters, leaves and closes branches with the arrows', async () => {
    await open();
    item('Guide').focus();
    await press('ArrowRight');
    expect(names()).toEqual(['Guide', '.Install', '.Backups', 'Notes']);
    await press('ArrowRight', 'ArrowDown');
    expect(focused()).toBe('Backups');
    await press('ArrowLeft');
    expect(focused()).toBe('Guide');
    await press('ArrowLeft', 'End');
    expect(names()).toEqual(['Guide', 'Notes']);
    expect(focused()).toBe('Notes');
  });
  it('shows the open page, wherever it is', async () => {
    await open({}, { currentId: 'c' });
    expect(item('Backups').getAttribute('aria-current')).toBe('page');
    expect(item('Backups').tabIndex).toBe(0);
  });
});

describe('moving by keyboard', () => {
  it('shows and says each place, and moves once dropped', async () => {
    await open();
    item('Notes').focus();
    await press(' ');
    expect(spoken()).toContain('Notes picked up. Top level, position 2 of 2');
    await press('ArrowRight');
    expect(spoken()).toBe('Inside Guide, position 3 of 3');
    expect(names()).toEqual(['Guide', '.Install', '.Backups', '.Notes']);
    expect(api.post).not.toHaveBeenCalled();
    await press('ArrowUp', ' ');
    expect(api.post).toHaveBeenCalledWith('/pages/d/move', { parent_id: 'a', after_id: 'b' });
    expect(focused()).toBe('Notes');
  });
  it('puts it back when Tab or a click leads away, and leaves the focus there', async () => {
    await open();
    const button = document.body.appendChild(document.createElement('button'));
    for (const away of [() => press('Tab'), () => button.focus()]) {
      item('Notes').focus();
      await press(' ', 'ArrowRight');
      expect(names()).toEqual(['Guide', '.Install', '.Backups', '.Notes']);
      await away();
      await vi.waitFor(() => (flushSync(), expect(spoken()).toBe('Back where it was.')));
      expect(names().at(-1)).toBe('Notes');
      expect(document.querySelector('.grabbed')).toBeNull();
    }
    expect(document.activeElement).toBe(button);
    expect(api.post).not.toHaveBeenCalled();
  });
  it('puts it back with Escape', async () => {

    await open();
    item('Notes').focus();
    await press(' ', 'ArrowUp', 'Escape');
    expect(names()).toEqual(['Guide', 'Notes']);
    expect(spoken()).toBe('Back where it was.');
    expect(api.post).not.toHaveBeenCalled();
  });
});

describe('dragging', () => {
  const ROW = 30;
  /** Rows 30px high from the top of the window, 300px wide. */
  function layout() {
    const tree = document.querySelector('[role=tree]');
    tree.getBoundingClientRect = () => new DOMRect(0, 0, 300, items().length * ROW);
  }
  function pointer(type, target, x, y) {
    const e = new MouseEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y, button: 0 });
    Object.assign(e, { pointerType: 'mouse', isPrimary: true });
    target.dispatchEvent(e);
    flushSync();
  }
  async function drag(name, x, y) {
    layout();
    const row = item(name);
    pointer('pointerdown', row, 40, parseInt(row.style.top) + 15);
    pointer('pointermove', window, 60, parseInt(row.style.top) + 25);
    pointer('pointermove', window, x, y);
  }
  it('drops a page into another, where it was let go', async () => {
    await open();
    await drag('Notes', 60, 15);
    expect(document.querySelector('.inside').getAttribute('aria-label')).toBe('Guide');
    pointer('pointerup', window, 60, 15);
    await vi.waitFor(() => expect(api.post).toHaveBeenCalledWith('/pages/d/move', expect.objectContaining({ parent_id: 'a' })));
  });
  it('changes nothing with Escape, or when let go elsewhere', async () => {
    await open();
    await drag('Notes', 60, 15);
    document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    pointer('pointerup', window, 60, 15);
    // The button goes up over a row: that is not a click on it.
    const click = new MouseEvent('click', { bubbles: true, cancelable: true });
    item('Notes').querySelector('a').dispatchEvent(click);
    expect(click.defaultPrevented).toBe(true);
    await drag('Notes', 900, 15);
    pointer('pointerup', window, 900, 15);
    expect(document.querySelector('div.ghost')).toBeNull();
    expect(api.post).not.toHaveBeenCalled();
  });
});

describe('typing a name', () => {
  it('goes to the next page that starts like it', async () => {
    api.get.mockResolvedValue(['Notes', 'Backups', 'Networking', 'New hires'].map((t, i) => node(`n${i}`, null, String(i), t)));
    await open();
    item('Notes').focus();
    await press('n');
    expect(focused()).toBe('Networking');
    await press('e', 'w');
    expect(focused()).toBe('New hires');
    await new Promise((done) => setTimeout(done, 800));
    await press('b');
    expect(focused()).toBe('Backups');
    // The same letter again: the next one.
    await new Promise((done) => setTimeout(done, 800));
    await press('n', 'n');
    expect(focused()).toBe('New hires');
  });
  it('never does something to the open page instead of the row', async () => {
    const seen = vi.fn();
    window.addEventListener('keydown', seen);
    await open({}, { currentId: 'a' });
    item('Notes').focus();
    await press('m', 'e');
    expect(seen).not.toHaveBeenCalled();
    window.removeEventListener('keydown', seen);
  });
});

describe('when the focused page goes away', () => {
  const others = [node('a', null, '10', 'Guide'), node('b', 'a', '10', 'Install'), node('d', null, '20', 'Notes')];
  it('hands the focus to its neighbor', async () => {
    await open();
    home.store.expandAll();
    flushSync();
    item('Backups').focus();
    api.get.mockResolvedValue(others);
    await home.store.load({ force: true });
    await vi.waitFor(() => (flushSync(), expect(focused()).toBe('Notes')));
    api.get.mockResolvedValue(others.slice(0, 2));
    await home.store.load({ force: true });
    await vi.waitFor(() => (flushSync(), expect(focused()).toBe('Install')));
  });
  it('hands it to the page above when its branch closes', async () => {
    await open();
    home.store.expandAll();
    flushSync();
    item('Backups').focus();
    home.store.collapseAll();
    await vi.waitFor(() => (flushSync(), expect(focused()).toBe('Guide')));
  });
  it('takes no focus that was elsewhere', async () => {
    await open();
    const button = document.body.appendChild(document.createElement('button'));
    item('Notes').focus();
    button.focus();
    api.get.mockResolvedValue(others.slice(0, 2));
    await home.store.load({ force: true });
    flushSync();
    await new Promise((done) => setTimeout(done, 20));
    expect(document.activeElement).toBe(button);
  });
});

it('Delete moves the page to the trash, and the focus to its neighbor', async () => {
  await open();
  item('Guide').focus();
  await press('Delete');
  expect(api.delete).toHaveBeenCalledWith('/pages/a');
  expect(names()).toEqual(['Notes']);
  await vi.waitFor(() => expect(focused()).toBe('Notes'));
});

describe('who may change it', () => {
  it('renames in place; Escape keeps the title', async () => {
    await open();
    item('Notes').focus();
    await press('F2');
    const field = document.activeElement;
    expect(field.getAttribute('aria-label')).toBe('New title of Notes');
    field.value = 'Other';
    field.dispatchEvent(new Event('input', { bubbles: true }));
    await press('Escape');
    expect(api.patch).not.toHaveBeenCalled();
    expect(focused()).toBe('Notes');
  });
  it('offers viewers nothing that changes a page', async () => {
    await open({ canEdit: false, mayWrite: false });
    item('Notes').focus();
    await press(' ', 'ArrowUp', 'F2', 'Delete');
    expect(spoken()).toBe('');
    expect(document.querySelector('input')).toBeNull();
    expect(api.delete).not.toHaveBeenCalled();
    expect(document.body.innerHTML).not.toContain('New page inside');
  });
});

it('keeps only the rows in view in the document', async () => {
  api.get.mockResolvedValue(Array.from({ length: 3000 }, (_, i) => node(`n${i}`, null, String(i).padStart(5, '0'), `Page ${i}`)));
  await open();
  expect(items().length).toBeLessThan(80);
  expect(item('Page 0').getAttribute('aria-setsize')).toBe('3000');
});
