<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // What stands above the pages of a personal space: whose it is, and who can read it.
  import Avatar from '../components/Avatar.svelte';
  import Icon from '../components/Icon.svelte';
  import { pagesHref } from '../lib/pages/paths.js';
  import { sharedText } from './words.js';

  /** @type {{ home: import('../pages/home.svelte.js').Home, members: any[]|null }} */
  let { home, members } = $props();
  const space = $derived(home.space);
  const owner = $derived(space.owner);
</script>

<h1 tabindex="-1">{home.title}</h1>
<p class="sub">
  {#if home.isAdmin}
    <Icon name={space.visibility === 'internal' ? 'users' : 'lock'} size={14} />
    <a href="{pagesHref(home.base, { view: 'settings' })}#people">{sharedText(space, members?.length ?? null)}</a>
  {:else}
    {#if owner}<Avatar user={owner} size={20} decorative />{/if}
    <span>{owner ? `Personal project of ${owner.display_name || owner.username}` : 'Personal project of someone who left'}</span>
  {/if}
</p>

<style>
  h1 {
    overflow-wrap: anywhere;
    font-size: var(--text-3xl);
    letter-spacing: -0.03em;
  }
  .sub {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    margin: 0;
    color: var(--text-muted);
  }
  .sub a {
    color: inherit;
  }
  .sub :global(.icon),
  .sub :global(.avatar) {
    flex: none;
  }
</style>
