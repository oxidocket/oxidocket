<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A searchable popover list for choosing a status, person, priority, type,
  // labels or an issue. ARIA combobox + listbox, like the command palette.
  // It renders where it is declared, so inside a modal dialog it stays
  // interactive; it is lifted into the top layer as a popover so ancestors'
  // overflow and transforms never clip it.
  import { tick, untrack } from 'svelte';
  import Icon from '../components/Icon.svelte';
  import Avatar from '../components/Avatar.svelte';
  import { rankOptions } from '../lib/pickerRank.js';
  import { place, viewport } from '../lib/position.js';

  let uid = $props.id();

  /**
   * @typedef {{ id: string|null, label: string, hint?: string, icon?: string, iconColor?: string, dot?: string,
   *             user?: any, keywords?: string, disabled?: boolean }} PickerItem
   * @type {{ open?: boolean, anchor?: HTMLElement|null, label: string, items: PickerItem[], value?: any,
   *          multi?: boolean, placeholder?: string, emptyText?: string, width?: number,
   *          create?: (text: string) => PickerItem|null, onselect: (v: any) => void, onclose?: () => void,
   *          onquery?: (q: string) => void, localFilter?: boolean, live?: boolean }}
   */
  let {
    open = $bindable(false),
    anchor = null,
    label,
    items,
    value = null,
    multi = false,
    placeholder = 'Filter…',
    emptyText = 'Nothing matches',
    width = 280,
    create,
    onselect,
    onclose,
    onquery,
    /** false when `items` are already server search results for the query. */
    localFilter = true,
    /** Multi-select: report every toggle at once (filters) instead of on close. */
    live = false,
  } = $props();

  let query = $state('');
  let active = $state(0);
  let pos = $state({ top: 0, left: 0, placement: 'bottom-start' });
  let placed = $state(false);
  /** @type {HTMLInputElement} */ let input = $state();
  /** @type {HTMLDivElement} */ let pop = $state();
  /** @type {HTMLElement} */ let listEl = $state();
  let returnTo = null;
  let picked = $state([]);

  const selected = $derived(new Set(multi ? picked : [value]));
  const digitsPick = $derived(localFilter && !create);
  const results = $derived.by(() => {
    const q = query.trim();
    const list = q && localFilter ? rankOptions(q, items) : items;
    const extra = q && create ? create(q) : null;
    return extra && !items.some((i) => i.label.toLowerCase() === q.toLowerCase()) ? [...list, { ...extra, created: true }] : list;
  });

  $effect(() => {
    if (!open) return;
    returnTo = document.activeElement;
    query = '';
    // Only opening resets the choice; value updates while open (live mode) must not.
    picked = multi ? [...(untrack(() => value) ?? [])] : [];
    placed = false;
    tick().then(async () => {
      pop?.showPopover?.();
      const sel = results.findIndex((i) => selected.has(i.id));
      active = Math.max(0, sel);
      reposition();
      // Placed first, or focus would scroll. (Until then it is transparent and not
      // hidden: with reduced motion, what was hidden can't take focus yet.)
      await tick();
      input?.focus();
    });
  });

  // A new query starts from the best match, never from a stale position.
  $effect(() => {
    query;
    active = 0;
    untrack(() => onquery?.(query));
  });

  $effect(() => {
    if (results.length && active >= results.length) active = results.length - 1;
  });

  $effect(() => {
    if (!listEl || !open) return;
    listEl.querySelector(`[data-index="${active}"]`)?.scrollIntoView({ block: 'nearest' });
  });

  function reposition() {
    if (!pop || !anchor) return;
    pos = place(anchor.getBoundingClientRect(), { width: pop.offsetWidth, height: pop.offsetHeight }, 'bottom-start', viewport());
    placed = true;
  }

  function close(restore = true) {
    if (!open) return;
    if (multi && !live && JSON.stringify(picked) !== JSON.stringify(value ?? [])) onselect([...picked]);
    open = false;
    onclose?.();
    if (restore && returnTo?.isConnected) returnTo.focus({ preventScroll: true });
  }

  function choose(item) {
    if (!item || item.disabled) return;
    if (multi) {
      picked = picked.includes(item.id) ? picked.filter((x) => x !== item.id) : [...picked, item.id];
      if (live) onselect([...picked]);
      if (item.created) query = '';
      return;
    }
    open = false;
    onclose?.();
    if (returnTo?.isConnected) returnTo.focus({ preventScroll: true });
    if (item.id !== value) onselect(item.id);
  }

  function onKey(e) {
    const n = results.length;
    if (e.key === 'ArrowDown') active = n ? (active + 1) % n : 0;
    else if (e.key === 'ArrowUp') active = n ? (active - 1 + n) % n : 0;
    else if (e.key === 'Enter') {
      if (multi && (e.metaKey || e.ctrlKey)) close();
      else choose(results[active]);
    } else if (e.key === 'Escape') close();
    else if (e.key === 'Tab') return close(false);
    // 1-9 choose by position while nothing is typed, in short fixed lists
    // only: where you search the server or can add values, digits are text.
    else if (digitsPick && /^[1-9]$/.test(e.key) && !query && !e.metaKey && !e.ctrlKey && !e.altKey) choose(results[Number(e.key) - 1]);
    else return;
    e.preventDefault();
    e.stopPropagation();
  }

  function onWindowPointer(e) {
    if (open && !pop?.contains(e.target) && !anchor?.contains(e.target)) close(false);
  }
</script>

<svelte:window onpointerdown={onWindowPointer} onresize={() => open && reposition()} />

{#if open}
  <div
    bind:this={pop}
    class="picker"
    popover="manual"
    style:top="{pos.top}px"
    style:left="{pos.left}px"
    style:width="{width}px"
    style:opacity={placed ? null : 0}
    data-placement={pos.placement}
  >
    <div class="search">
      <Icon name="search" size={15} />
      <input
        bind:this={input}
        bind:value={query}
        role="combobox"
        aria-expanded="true"
        aria-controls="{uid}-list"
        aria-activedescendant={results.length ? `${uid}-o-${active}` : undefined}
        aria-autocomplete="list"
        aria-label={label}
        {placeholder}
        autocomplete="off"
        spellcheck="false"
        onkeydown={onKey}
      />
    </div>
    <div class="list" id="{uid}-list" role="listbox" aria-label={label} aria-multiselectable={multi || undefined} bind:this={listEl}>
      {#each results as item, i (item.id ?? `none-${i}`)}
        <div
          id="{uid}-o-{i}"
          data-index={i}
          role="option"
          tabindex="-1"
          class="opt"
          class:active={i === active}
          aria-selected={selected.has(item.id)}
          aria-disabled={item.disabled || undefined}
          onpointermove={() => (active = i)}
          onmousedown={(e) => e.preventDefault()}
          onclick={() => choose(item)}
          onkeydown={() => {}}
        >
          {#if item.user !== undefined}
            {#if item.user}<Avatar user={item.user} size={20} decorative />{:else}<span class="nobody"><Icon name="user" size={13} /></span>{/if}
          {:else if item.dot}
            <span class="dot" style:background={item.dot}></span>
          {:else if item.icon}
            <span class="ic" style:color={item.iconColor}><Icon name={item.icon} size={16} /></span>
          {:else if item.created}
            <span class="ic"><Icon name="plus" size={16} /></span>
          {/if}
          <span class="text">{item.created ? `Add “${item.label}”` : item.label}</span>
          {#if item.hint}<span class="hint">{item.hint}</span>{/if}
          {#if selected.has(item.id)}<Icon name="check" size={15} class="tick" />{/if}
        </div>
      {:else}
        <p class="none">{emptyText}</p>
      {/each}
    </div>
    {#if multi}
      <p class="foot">Enter to toggle, Esc to save</p>
    {/if}
  </div>
{/if}

<style>
  .picker {
    position: fixed;
    inset: auto;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    max-height: min(360px, 70vh);
    overflow: hidden;
    color: var(--text);
    background: var(--overlay);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-3), var(--hairline-highlight);
    z-index: var(--z-popover);
    animation: pop var(--dur-2) var(--ease-out);
    transform-origin: top left;
  }
  .picker[data-placement^='top'] {
    transform-origin: bottom left;
  }
  @keyframes pop {
    from {
      opacity: 0;
      scale: 0.97;
    }
  }
  .search {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: 0 var(--space-2-5);
    border-bottom: 1px solid var(--border);
    color: var(--text-muted);
  }
  input {
    flex: 1;
    min-width: 0;
    height: 38px;
    border: 0;
    background: none;
    color: var(--text);
  }
  input:focus-visible {
    outline: none;
  }
  .list {
    overflow-y: auto;
    padding: var(--space-1);
    overscroll-behavior: contain;
  }
  .opt {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    min-height: 32px;
    padding: 0 var(--space-2);
    border-radius: var(--radius-sm);
    cursor: pointer;
  }
  .opt.active {
    background: var(--surface-3);
  }
  .opt[aria-disabled='true'] {
    opacity: 0.5;
    cursor: not-allowed;
  }
  .opt :global(.tick) {
    color: var(--accent);
    margin-left: auto;
  }
  .text {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .hint {
    font-size: var(--text-xs);
    color: var(--text-muted);
    font-family: var(--font-mono);
  }
  .dot {
    width: 9px;
    height: 9px;
    margin: 0 4px;
    border-radius: 50%;
    flex: none;
  }
  .ic {
    display: grid;
    place-items: center;
    color: var(--text-muted);
  }
  .nobody {
    display: grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border-radius: 50%;
    border: 1px dashed var(--control-border);
    color: var(--text-muted);
  }
  .none {
    padding: var(--space-4) var(--space-3);
    color: var(--text-muted);
    text-align: center;
    font-size: var(--text-sm);
  }
  .foot {
    padding: var(--space-1-5) var(--space-3);
    border-top: 1px solid var(--border);
    background: var(--surface-2);
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
</style>
