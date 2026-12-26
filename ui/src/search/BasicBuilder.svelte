<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Basic search: pick values per field and type words; it writes the OQL.
  // Values come from /search/suggest, so they are exactly what the
  // advanced editor would offer (statuses, people, projects you can see).
  import Icon from '../components/Icon.svelte';
  import Menu from '../components/Menu.svelte';
  import PickButton from '../issues/PickButton.svelte';
  import { api } from '../lib/api.js';
  import { BASIC_FIELDS, BASIC_ORDERS, ME, NOBODY, emptyBasic } from '../lib/oql/builder.js';
  import { patiently } from '../lib/oql/retry.js';

  /** @type {{ value: import('../lib/oql/builder.js').Basic, onchange: (b: any) => void, onrun?: () => void }} */
  let { value, onchange, onrun } = $props();

  const LABEL = { project: 'Project', type: 'Type', status: 'Status', priority: 'Priority', assignee: 'Assignee', label: 'Label' };
  const ORDER_LABEL = { created: 'Created', updated: 'Updated', priority: 'Priority', due: 'Due date', rank: 'Rank', key: 'Key' };

  /** field -> picker items */
  let options = $state({});

  async function load(field, prefix = '') {
    const typed = prefix.trim().replaceAll('"', '');
    const oql = `${field} IN (${typed ? `"${typed}` : ''}`;
    try {
      const res = await patiently(() => api.get(`/search/suggest?oql=${encodeURIComponent(oql)}`));
      const items = res.suggestions
        .filter((s) => s.kind === 'value' || (field === 'assignee' && s.kind === 'function' && s.label === 'me()'))
        .map((s) => ({ id: s.kind === 'function' ? ME : s.label, label: s.kind === 'function' ? 'Me' : s.label, hint: s.detail ?? undefined }));
      if (field === 'assignee' && !typed) items.push({ id: NOBODY, label: 'Nobody', hint: 'Unassigned' });
      options = { ...options, [field]: items };
    } catch {
      /* keep what we have */
    }
  }

  const set = (field, v) => onchange({ ...value, [field]: v });
  const named = (field, v) => options[field]?.find((o) => o.id === v)?.label ?? (v === NOBODY ? 'Nobody' : v === ME ? 'Me' : v);
  const summary = (field) => {
    const vs = value[field];
    if (!vs.length) return LABEL[field];
    return vs.length === 1 ? `${LABEL[field]}: ${named(field, vs[0])}` : `${LABEL[field]}: ${vs.length}`;
  };
  // The picker lists the chosen values even before suggestions load.
  const itemsFor = (field) => {
    const have = options[field] ?? [];
    const extra = value[field].filter((v) => !have.some((o) => o.id === v)).map((v) => ({ id: v, label: named(field, v) }));
    return [...extra, ...have];
  };

  let timer;
  function onText(e) {
    const text = e.currentTarget.value;
    clearTimeout(timer);
    timer = setTimeout(() => set('text', text), 300);
  }
  $effect(() => () => clearTimeout(timer));
  const any = $derived(BASIC_FIELDS.some((f) => value[f].length) || !!value.text || !!value.order);
</script>

<div class="basic" role="group" aria-label="Basic search">
  <label class="words">
    <Icon name="search" size={16} />
    <span class="visually-hidden">Words</span>
    <input
      type="search"
      value={value.text}
      placeholder="Words in the summary, description or comments"
      oninput={onText}
      onkeydown={(e) => {
        if (e.key === 'Enter' && !e.isComposing && e.keyCode !== 229) {
          clearTimeout(timer);
          onchange({ ...value, text: e.currentTarget.value });
          onrun?.();
        }
      }}
    />
  </label>
  <div class="chips">
    {#each BASIC_FIELDS as field (field)}
      <PickButton
        variant="chip"
        label="Choose {LABEL[field].toLowerCase()}"
        multi
        live
        items={itemsFor(field)}
        value={value[field]}
        localFilter={false}
        onopen={() => load(field)}
        onquery={(q) => load(field, q)}
        create={field === 'label' ? (t) => (t.trim() ? { id: t.trim(), label: t.trim() } : null) : undefined}
        emptyText="Nothing matches"
        onselect={(v) => set(field, v)}
      >
        <span class:on={value[field].length}>{summary(field)}</span><Icon name="chevron-down" size={14} />
      </PickButton>
    {/each}
    <Menu
      label="Sort results"
      width={210}
      items={[
        { label: 'Best guess (newest first)', checked: !value.order, onSelect: () => set('order', null) },
        { separator: true },
        ...BASIC_ORDERS.flatMap((f) => [
          { label: `${ORDER_LABEL[f]}, ascending`, checked: value.order?.field === f && value.order.dir === 'ASC', onSelect: () => set('order', { field: f, dir: 'ASC' }) },
          { label: `${ORDER_LABEL[f]}, descending`, checked: value.order?.field === f && value.order.dir === 'DESC', onSelect: () => set('order', { field: f, dir: 'DESC' }) },
        ]),
      ]}
    >
      {#snippet trigger()}
        <span class="sort"><Icon name="sort" size={14} />{value.order ? `${ORDER_LABEL[value.order.field]} ${value.order.dir === 'ASC' ? 'ascending' : 'descending'}` : 'Sort'}</span>
      {/snippet}
    </Menu>
    {#if any}
      <button type="button" class="clear" onclick={() => onchange(emptyBasic())}>Clear</button>
    {/if}
  </div>
</div>

<style>
  .basic {
    display: grid;
    gap: var(--space-2-5);
  }
  .words {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: 0 var(--space-3);
    min-height: 42px;
    background: var(--surface-2);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-md);
    color: var(--text-muted);
  }
  .words:focus-within {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 28%, transparent);
    background: var(--surface);
  }
  .words input {
    flex: 1;
    min-width: 0;
    height: 40px;
    border: 0;
    background: none;
    color: var(--text);
    font-size: var(--text-md);
  }
  .words input:focus-visible {
    outline: none;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1-5);
  }
  .on {
    color: var(--accent);
    font-weight: var(--weight-medium);
  }
  .sort {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  .clear {
    border: 0;
    background: none;
    color: var(--text-muted);
    font-size: var(--text-sm);
    text-decoration: underline;
    text-underline-offset: 3px;
    cursor: pointer;
  }
  .clear:hover {
    color: var(--text);
  }
</style>
