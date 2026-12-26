<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Icon from '../components/Icon.svelte';
  import Profile from './settings/Profile.svelte';
  import Appearance from './settings/Appearance.svelte';
  import Security from './settings/Security.svelte';
  import Tokens from './settings/Tokens.svelte';
  import Notifications from './settings/Notifications.svelte';
  import Files from './settings/Files.svelte';
  import NotFound from './NotFound.svelte';
  import { SETTINGS_TABS } from '../shell/crumbs.js';
  import { instance } from '../state/instance.svelte.js';

  /** @type {{ params: { tab?: string }, query: Record<string,string> }} */
  let { params, query } = $props();

  const SECTIONS = { profile: Profile, appearance: Appearance, notifications: Notifications, security: Security, tokens: Tokens, files: Files };
  const tab = $derived(params.tab ?? 'profile');
  const Section = $derived(SECTIONS[tab]);

  // On narrow screens the sections are a scrolling strip: keep the current one in view.
  /** @type {HTMLElement} */ let strip = $state();
  $effect(() => {
    tab;
    strip?.querySelector('[aria-current="page"]')?.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
  });
</script>

{#if Section}
  <div class="page settings">
    <header class="page-header">
      <div>
        <h1>Settings</h1>
        <p>Your profile, how {instance.name} looks, what you’re notified about, and how you sign on.</p>
      </div>
    </header>
    <div class="layout">
      <nav aria-label="Settings sections">
        <ul role="list" bind:this={strip}>
          {#each SETTINGS_TABS as t (t.id)}
            <li>
              <a href="/settings/{t.id}" aria-current={tab === t.id ? 'page' : undefined}>
                <Icon name={t.icon} size={16} />
                {t.label}
              </a>
            </li>
          {/each}
        </ul>
      </nav>
      <div class="content">
        {#key tab}<Section {query} />{/key}
      </div>
    </div>
  </div>
{:else}
  <NotFound />
{/if}

<style>
  .layout {
    display: grid;
    grid-template-columns: 220px minmax(0, 1fr);
    gap: var(--space-8);
    align-items: start;
  }
  nav {
    position: sticky;
    top: calc(var(--topbar-height) + var(--space-6));
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 2px;
  }
  a {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    padding: var(--space-2) var(--space-3);
    border-radius: var(--radius-sm);
    color: var(--text-muted);
    font-weight: var(--weight-medium);
    text-decoration: none;
  }
  a:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  a[aria-current='page'] {
    background: var(--surface-3);
    color: var(--text);
  }
  a[aria-current='page'] :global(.icon) {
    color: var(--accent);
  }
  .content {
    display: grid;
    gap: var(--space-6);
    min-width: 0;
  }
  .content :global(.card) {
    padding: var(--space-6);
  }
  .content :global(.card > h2) {
    font-size: var(--text-lg);
  }
  .content :global(.card > .lede) {
    color: var(--text-muted);
    margin: var(--space-1) 0 var(--space-5);
    max-width: 62ch;
  }
  .content :global(.actions) {
    display: flex;
    gap: var(--space-2);
    justify-content: flex-end;
    padding-top: var(--space-5);
    margin-top: var(--space-5);
    border-top: 1px solid var(--border);
  }
  @media (max-width: 900px) {
    /* minmax(0, …) and min-width: 0, or the tab strip's min-content width
       widens the whole page instead of scrolling within it. */
    .layout {
      /* minmax(0, …): the tab strip scrolls instead of widening the page. */
      grid-template-columns: minmax(0, 1fr);
      gap: var(--space-4);
    }
    nav {
      position: static;
      min-width: 0;
    }
    ul {
      grid-auto-flow: column;
      justify-content: start;
      overflow-x: auto;
      scrollbar-width: none;
      scroll-snap-type: x proximity;
      scroll-padding-inline: var(--space-4);
    }
    li {
      scroll-snap-align: start;
    }
    a {
      white-space: nowrap;
    }
  }
</style>
