<script>
  import Icon from '../components/Icon.svelte';
  import IconButton from '../components/IconButton.svelte';
  import Kbd from '../components/Kbd.svelte';
  import Menu from '../components/Menu.svelte';
  import Avatar from '../components/Avatar.svelte';
  import { nav, navigate, page } from '../state/nav.svelte.js';
  import { ui, toggleSidebar } from '../state/ui.svelte.js';
  import { session, logout } from '../state/session.svelte.js';
  import { theme, setTheme, THEME_META } from '../state/theme.svelte.js';
  import { crumbsFor } from './crumbs.js';
  import ConnectionStatus from './ConnectionStatus.svelte';

  const crumbs = $derived(crumbsFor(nav, page));

  const themeItems = $derived([
    { heading: 'Theme' },
    ...Object.entries(THEME_META).map(([pref, m]) => ({ label: m.label, icon: m.icon, checked: theme.pref === pref, onSelect: () => setTheme(pref) })),
  ]);

  const userItems = $derived([
    { label: 'Profile', icon: 'user', href: '/settings/profile' },
    { label: 'API tokens', icon: 'key', href: '/settings/tokens', shortcut: 'g t' },
    { label: 'Password and sessions', icon: 'shield', href: '/settings/security' },
    { label: 'Keyboard shortcuts', icon: 'keyboard', shortcut: '?', onSelect: () => (ui.helpOpen = true) },
    { separator: true },
    { label: 'Sign out', icon: 'log-out', onSelect: () => logout().then(() => navigate('/login')) },
  ]);
</script>

<header class="topbar">
  <div class="left">
    <IconButton icon="menu" label="Open navigation" class="mobile-only" onclick={toggleSidebar} />
    <nav aria-label="Breadcrumb">
      <ol class="crumbs">
        {#each crumbs as c, i}
          <li>
            {#if i > 0}<Icon name="chevron-right" size={14} class="sep" />{/if}
            {#if c.href && i < crumbs.length - 1}
              <a href={c.href} class:mono={c.mono}>{c.label}</a>
            {:else}
              {#if c.lead}
                <span aria-current="page" class="led"><span class="lead">{c.lead}</span><span class="rest">{c.label.slice(c.lead.length)}</span></span>
              {:else}
                <span aria-current="page" class:mono={c.mono}>{c.label}</span>
              {/if}
            {/if}
          </li>
        {/each}
      </ol>
    </nav>
  </div>

  <button class="search" type="button" onclick={() => (ui.paletteOpen = true)} aria-label="Search or jump to" aria-keyshortcuts="Control+K Meta+K">
    <Icon name="search" size={16} />
    <span class="search-text">Search or jump to…</span>
    <Kbd keys="mod+k" subtle />
  </button>

  <div class="right">
    <Menu items={themeItems} label="Theme" width={180} triggerClass="tb-trigger">
      {#snippet trigger()}
        <span class="tb-icon" title=""><Icon name={THEME_META[theme.pref].icon} size={18} /></span>
      {/snippet}
    </Menu>
    <ConnectionStatus />
    <IconButton icon="keyboard" label="Keyboard shortcuts" shortcut="?" onclick={() => (ui.helpOpen = true)} class="hide-sm" />
    <Menu items={userItems} label="Account" width={248} triggerClass="tb-trigger avatar-trigger">
      {#snippet trigger()}
        <Avatar user={session.user} size={28} decorative />
      {/snippet}
      {#snippet header()}
        <div class="who">
          <strong>{session.user?.display_name || session.user?.username}</strong>
          <span>{session.user?.email}</span>
        </div>
      {/snippet}
    </Menu>
  </div>
</header>

<style>
  .topbar {
    position: sticky;
    top: 0;
    z-index: var(--z-topbar);
    display: grid;
    grid-template-columns: 1fr minmax(200px, 440px) 1fr;
    align-items: center;
    gap: var(--space-4);
    height: var(--topbar-height);
    padding: 0 var(--space-4) 0 var(--space-6);
    background: color-mix(in srgb, var(--bg) 86%, transparent);
    backdrop-filter: blur(10px) saturate(1.2);
    border-bottom: 1px solid var(--border);
  }
  .left {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
  }
  /* The breadcrumb gives way (ellipsis) rather than run into the search box. */
  .left nav {
    min-width: 0;
    overflow: hidden;
  }
  .crumbs {
    display: flex;
    align-items: center;
    list-style: none;
    margin: 0;
    padding: 0;
    min-width: 0;
    font-weight: var(--weight-medium);
  }
  .crumbs li {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    min-width: 0;
    white-space: nowrap;
  }
  .crumbs li + li {
    margin-left: var(--space-1-5);
  }
  /* Only the current page gives way (ellipsis); the way back keeps its width
     instead of sliding under the next separator. */
  .crumbs li:not(:last-child) {
    flex: none;
  }
  .crumbs :global(.sep) {
    color: var(--text-faint);
  }
  .crumbs a {
    color: var(--text-muted);
    text-decoration: none;
    border-radius: var(--radius-xs);
  }
  .crumbs a:hover {
    color: var(--text);
  }
  .crumbs span {
    color: var(--text);
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .crumbs .led {
    display: flex;
    min-width: 0;
  }
  .crumbs .lead {
    flex: none;
    overflow: visible;
  }
  .crumbs .rest {
    min-width: 0;
    white-space: pre;
  }
  .search {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    height: 32px;
    padding: 0 var(--space-1-5) 0 var(--space-3);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    background: var(--surface);
    color: var(--text-muted);
    cursor: text;
    transition:
      border-color var(--dur-1) var(--ease-out),
      background-color var(--dur-1) var(--ease-out);
  }
  .search:hover {
    border-color: var(--control-border);
    background: var(--surface-2);
  }
  .search-text {
    flex: 1;
    text-align: left;
  }
  .right {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: var(--space-1);
  }
  .right :global(.tb-trigger) {
    display: inline-grid;
    place-items: center;
    width: var(--control-md);
    height: var(--control-md);
    color: var(--text-muted);
    border-radius: var(--radius-sm);
    transition: background-color var(--dur-1) var(--ease-out);
  }
  .right :global(.tb-trigger:hover),
  .right :global(.tb-trigger[aria-expanded='true']) {
    background: var(--surface-2);
    color: var(--text);
  }
  .right :global(.avatar-trigger) {
    border-radius: var(--radius-full);
    margin-left: var(--space-1);
  }
  .who {
    display: grid;
    gap: 2px;
    min-width: 0;
  }
  .who strong {
    font-weight: var(--weight-semibold);
  }
  .who span {
    font-size: var(--text-sm);
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .topbar :global(.mobile-only) {
    display: none;
  }
  @media (max-width: 900px) {
    .topbar {
      padding-left: var(--space-2);
    }
    .topbar :global(.mobile-only) {
      display: inline-grid;
    }
  }
  @media (max-width: 720px) {
    .topbar {
      grid-template-columns: minmax(0, 1fr) auto auto;
      gap: var(--space-2);
    }
    /* Phones: only where you are (the way back is in the sidebar). */
    .crumbs li:not(:last-child),
    .crumbs li:last-child :global(.sep) {
      display: none;
    }
    .crumbs li + li {
      margin-left: 0;
    }
    .search {
      width: var(--control-md);
      padding: 0;
      justify-content: center;
      border-color: transparent;
      background: none;
    }
    .search-text,
    .search :global(.kbd) {
      display: none;
    }
    .topbar :global(.hide-sm) {
      display: none;
    }
  }
</style>
