<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The people, pages and issues that what is being written could be (suggest.svelte.js).
  import Avatar from '../components/Avatar.svelte';
  import Icon from '../components/Icon.svelte';
  import Lozenge from '../components/Lozenge.svelte';
  import { reveal, seenPart } from '../lib/reveal.js';
  import { cleanTitle } from '../lib/text.js';
  import { placeOf, titleOf } from '../pages/cards.js';

  /** `style`: where it stands. `caret`: where the line is that it belongs to.
   * @type {{ suggest: import('./suggest.svelte.js').Suggest, style: string, caret: () => { top: number, bottom: number } }} */
  let { suggest, style, caret } = $props();
  const count = $derived(suggest.items.length);
  const source = $derived(suggest.current?.source);
  /** @type {HTMLElement} */ let list = $state();
  /** How high it may be (px): the line it belongs to stays in sight. */
  let most = $state(300);
  $effect(() => list?.children[suggest.current?.active]?.scrollIntoView?.({ block: 'nearest' }));
  // A list below the end of the screen helps nobody.
  $effect(() => {
    if (!list || !count) return;
    let frame = requestAnimationFrame(() => {
      const { first, last } = seenPart(list);
      const { top, bottom } = caret();
      most = Math.min(300, Math.max(72, last - first - (bottom - top) - 22));
      frame = requestAnimationFrame(() => list && reveal(list, { top: caret().top, bottom: list.getBoundingClientRect().bottom + 8 }));
    });
    return () => cancelAnimationFrame(frame);
  });
</script>

{#if suggest.open}
  <ul bind:this={list} class="suggest" class:wide={source.id !== 'people'} id={suggest.id} role="listbox" aria-label={source.name} {style} style:max-height="{most}px">
    {#each suggest.items as item, i (item.id)}
      <!-- svelte-ignore a11y_click_events_have_key_events (the field keeps the focus and handles the keys) -->
      <li
        id="{suggest.id}-{i}"
        role="option"
        aria-selected={i === suggest.current.active}
        class:active={i === suggest.current.active}
        onmousedown={(e) => e.preventDefault()}
        onclick={() => suggest.pick(item)}
      >
        {#if item.user}
          <Avatar user={item.user} size={20} decorative />
          <span class="name">{item.user.display_name || item.user.username}</span>
          <span class="more">@{item.user.username}</span>
        {:else if item.page}
          <Icon name="page" size={16} />
          <span class="name">{titleOf(item.page)}</span>
          <span class="more">{placeOf(item.page)}</span>
        {:else}
          <Icon name="ticket" size={16} />
          <span class="key">{item.issue.key}</span>
          <span class="name">{cleanTitle(item.issue.summary)}</span>
          {#if item.issue.status}<Lozenge category={item.issue.status.category} dot={false}>{item.issue.status.name}</Lozenge>{/if}
        {/if}
      </li>
    {/each}
  </ul>
{:else if suggest.says}
  <p class="suggest none" aria-hidden="true" {style}>{suggest.says}</p>
{/if}
<span class="visually-hidden" aria-live="polite">{suggest.open ? `${count} ${count === 1 ? source.one : source.many}. Up and down to choose, Enter to insert.` : suggest.says}</span>

<style>
  .suggest {
    position: absolute;
    z-index: var(--z-popover);
    width: max-content;
    min-width: 220px;
    max-width: min(340px, calc(100% - var(--space-4)));
    margin: 0;
    padding: var(--space-1);
    overflow-y: auto;
    list-style: none;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    background: var(--overlay);
    box-shadow: var(--shadow-3), var(--hairline-highlight);
  }
  .wide {
    max-width: min(440px, calc(100% - var(--space-4)));
  }
  .none {
    padding: var(--space-2) var(--space-3);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-1-5) var(--space-2);
    border-radius: var(--radius-sm);
    cursor: pointer;
  }
  li.active,
  li:hover {
    background: var(--surface-3);
  }
  li > :global(svg) {
    flex: none;
    color: var(--text-muted);
  }
  .name,
  .more {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .name {
    font-weight: var(--weight-medium);
  }
  .more {
    /* The title gives way last. */
    flex: 0 10 auto;
    min-width: 25%;
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .key {
    flex: none;
    color: var(--text-muted);
    font-family: var(--font-mono);
    font-size: var(--text-sm);
  }
  li > :global(.lozenge) {
    flex: none;
    margin-left: auto;
  }
  /* Phones: the title has a line of its own, and rows are high enough for a finger. */
  @media (max-width: 560px) {
    li {
      min-height: 44px;
    }
    .wide {
      width: calc(100% - var(--space-4));
    }
    .wide li {
      flex-wrap: wrap;
      gap: 0 var(--space-2);
      padding-left: 32px;
    }
    .wide li > :global(svg) {
      margin-left: -24px;
    }
    .wide .name {
      flex: 1 1 calc(100% - 24px);
    }
    .wide .more {
      flex: 1 1 100%;
    }
    .wide .key ~ .name {
      order: 1;
      flex-basis: 100%;
    }
  }
</style>
