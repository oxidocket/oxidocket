<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The people an @mention being typed could be (mentionSuggest.svelte.js).
  import Avatar from '../components/Avatar.svelte';

  /** `style`: where it stands, next to the caret or under the field.
   * @type {{ suggest: import('./mentionSuggest.svelte.js').MentionSuggest, style?: string }} */
  let { suggest, style = '' } = $props();
  const NOBODY = 'No one by that name can see this project';
  const count = $derived(suggest.current?.items.length ?? 0);
</script>

{#if suggest.open}
  <ul class="mentions" id={suggest.id} role="listbox" aria-label="People to mention" {style}>
    {#each suggest.current.items as u, i (u.id)}
      <!-- svelte-ignore a11y_click_events_have_key_events (the field keeps the focus and handles the keys) -->
      <li
        id="{suggest.id}-{i}"
        role="option"
        aria-selected={i === suggest.current.active}
        class:active={i === suggest.current.active}
        onmousedown={(e) => e.preventDefault()}
        onclick={() => suggest.pick(u)}
      >
        <Avatar user={u} size={20} decorative />
        <span class="who">{u.display_name || u.username}</span>
        <span class="handle">@{u.username}</span>
      </li>
    {/each}
  </ul>
{:else if suggest.nobody}
  <p class="mentions none" aria-hidden="true" {style}>{NOBODY}</p>
{/if}
<span class="visually-hidden" aria-live="polite"
  >{suggest.open ? `${count} ${count === 1 ? 'person' : 'people'} to mention. Up and down to choose, Enter to insert.` : suggest.nobody ? NOBODY : ''}</span
>

<style>
  .mentions {
    position: absolute;
    z-index: var(--z-popover);
    width: max-content;
    min-width: 220px;
    max-width: min(340px, calc(100% - var(--space-4)));
    margin: 0;
    padding: var(--space-1);
    list-style: none;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    background: var(--overlay);
    box-shadow: var(--shadow-3), var(--hairline-highlight);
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
  .who {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-weight: var(--weight-medium);
  }
  .handle {
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
</style>
