<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Icon from '../components/Icon.svelte';
  import IconButton from '../components/IconButton.svelte';
  import Kbd from '../components/Kbd.svelte';
  import Menu from '../components/Menu.svelte';
  import Avatar from '../components/Avatar.svelte';
  import NotificationBell from './NotificationBell.svelte';
  import { nav, page } from '../state/nav.svelte.js';
  import { ui, toggleSidebar } from '../state/ui.svelte.js';
  import { session } from '../state/session.svelte.js';
  import { signOut } from '../state/signOut.js';
  import { theme, setTheme, THEME_META } from '../state/theme.svelte.js';
  import { crumbsFor } from './crumbs.js';
  import ConnectionStatus from './ConnectionStatus.svelte';

  const crumbs = $derived(crumbsFor(nav, page));

  /** Hide the rest of the last crumb while it is too narrow to show more than an ellipsis. */
  function hideWhenTiny(el) {
    const check = () => el.classList.toggle('tiny', el.clientWidth < 3 * parseFloat(getComputedStyle(el).fontSize));
    const ro = new ResizeObserver(check);
    ro.observe(el);
    return () => ro.disconnect();
  }

  const themeItems = $derived([
    { heading: 'Theme' },
    ...Object.entries(THEME_META).map(([pref, m]) => ({ label: m.label, icon: m.icon, checked: theme.pref === pref, onSelect: () => setTheme(pref) })),
  ]);

  const userItems = $derived([
    { label: 'Profile', icon: 'user', href: '/settings/profile' },
    { label: 'Notification settings', icon: 'bell', href: '/settings/notifications' },
    { label: 'API tokens', icon: 'key', href: '/settings/tokens', shortcut: 'g t' },
    { label: 'Password and sessions', icon: 'shield', href: '/settings/security' },
    { label: 'Keyboard shortcuts', icon: 'keyboard', shortcut: '?', onSelect: () => (ui.helpOpen = true) },
    { separator: true },
    { label: 'Sign out', icon: 'log-out', onSelect: () => signOut('/login') },
  ]);
</script>

<header class="topbar stays">
  <div class="left">
    <IconButton icon="menu" label="Open navigation" class="mobile-only" onclick={toggleSidebar} />
    <nav aria-label="Breadcrumb">
      <ol class="crumbs">
        {#each crumbs as c, i}
          <li class:has-lead={!!c.lead}>
            {#if i > 0}<Icon name="chevron-right" size={14} class="sep" />{/if}
            {#if c.href && i < crumbs.length - 1}
              {#if c.short}
                <a href={c.href} aria-label={c.label}><span class="full" class:mono={c.mono}>{c.label}</span><span class="short mono">{c.short}</span></a>
              {:else}
                <a href={c.href} class:mono={c.mono}>{c.label}</a>
              {/if}
            {:else}
              {#if c.lead}
                <span aria-current="page" class="led"><span class="lead">{c.lead}</span><span class="rest" {@attach hideWhenTiny}>{c.label.slice(c.lead.length)}</span></span>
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
    <NotificationBell />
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
    /* Sized by the column (not its content), so the queries below see the room. */
    container-type: inline-size;
    flex: 1;
  }
  .crumbs .short {
    display: none;
  }
  /* Tight: drop "Projects" (the sidebar has it), then show the project by its key. */
  @container (max-width: 340px) {
    .crumbs li:first-child:not(:last-child):has(~ li ~ li) {
      display: none;
    }
    .crumbs li:first-child:not(:last-child):has(~ li ~ li) + li {
      margin-left: 0;
    }
    .crumbs li:first-child:not(:last-child):has(~ li ~ li) + li :global(.sep) {
      display: none;
    }
  }
  @container (max-width: 240px) {
    .crumbs .full {
      display: none;
    }
    .crumbs .short {
      display: inline;
    }
  }
  /* Very tight: only where you are, as on phones. */
  @container (max-width: 180px) {
    .crumbs li:not(:last-child),
    .crumbs li:last-child :global(.sep) {
      display: none;
    }
    .crumbs li + li {
      margin-left: 0;
    }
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
  /* When space runs short, the way back gives way first ("Projects" before the
     project), down to a few letters; the current page keeps an issue key whole. */
  .crumbs li:not(:last-child) {
    flex: 0 1000 auto;
    min-width: calc(14px + 5ch);
  }
  .crumbs li:first-child:not(:last-child) {
    flex-shrink: 10000;
    min-width: 4ch;
  }
  .crumbs li:not(:last-child) a {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  /* Never narrower than separator + key; the summary takes whatever is left. */
  .crumbs li.has-lead {
    flex: 1 1 auto;
    min-width: auto;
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
    flex: 1;
    min-width: 0;
  }
  .crumbs .lead {
    flex: none;
    overflow: visible;
  }
  .crumbs .rest {
    /* No intrinsic width: it only fills the room left after the key. */
    contain: inline-size;
    flex: 1 1 0;
    min-width: 0;
    white-space: pre;
  }
  /* Too narrow to show more than "…": nothing at all (it keeps its place, so
     it comes back as soon as there is room). */
  .crumbs .rest.tiny {
    visibility: hidden;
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
