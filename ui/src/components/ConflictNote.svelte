<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Someone else changed a text while you were editing it: see theirs, keep
  // yours (saving then replaces theirs knowingly) or take theirs.
  import Button from './Button.svelte';
  import Icon from './Icon.svelte';

  /** `by`: who, when we know. `children`: their text.
   * @type {{ by?: string|null, open?: boolean, onkeep: () => void, ontake: () => void, children: import('svelte').Snippet }} */
  let { by = null, open = $bindable(false), onkeep, ontake, children } = $props();
</script>

<div class="conflict" role="alert">
  <Icon name="alert" size={16} />
  <span>{#if by}<strong>{by}</strong> changed this while you were editing.{:else}This changed elsewhere while you were editing.{/if}</span>
  <Button size="sm" variant="ghost" aria-expanded={open} onclick={() => (open = !open)}>{open ? 'Hide theirs' : 'View theirs'}</Button>
  <Button size="sm" onclick={onkeep}>Keep mine</Button>
</div>
{#if open}
  <div class="theirs">
    {@render children()}
    <Button size="sm" variant="ghost" onclick={ontake}>Use theirs and discard mine</Button>
  </div>
{/if}

<style>
  .conflict {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2);
    margin-bottom: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-radius: var(--radius-md);
    background: var(--warn-soft);
    color: var(--text);
  }
  .conflict :global(.icon) {
    color: var(--warn);
  }
  .conflict span {
    flex: 1;
    min-width: 200px;
  }
  .theirs {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-2);
    justify-items: start;
    margin-bottom: var(--space-3);
    padding: var(--space-3);
    border: 1px dashed var(--border-strong);
    border-radius: var(--radius-md);
  }
</style>
