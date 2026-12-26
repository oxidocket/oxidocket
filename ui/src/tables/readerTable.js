// SPDX-License-Identifier: MPL-2.0

// A table of the reading view that its reader can sort and filter. The
// controls are built here, after the text was sanitised (lib/markdown.js);
// nothing a text says makes one. Rows that are filtered out leave the
// document, so copying, printing and searching the page take what is shown.
import { icons } from '../components/icons.js';
import { FILTER_FROM, columnValues, kindOf, orderInWords, sortOrder } from '../lib/tableSort.js';

/** @typedef {{ column: number, dir: 'asc'|'desc' }} Sort */
/** @typedef {{ values: string[] } | { text: string }} Filter */
/** @typedef {{ sort: Sort|null, filters: Record<number, Filter> }} Choice a reader's, as plain data */

/** Up to so many different values can be picked from a list. */
const FEW = 12;

const fold = (text) => text.normalize('NFKD').replace(/\p{M}/gu, '').toLowerCase();

const el = (tag, className, attrs = {}) => {
  const node = document.createElement(tag);
  node.className = className;
  for (const [name, value] of Object.entries(attrs)) node.setAttribute(name, value);
  return node;
};

const button = (className, icon, attrs) => {
  const node = el('button', className, { type: 'button', ...attrs });
  node.innerHTML = `<svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">${icons[icon]}</svg>`;
  return node;
};

/** What a cell says; an image says its name. */
const textOf = (cell) => (cell ? cell.textContent.trim() || [...cell.querySelectorAll('img')].map((img) => img.alt).join(' ') : '');

const COMPARE = { '<': (a, b) => a < b, '<=': (a, b) => a <= b, '≤': (a, b) => a <= b, '>': (a, b) => a > b, '>=': (a, b) => a >= b, '≥': (a, b) => a >= b };

export class ReaderTable {
  /** @type {Choice} */ choice = { sort: null, filters: {} };
  /** How many rows are shown. */
  shown;
  #columns;

  /**
   * @param {HTMLTableElement} table in the `md-grid` it is rendered in
   * @param {{ onsort: () => void, onfilter: (column: number, button: HTMLElement) => void, onclear: () => void }} on
   */
  constructor(table, on) {
    this.table = table;
    this.body = table.tBodies[0];
    this.rows = [...(this.body?.rows ?? [])];
    this.shown = this.rows.length;
    this.heads = [...table.tHead.rows[0].cells];
    this.#columns = this.heads.map((head, i) => ({ name: textOf(head) || `column ${i + 1}` }));
    const by = this.heads.findIndex((head) => head.hasAttribute('aria-sort'));
    /** The order the author saved. @type {Sort|null} */
    this.saved = by < 0 ? null : { column: by, dir: this.heads[by].getAttribute('aria-sort') === 'descending' ? 'desc' : 'asc' };
    if (this.saved) this.#columns[by].kind = /\bmd-by-(\w+)/.exec(this.heads[by].className)?.[1];
    /** Tells the tables of a text apart, also after the text around them changed. */
    this.name = JSON.stringify(this.#columns.map(({ name }) => name));
    this.sortable = this.rows.length > 1;
    this.filterable = this.rows.length >= FILTER_FROM;
    if (this.sortable) this.#build(on);
  }

  #build(on) {
    const grid = this.table.parentElement;
    this.pane = el('div', 'md-pane');
    this.pane.append(this.table);
    // WebKit scrolls a focused box with the arrow keys only now and then.
    this.pane.onkeydown = (e) => {
      const step = { ArrowLeft: -80, ArrowRight: 80 }[e.key];
      if (!step || e.target !== this.pane || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
      e.preventDefault();
      this.pane.scrollLeft += step;
    };
    this.bar = el('div', 'md-rows');
    this.bar.hidden = true;
    const all = el('button', 'md-all', { type: 'button' });
    all.textContent = 'Show all rows';
    all.onclick = on.onclear;
    this.count = el('span', '');
    this.bar.append(this.count, all);
    grid.append(this.pane, this.bar);
    grid.classList.add('md-live');
    // In a panel that scrolls by itself, the header goes to its edge: no top bar covers it.
    for (let box = grid.parentElement; box && box !== document.body; box = box.parentElement) {
      const { overflowY, paddingTop } = getComputedStyle(box);
      if (/auto|scroll/.test(overflowY)) {
        grid.style.setProperty('--md-top', `-${paddingTop || '0px'}`);
        break;
      }
    }
    this.heads.forEach((head, column) => {
      const { name } = this.#columns[column];
      // Else the names of the buttons are read as part of the header, at every cell.
      head.setAttribute('aria-label', name);
      const sort = button('md-sort', 'arrow-up', { 'aria-label': `Sort by ${name}`, title: `Sort by ${name}` });
      sort.onclick = () => {
        this.sortBy(column);
        on.onsort();
      };
      head.append(sort);
      if (!this.filterable) return;
      const filter = button('md-filter', 'filter', { 'aria-label': `Filter by ${name}`, 'aria-haspopup': 'dialog', 'aria-expanded': 'false' });
      filter.onclick = () => on.onfilter(column, filter);
      head.append(filter);
    });
    this.#fit();
    // In the next frame: fitting changes the size of what is observed.
    this.observer = new ResizeObserver(() => requestAnimationFrame(() => this.#fit()));
    this.observer.observe(this.pane);
    this.observer.observe(this.table);
  }

  /** A table wider than its place scrolls, also with the keyboard; else its header can stay in sight. */
  #fit() {
    const width = this.pane.clientWidth;
    if (this.width !== undefined && width !== this.width) this.#hold(false);
    this.width = width;
    const wide = this.table.offsetWidth > width + 1;
    this.pane.parentElement?.classList.toggle('md-wide', wide);
    const attrs = { tabindex: '0', role: 'region', 'aria-label': `Table: ${this.#columns.map(({ name }) => name).join(', ')}` };
    for (const [name, value] of Object.entries(attrs)) wide ? this.pane.setAttribute(name, value) : this.pane.removeAttribute(name);
  }

  /** While rows are hidden, the columns keep their widths: what is clicked does not move away. */
  #hold(on) {
    if (on === !!this.held) return;
    this.held = on;
    const widths = this.heads.map((head) => head.getBoundingClientRect().width);
    this.heads.forEach((head, i) => (head.style.width = on ? `${widths[i]}px` : ''));
    this.table.style.minWidth = on ? `${widths.reduce((a, b) => a + b, 0)}px` : '';
  }

  column(i) {
    const column = this.#columns[i];
    column.texts ??= this.rows.map((row) => textOf(row.cells[i]));
    column.kind ??= kindOf(column.texts);
    return column;
  }

  /** Its cells say something else now, such as the title a page has. */
  reread() {
    this.#columns.forEach((column, i) => {
      column.texts = undefined;
      // What the author sorted by keeps its kind.
      if (i !== this.saved?.column) column.kind = undefined;
    });
    if (this.isChosen) this.#show();
  }

  /** The different values of a column with their number of rows, in order; null when there are too many to pick from. */
  valuesOf(i) {
    const { texts, kind } = this.column(i);
    const counts = new Map();
    for (const text of texts) {
      counts.set(text, (counts.get(text) ?? 0) + 1);
      if (counts.size > FEW) return null;
    }
    const values = [...counts.keys()];
    return sortOrder(values, { dir: 'asc', type: kind, own: true }).map((n) => ({ value: values[n], count: counts.get(values[n]) }));
  }

  /** The order that is shown. */
  get sort() {
    return this.choice.sort ?? this.saved;
  }

  /** Ascending, descending, and back to the author's order. */
  sortBy(column) {
    const steps = [{ column, dir: 'asc' }, { column, dir: 'desc' }, null].filter((step) => !step || column !== this.saved?.column || step.dir !== this.saved.dir);
    const now = steps.findIndex((step) => (step ? step.column === this.choice.sort?.column && step.dir === this.choice.sort.dir : !this.choice.sort));
    // From the order of another column, or the author's: the first step.
    const from = now >= 0 && (steps[now] || column === this.saved?.column) ? now : -1;
    this.choice = { ...this.choice, sort: steps[(from + 1) % steps.length] };
    this.#show();
  }

  /** @param {Filter|null} filter */
  filterBy(column, filter) {
    const { [column]: _, ...others } = this.choice.filters;
    this.choice = { ...this.choice, filters: filter ? { ...others, [column]: filter } : others };
    this.#show();
  }

  showAll() {
    this.choice = { ...this.choice, filters: {} };
    this.#show();
  }

  /** Take up a choice made before, as far as it fits this table. @param {Choice} choice */
  restore({ sort, filters }) {
    const fits = (column) => Number.isInteger(Number(column)) && Number(column) >= 0 && Number(column) < this.heads.length;
    this.choice = {
      sort: this.sortable && sort && fits(sort.column) ? sort : null,
      filters: this.filterable ? Object.fromEntries(Object.entries(filters ?? {}).filter(([column]) => fits(column))) : {},
    };
    if (this.isChosen) this.#show();
  }

  get isChosen() {
    return !!this.choice.sort || this.isFiltered;
  }
  get isFiltered() {
    return Object.keys(this.choice.filters).length > 0;
  }

  /** @returns {(row: number) => boolean} */
  #test(column, filter) {
    const { texts, kind } = this.column(column);
    if ('values' in filter) return (row) => filter.values.includes(texts[row]);
    const [, sign, operand] = /^\s*(<=|>=|[<>≤≥])\s*(\S.*)$/.exec(filter.text) ?? [];
    if (sign && kind !== 'text') {
      const values = columnValues(texts, kind, operand);
      const limit = values.pop();
      if (limit !== null) return (row) => values[row] !== null && COMPARE[sign](values[row], limit);
    }
    const wanted = fold(filter.text.trim());
    return (row) => fold(texts[row]).includes(wanted);
  }

  #show() {
    this.#hold(this.isFiltered);
    const { sort } = this.choice;
    const tests = Object.entries(this.choice.filters).map(([column, filter]) => this.#test(Number(column), filter));
    const order = sort ? sortOrder(this.column(sort.column).texts, { dir: sort.dir, type: this.column(sort.column).kind, own: true }) : this.rows.map((_, i) => i);
    const rows = document.createDocumentFragment();
    this.shown = 0;
    for (const i of order) {
      if (!tests.every((test) => test(i))) continue;
      rows.append(this.rows[i]);
      this.shown++;
    }
    this.body.replaceChildren(rows);
    this.heads.forEach((head, column) => {
      if (this.sort?.column === column) head.setAttribute('aria-sort', this.sort.dir === 'desc' ? 'descending' : 'ascending');
      else head.removeAttribute('aria-sort');
      const on = column in this.choice.filters;
      head.classList.toggle('md-filtered', on);
      head.querySelector(':scope > .md-filter')?.setAttribute('aria-label', `Filter by ${this.#columns[column].name}${on ? ' (on)' : ''}`);
    });
    this.bar.hidden = !this.isFiltered;
    this.count.textContent = this.rowsInWords;
  }

  get rowsInWords() {
    const all = this.rows.length.toLocaleString();
    if (!this.isFiltered) return `Showing all ${all} rows`;
    return this.shown ? `Showing ${this.shown.toLocaleString()} of ${all} rows` : `None of ${all} rows match`;
  }

  get orderInWords() {
    const { sort } = this;
    if (!sort) return 'In the author’s order';
    const { name, kind } = this.column(sort.column);
    return `Sorted by ${name}, ${orderInWords(kind, sort.dir)}${this.choice.sort ? '' : ', the author’s order'}`;
  }

  /** The control of a column: 'sort' or 'filter'. */
  control(column, which) {
    return this.heads[column]?.querySelector(`:scope > .md-${which}`);
  }

  destroy() {
    this.observer?.disconnect();
  }
}
