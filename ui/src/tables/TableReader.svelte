<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Sorting and filtering for the tables of one rendered text
  // (issues/Markdown.svelte loads this when there is one). What a reader
  // chooses is never written to the text. It stays when the text changes under
  // them, and with the entry in the browser's history: also after Back and a
  // reload, but not when the page is opened anew. The entry has only a random
  // name for it: the words themselves are kept like drafts, for this person.
  import { untrack } from 'svelte';
  import '../styles/tables.css';
  import { keepForPerson, keptForPerson } from '../lib/drafts.js';
  import { ReaderTable } from './readerTable.js';
  import TableFilter from './TableFilter.svelte';

  /** `box`: the element that shows `html`, the rendered `source`. @type {{ box: HTMLElement, html: string, source: string }} */
  let { box, html, source } = $props();

  /** @type {Map<string, ReaderTable>} */
  let tables = $state.raw(new Map());
  let said = $state('');
  /** The filter that is open. @type {{ key: string, column: number }|null} */
  let open = $state.raw(null);
  const openTable = $derived(open && tables.get(open.key));

  // ---- what was chosen, by table ------------------------------------------
  const address = () => location.pathname + location.search;
  const idOf = (text) => {
    let hash = 0;
    for (let i = 0; i < text.length; i++) hash = (Math.imul(hash, 31) + text.charCodeAt(i)) | 0;
    return `${text.length}-${hash}`;
  };
  let id = '';
  let at = '';
  /** @type {Record<string, import('./readerTable.js').Choice>} */
  let chosen = {};

  const kept = (name) => `tables.${name}`;
  const newName = () => [...crypto.getRandomValues(new Uint32Array(4))].map((n) => n.toString(36)).join('');

  /** Keep the choices, and their name in this entry of the browser's history. */
  function keep(before = id) {
    const { [before]: name = newName(), ...others } = history.state?.tables ?? {};
    const any = Object.keys(chosen).length > 0;
    keepForPerson(kept(name), any ? JSON.stringify(chosen) : null);
    if (!any && !history.state?.tables) return;
    history.replaceState({ ...history.state, tables: any ? { ...others, [id]: name } : others }, '');
  }
  /** What was chosen here before, if it was the same person. */
  function recall() {
    try {
      return JSON.parse(keptForPerson(kept(history.state?.tables?.[id]))) ?? {};
    } catch {
      return {};
    }
  }

  /** The text is another: the same one after a change, or that of another page. */
  function turnTo(text) {
    const before = id;
    id = idOf(text);
    if (id === before && at === address()) return;
    const isChange = before && at === address();
    at = address();
    if (isChange) {
      if (Object.keys(chosen).length) keep(before);
    } else {
      chosen = recall();
      open = null;
    }
  }

  // ---- the tables -----------------------------------------------------------
  /** The control that had the focus when the text was drawn again. */
  let focused = null;
  /** Called before the text is drawn again. */
  export function hold() {
    const button = document.activeElement?.closest?.('.md-sort, .md-filter');
    const found = button && [...tables].find(([, table]) => table.table.contains(button));
    focused = found ? { key: found[0], column: found[1].heads.indexOf(button.parentElement), which: button.className.slice(3) } : null;
  }

  function changed(key, words) {
    const table = tables.get(key);
    const { [key]: _, ...others } = chosen;
    chosen = table.isChosen ? { ...others, [key]: table.choice } : others;
    keep();
    said = words;
  }

  function enhance() {
    turnTo(source);
    const found = new Map();
    const seen = {};
    for (const node of box.querySelectorAll('.md-grid > table')) {
      let key = '';
      const table = new ReaderTable(node, {
        onsort: () => changed(key, table.orderInWords),
        onfilter: (column) => (open = open?.key === key && open.column === column ? null : { key, column }),
        onclear: () => {
          const [column] = Object.keys(table.choice.filters);
          table.showAll();
          changed(key, table.rowsInWords);
          open = null;
          table.control(Number(column), 'filter')?.focus();
        },
      });
      seen[table.name] = (seen[table.name] ?? 0) + 1;
      key = `${table.name}${seen[table.name]}`;
      found.set(key, table);
      if (chosen[key]) table.restore(chosen[key]);
    }
    tables = found;
    if (open && !found.get(open.key)?.filterable) open = null;
    if (focused) found.get(focused.key)?.control(focused.column, focused.which)?.focus({ preventScroll: true });
    focused = null;
    return () => found.forEach((table) => table.destroy());
  }
  $effect(() => {
    void [html, box];
    return untrack(enhance);
  });

  $effect(() => {
    const reread = () => tables.forEach((table) => table.reread());
    box.addEventListener('reworded', reread);
    return () => box.removeEventListener('reworded', reread);
  });

  $effect(() => {
    const button = openTable?.control(open.column, 'filter');
    button?.setAttribute('aria-expanded', 'true');
    return () => button?.setAttribute('aria-expanded', 'false');
  });

  function filter(by) {
    openTable.filterBy(open.column, by);
    changed(open.key, openTable.rowsInWords);
  }
  function close(returnFocus) {
    const button = openTable?.control(open.column, 'filter');
    open = null;
    if (returnFocus) button?.focus();
  }
</script>

<div class="visually-hidden" role="status">{said}</div>
{#if openTable}
  {#key open}
    <TableFilter
      name={openTable.column(open.column).name}
      kind={openTable.column(open.column).kind}
      values={openTable.valuesOf(open.column)}
      chosen={openTable.choice.filters[open.column] ?? null}
      anchor={openTable.control(open.column, 'filter')}
      onchange={filter}
      onclose={close}
    />
  {/key}
{/if}
