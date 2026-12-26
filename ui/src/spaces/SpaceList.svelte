<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Spaces of others that you can open.
  import Avatar from '../components/Avatar.svelte';
  import Badge from '../components/Badge.svelte';
  import { basePath } from '../lib/pages/paths.js';
  import { SPACE_ROLE } from './words.js';

  /** @type {{ items: any[], label: string, onleave?: (space: any) => void }} */
  let { items, label, onleave } = $props();
  const nameOf = (o) => (o ? o.display_name || o.username : 'Someone who left');
</script>

<ul class="panel" role="list" aria-label={label}>
  {#each items as s (s.id)}
    <li>
      <Avatar user={s.owner} size={32} decorative />
      <span class="who">
        <a href={basePath({ space: s.name })}>{s.name}</a>
        <span class="owner">{nameOf(s.owner)}</span>
      </span>
      <Badge>{SPACE_ROLE[s.my_role] ?? ''}</Badge>
      {#if onleave}<button type="button" class="leave" onclick={() => onleave(s)}>Leave<span class="visually-hidden"> {s.name}</span></button>{/if}
    </li>
  {/each}
</ul>

<style>
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    position: relative;
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4);
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  li:hover {
    background: var(--surface-2);
  }
  .who {
    display: grid;
    flex: 1;
    min-width: 0;
  }
  a {
    overflow: hidden;
    color: var(--text);
    font-weight: var(--weight-semibold);
    text-decoration: none;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  /* The whole row leads there. */
  a::after {
    content: '';
    position: absolute;
    inset: 0;
  }
  a:focus-visible {
    outline: none;
  }
  a:focus-visible::after {
    outline: 2px solid var(--focus);
    outline-offset: -2px;
    border-radius: var(--radius-md);
  }
  .owner {
    overflow: hidden;
    color: var(--text-muted);
    font-size: var(--text-sm);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .leave {
    position: relative;
    padding: var(--space-1) var(--space-2);
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text-muted);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .leave:hover {
    background: var(--surface-3);
    color: var(--text);
  }
</style>
