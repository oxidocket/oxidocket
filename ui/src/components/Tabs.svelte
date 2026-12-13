<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // WAI-ARIA tabs with roving tabindex and automatic activation. The active
  // panel is rendered by the `panel` snippet. An animated indicator slides
  // under the active tab.
  let uid = $props.id();

  /** @type {{ tabs: Array<{ id: string, label: string, count?: number }>, value?: string, label: string,
   *           panel: import('svelte').Snippet<[string]> }} */
  let { tabs, value = $bindable(tabs[0]?.id), label, panel } = $props();

  /** @type {HTMLElement} */ let list;
  let indicator = $state({ left: 0, width: 0 });

  $effect(() => {
    value;
    const el = list?.querySelector('[aria-selected="true"]');
    if (el) indicator = { left: el.offsetLeft, width: el.offsetWidth };
  });

  function onKey(e) {
    const i = tabs.findIndex((t) => t.id === value);
    const next = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: tabs.length - 1 }[e.key];
    if (next === undefined) return;
    e.preventDefault();
    value = tabs[(next + tabs.length) % tabs.length].id;
    queueMicrotask(() => list.querySelector('[aria-selected="true"]')?.focus());
  }
</script>

<div class="tabs">
  <div class="list" role="tablist" aria-label={label} bind:this={list} tabindex="-1" onkeydown={onKey}>
    {#each tabs as t (t.id)}
      <button
        type="button"
        role="tab"
        id="{uid}-tab-{t.id}"
        aria-selected={value === t.id}
        aria-controls="{uid}-panel-{t.id}"
        tabindex={value === t.id ? 0 : -1}
        onclick={() => (value = t.id)}
      >
        {t.label}
        {#if t.count !== undefined}<span class="count">{t.count}</span>{/if}
      </button>
    {/each}
    <span class="indicator" style:transform="translateX({indicator.left}px)" style:width="{indicator.width}px"></span>
  </div>
  <div class="tab-panel" role="tabpanel" id="{uid}-panel-{value}" aria-labelledby="{uid}-tab-{value}" tabindex="0">
    {@render panel(value)}
  </div>
</div>

<style>
  .list {
    position: relative;
    display: flex;
    gap: var(--space-1);
    border-bottom: 1px solid var(--border);
    overflow-x: auto;
    scrollbar-width: none;
  }
  button {
    position: relative;
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    height: 36px;
    padding: 0 var(--space-3);
    border: 0;
    background: none;
    color: var(--text-muted);
    font-weight: var(--weight-medium);
    cursor: pointer;
    white-space: nowrap;
    border-radius: var(--radius-sm) var(--radius-sm) 0 0;
  }
  button:hover {
    color: var(--text);
  }
  button[aria-selected='true'] {
    color: var(--text);
  }
  button:focus-visible {
    outline-offset: -2px;
  }
  .count {
    font-size: var(--text-xs);
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }
  .indicator {
    position: absolute;
    left: 0;
    bottom: -1px;
    height: 2px;
    border-radius: 2px;
    background: var(--accent);
    transition:
      transform var(--dur-3) var(--ease-out),
      width var(--dur-3) var(--ease-out);
  }
  .tab-panel {
    padding-top: var(--space-4);
  }
  .tab-panel:focus-visible {
    outline-offset: 4px;
  }
</style>
