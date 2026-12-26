// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fakeLayout } from '../editor/testing.js';
import Markdown from '../issues/Markdown.svelte';
import { setDraftOwner } from '../lib/drafts.js';

const table = (rows, attrs) => {
  const text = ['| Name | Price |', '|---|---:|', ...rows.map((r) => `| ${r.join(' | ')} |`)].join('\n');
  return attrs === undefined ? text : `:::table${attrs}\n${text}\n:::`;
};
const ROWS = [['Desk', '$1,200'], ['[Lamp](/lamp)', '$35'], ['Chair', '—'], ['Shelf', '$240'], ['Desk', '$90'], ['Rug', '']];

let app;
const props = $state({ source: '' });
async function show(source) {
  props.source = source;
  app = mount(Markdown, { target: document.body, props });
  await vi.waitFor(() => expect(document.querySelector('.md-live')).not.toBeNull());
  flushSync();
}
async function leave() {
  await unmount(app);
  app = null;
}
const all = (selector) => [...document.querySelectorAll(selector)];
const column = (n, nth = 0) => [...all('table')[nth].tBodies[0].rows].map((row) => row.cells[n].textContent);
const click = (el) => {
  el.click();
  flushSync();
};
const sort = (n) => click(all('table')[0].rows[0].cells[n].querySelector('.md-sort'));
const openFilter = (n) => click(all('table')[0].rows[0].cells[n].querySelector('.md-filter'));
const status = () => document.querySelector('[role=status]').textContent;
const type = (text) => {
  const input = document.querySelector('[role=dialog] input[type=text]');
  input.value = text;
  input.dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
};
const pick = (label) => click(all('[role=dialog] label').find((l) => l.textContent.includes(label)).querySelector('input'));

beforeEach(() => {
  fakeLayout();
  sessionStorage.clear();
  setDraftOwner('ada');
  history.replaceState(null, '', '/issues/OXI-1');
});
afterEach(async () => {
  if (app) await leave();
  document.body.replaceChildren();
});

describe('sorting', () => {
  it('goes up, down and back to the author’s order, and says so', async () => {
    await show(table(ROWS));
    const written = column(1);
    const head = all('th')[1];
    expect(head.hasAttribute('aria-sort')).toBe(false);
    sort(1);
    expect(column(1)).toEqual(['$35', '$90', '$240', '$1,200', '—', '']);
    expect(head.getAttribute('aria-sort')).toBe('ascending');
    expect(status()).toBe('Sorted by Price, smallest first');
    sort(1);
    expect(column(1)).toEqual(['$1,200', '$240', '$90', '$35', '—', '']);
    expect(head.getAttribute('aria-sort')).toBe('descending');
    sort(1);
    expect(column(1)).toEqual(written);
    expect(head.hasAttribute('aria-sort')).toBe(false);
    expect(status()).toBe('In the author’s order');
  });

  it('starts from the order the author saved, with the author’s kind', async () => {
    await show(table(ROWS, '{sort=2 dir=desc type=number}'));
    const saved = column(1);
    expect(saved[0]).toBe('$1,200');
    sort(1);
    expect(column(1)[0]).toBe('$35');
    sort(1);
    expect(column(1)).toEqual(saved);
    sort(0);
    expect(all('th').map((th) => th.getAttribute('aria-sort'))).toEqual(['ascending', null]);
    sort(1);
    expect(column(1)[0]).toBe('$35');
  });

  it('moves the cells themselves: links and chips keep working', async () => {
    await show(table(ROWS));
    const link = document.querySelector('td a');
    sort(0);
    expect(document.querySelector('td a')).toBe(link);
  });

  it('leaves tables with one row alone, and offers filters only from five', async () => {
    await show(`${table(ROWS.slice(0, 1))}\n\n${table(ROWS.slice(0, 4))}\n\n${table(ROWS.slice(0, 5))}`);
    expect(all('table').map((t) => [t.querySelectorAll('.md-sort').length, t.querySelectorAll('.md-filter').length])).toEqual([[0, 0], [2, 0], [2, 2]]);
  });
});

describe('filtering', () => {
  it('picks from few values, counts what is shown and shows all again', async () => {
    await show(table(ROWS));
    openFilter(0);
    expect(all('[role=dialog] label').map((l) => l.textContent.replace(/\s+/g, ' ').trim())).toEqual(['Chair 1', 'Desk 2', 'Lamp 1', 'Rug 1', 'Shelf 1']);
    pick('Desk');
    expect(column(1)).toEqual(['$1,200', '$90']);
    expect(document.querySelector('.md-rows').hidden).toBe(false);
    expect(document.querySelector('.md-rows').textContent).toContain('Showing 2 of 6 rows');
    expect(status()).toBe('Showing 2 of 6 rows');
    pick('Rug');
    expect(column(0)).toEqual(['Desk', 'Desk', 'Rug']);
    click(document.querySelector('.md-all'));
    expect(column(0)).toHaveLength(6);
    expect(document.querySelector('.md-rows').hidden).toBe(true);
    expect(document.querySelector('[role=dialog]')).toBeNull();
    expect(document.activeElement).toBe(all('.md-filter')[0]);
  });

  it('keeps the width of the columns while rows are hidden', async () => {
    await show(table(ROWS));
    const [head] = all('th');
    vi.spyOn(head, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 123, 20));
    openFilter(0);
    pick('Desk');
    expect(head.style.width).toBe('123px');
    click(document.querySelector('.md-all'));
    expect(head.style.width).toBe('');
  });

  it('takes filtered rows out of the document, and goes together with an order', async () => {
    await show(table(ROWS));
    openFilter(0);
    pick('Desk');
    pick('Shelf');
    sort(1);
    expect(column(1)).toEqual(['$90', '$240', '$1,200']);
    expect(document.body.textContent).not.toContain('$35');
  });

  it('types where there are many values: words without accents or case, or a comparison', async () => {
    await show(table(Array.from({ length: 30 }, (_, i) => [i === 7 ? 'Café Noir' : `Item ${i}`, `$${i * 10}`])));
    openFilter(0);
    type('CAFE n');
    expect(column(0)).toEqual(['Café Noir']);
    type('zzz');
    expect(document.querySelector('.md-rows').textContent).toContain('None of 30 rows match');
    type('');
    expect(column(0)).toHaveLength(30);
    openFilter(1);
    type('> $270');
    expect(column(1)).toEqual(['$280', '$290']);
    type('<=10');
    expect(column(1)).toEqual(['$0', '$10']);
  });
});

describe('what a reader chose', () => {
  it('stays when the text changes, for the table with the same header', async () => {
    await show(table(ROWS));
    sort(1);
    openFilter(0);
    pick('Desk');
    all('.md-sort')[1].focus();
    props.source = `New words.\n\n${table([...ROWS, ['Desk', '$5']])}`;
    flushSync();
    expect(column(1)).toEqual(['$5', '$90', '$1,200']);
    expect(document.activeElement).toBe(all('.md-sort')[1]);
    props.source = '| Other | Price |\n|---|---|\n| b | 2 |\n| a | 1 |';
    flushSync();
    expect(column(1)).toEqual(['2', '1']);
  });

  it('is there after Back and a reload, not on a new visit, and not in another text', async () => {
    await show(table(ROWS));
    sort(1);
    const { state } = history;
    await leave();
    await show(table(ROWS));
    expect(column(1)[0]).toBe('$35');
    await leave();
    history.pushState(null, '', '/issues/OXI-1');
    await show(table(ROWS));
    expect(column(1)[0]).toBe('$1,200');
    sort(1);
    history.replaceState(state, '', '/issues/OXI-2');
    props.source = table([...ROWS, ['Bed', '$1']]);
    flushSync();
    expect(column(1)[0]).toBe('$1,200');
  });

  it.each([99, 2, -1, 0.5])('is left out where it does not fit the table: column %s', async (column_) => {
    await show(table(ROWS));
    sort(1);
    const [kept] = Object.keys(sessionStorage).filter((k) => sessionStorage.getItem(k).includes('sort'));
    const stored = JSON.parse(sessionStorage.getItem(kept));
    for (const key of Object.keys(stored)) stored[key] = { sort: { column: column_, dir: 'asc' }, filters: { [column_]: { text: 'x' } } };
    sessionStorage.setItem(kept, JSON.stringify(stored));
    await leave();
    const warned = vi.spyOn(console, 'warn');
    await show(table(ROWS));
    expect(column(1)[0]).toBe('$1,200');
    expect(column(1)).toHaveLength(6);
    // The controls are there, and work.
    expect(warned).not.toHaveBeenCalled();
    expect(document.querySelector('.md-rows').hidden).toBe(true);
    sort(1);
    expect(column(1)[0]).toBe('$35');
  });

  it('leaves the rest of the history entry alone, and none of its words in it', async () => {
    history.replaceState({ scroll: 7 }, '');
    await show(table(ROWS));
    openFilter(0);
    pick('Desk');
    expect(history.state.scroll).toBe(7);
    expect(JSON.stringify(history.state)).not.toMatch(/Desk|Name|Price/);
  });

  it('is not there for the next person in the tab', async () => {
    await show(table(ROWS));
    openFilter(0);
    pick('Desk');
    await leave();
    setDraftOwner(null);
    expect(JSON.stringify({ ...sessionStorage })).not.toContain('Desk');
    setDraftOwner('grace');
    await show(table(ROWS));
    expect(column(0)).toHaveLength(6);
  });

  it('is kept for each of two tables with the same header', async () => {
    await show(`${table(ROWS)}\n\n${table(ROWS)}`);
    click(all('table')[1].rows[0].cells[1].querySelector('.md-sort'));
    await leave();
    await show(`${table(ROWS)}\n\n${table(ROWS)}`);
    expect([column(1, 0)[0], column(1, 1)[0]]).toEqual(['$1,200', '$35']);
  });
});

it('marks what is on, and reads the names of images', async () => {
  await show(table([['![Oak](/a.png)', '1'], ['![Ash](/b.png)', '2'], ['Elm', '3'], ['Fir', '4'], ['Yew', '5']], '{sort=2 type=number}'));
  expect(all('th')[1].className).toContain('md-by-number');
  openFilter(0);
  pick('Ash');
  expect(all('.md-filter').map((b) => b.getAttribute('aria-label'))).toEqual(['Filter by Name (on)', 'Filter by Price']);
  expect(column(1)).toEqual(['2']);
});

it('lists up to twelve values, and takes typed words for more', async () => {
  const rows = (n) => table(Array.from({ length: n }, (_, i) => [`v${i}`, '1']));
  await show(rows(12));
  openFilter(0);
  expect(all('[role=dialog] input[type=checkbox]')).toHaveLength(12);
  await leave();
  await show(rows(13));
  openFilter(0);
  expect(all('[role=dialog] input[type=checkbox]')).toHaveLength(0);
});

it('makes no control from what a text says', async () => {
  await show(`<button class="md-sort">x</button> <div class="md-rows md-live">y</div>\n\n${table([['<button class="md-filter">a</button>', '1'], ['b', '2']])}`);
  expect(all('.md-sort, .md-filter')).toHaveLength(2);
  expect(all('.md-live, .md-rows')).toHaveLength(2);
});
