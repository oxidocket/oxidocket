<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Icon from '../components/Icon.svelte';
  import IconButton from '../components/IconButton.svelte';
  import Logo from '../components/Logo.svelte';
  import Kbd from '../components/Kbd.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import ProjectSwatch from '../components/ProjectSwatch.svelte';
  import { tooltip } from '../lib/tooltip.js';
  import { isActive, nav } from '../state/nav.svelte.js';
  import { ui, toggleSidebar } from '../state/ui.svelte.js';
  import { projects } from '../state/projects.svelte.js';
  import { baseCommands } from '../state/commands.js';
  import { session } from '../state/session.svelte.js';
  import { instance } from '../state/instance.svelte.js';
  import { projectMeta } from '../state/projectMeta.svelte.js';
  import { boardHref } from '../boards/links.js';
  import { hasPages } from '../lib/projects.js';
  import { pagesHref } from '../lib/pages/paths.js';
  import { issueUi } from '../state/issueUi.svelte.js';
  import { pageUi } from '../pages/actions.svelte.js';
  import { projectHome, spaceHome } from '../pages/home.svelte.js';
  import { basePath } from '../lib/pages/paths.js';
  import { followSpaces, loadSpaces, mySpace, sharedSpaces, spaceMeta, spaces, spaceTitle } from '../state/spaces.svelte.js';
  import Avatar from '../components/Avatar.svelte';
  import PageTree from '../pages/PageTree.svelte';

  const MAX_PROJECTS = 8;
  const primary = [
    { href: '/', label: 'Home', icon: 'home' },
    { href: '/projects', label: 'Projects', icon: 'projects' },
    { href: '/search', label: 'Search', icon: 'search' },
    { href: '/filters', label: 'Filters', icon: 'filter' },
    { href: '/explorer', label: 'API explorer', icon: 'api' },
  ];

  const collapsed = $derived(ui.sidebarCollapsed && !ui.mobileNavOpen);
  const active = $derived(projects.items.filter((p) => !p.is_archived));
  // The project in view lists its boards beneath it (none while its tickets
  // are off) and its pages: the whole tree while you read one of them.
  const PROJECT_ROUTES = new Set(['project', 'board', 'projectSettings', 'page']);
  const activeKey = $derived.by(() => {
    if (!PROJECT_ROUTES.has(nav.route?.name)) return null;
    // A permanent link to a page does not say which project it is in.
    return (nav.params?.key ? String(nav.params.key).toUpperCase() : issueUi.contextProject) || null;
  });
  // It is always listed: after the first few, and also when it is archived.
  // Not once your access ended, though its screen may still say so.
  const known = (key) => (projectMeta(key).status === 'missing' ? null : projectMeta(key).project);
  const inView = $derived(activeKey ? (projects.items.find((p) => p.key === activeKey) ?? known(activeKey)) : null);
  const first = $derived(active.slice(0, MAX_PROJECTS));
  const visible = $derived(!inView || first.some((p) => p.key === inView.key) ? first : [...first, inView]);
  const reading = $derived(nav.route?.name === 'page' && pageUi.openId ? pageUi.openId : null);
  const activeBoards = $derived(activeKey ? projectMeta(activeKey).boards : null);
  $effect(() => {
    if (activeKey) projectMeta(activeKey).loadBoards().catch(() => {});
  });
  const createProject = () => baseCommands().find((c) => c.id === 'new-project')?.run();

  // Personal spaces: your own, or the way to it, and those shared with you.
  const MAX_SPACES = 5;
  $effect(() => {
    if (!session.user?.id) return;
    loadSpaces();
    return followSpaces(session.user.id);
  });
  const mine = $derived(mySpace());
  const shared = $derived(sharedSpaces());
  const spacesOn = $derived(instance.personal_spaces_enabled !== false);
  /** The one on the screen, listed also when nobody shared it with you. */
  const inSpace = $derived(nav.route?.name === 'page' && pageUi.space ? spaceMeta(pageUi.space).space : null);
  const listedSpaces = $derived.by(() => {
    const first = [mine, ...shared.slice(0, MAX_SPACES)].filter(Boolean);
    return !inSpace || first.some((s) => s.id === inSpace.id) ? first : [...first, inSpace];
  });

  // Close the mobile drawer after navigating.
  $effect(() => {
    nav.path;
    ui.mobileNavOpen = false;
  });
</script>

{#snippet link(href, label, icon, current)}
  <a {href} class="nav-item" aria-current={current ? 'page' : undefined} {@attach tooltip(collapsed ? label : '', { placement: 'right' })}>
    <Icon name={icon} size={18} />
    <span class="label">{label}</span>
  </a>
{/snippet}

<nav class="sidebar" class:collapsed class:open={ui.mobileNavOpen} aria-label="Main">
  <div class="head">
    <a href="/" class="brand" aria-label="{instance.name} home">
      <Logo size={26} wordmark={!collapsed} name={instance.name} src={instance.logo_url} />
    </a>
    {#if !collapsed}
      <IconButton icon="sidebar" label="Collapse sidebar" shortcut="[" size="sm" onclick={toggleSidebar} class="collapse" />
    {/if}
  </div>

  <div class="scroll">
    <ul class="group" role="list">
      {#each primary as item (item.href)}
        <li>{@render link(item.href, item.label, item.icon, isActive(item.href) && !(item.href === '/projects' && nav.route?.name === 'project'))}</li>
      {/each}
    </ul>

    <div class="section">
      <div class="section-head">
        <span class="section-title">Your projects</span>
        <IconButton icon="plus" label="Create project" shortcut="N P" size="sm" onclick={createProject} />
      </div>
      {#if projects.status === 'loading' || projects.status === 'idle'}
        <div class="skeletons" aria-hidden="true">
          {#each { length: 3 } as _}<div class="sk-row"><Skeleton width="20px" height="20px" radius="6px" /><Skeleton width="70%" /></div>{/each}
        </div>
      {:else if visible.length}
        <ul class="group" role="list">
          {#each visible as p (p.id)}
            {@const href = `/projects/${encodeURIComponent(p.key)}`}
            <li>
              <a {href} class="nav-item project" aria-current={nav.path === href ? 'page' : undefined} {@attach tooltip(collapsed ? `${p.name} (${p.key})` : '', { placement: 'right' })}>
                <ProjectSwatch project={p} />
                <span class="label">{p.name}</span>
                {#if p.is_archived}<Icon name="archive" size={14} /><span class="visually-hidden">{' Archived '}</span>{/if}
                <span class="key mono">{p.key}</span>
              </a>
              {#if !collapsed && p.key === activeKey && (activeBoards?.length || hasPages(p))}
                <ul class="boards" role="list" aria-label="In {p.name}">
                  {#each activeBoards ?? [] as b (b.id)}
                    {@const bh = boardHref(p.key, b.id)}
                    <li>
                      <a href={bh} class="nav-item board" aria-current={nav.path === bh || nav.path.startsWith(`${bh}/`) ? 'page' : undefined}>
                        <Icon name={b.kind === 'scrum' ? 'flag' : 'board'} size={14} />
                        <span class="label">{b.name}</span>
                      </a>
                    </li>
                  {/each}
                  {#if hasPages(p)}
                    {@const ph = pagesHref({ project: p.key })}
                    <li>
                      <a href={ph} class="nav-item board" aria-current={nav.path === ph ? 'page' : undefined}>
                        <Icon name="page" size={14} />
                        <span class="label">Pages</span>
                      </a>
                    </li>
                  {/if}
                </ul>
                {#if reading}<div class="page-tree"><PageTree home={projectHome(p.key)} currentId={reading} label="Pages of {p.name}" /></div>{/if}
              {/if}
            </li>
          {/each}
        </ul>
        {#if active.length > MAX_PROJECTS && !collapsed}
          <a class="more" href="/projects">All {active.length} projects</a>
        {/if}
      {:else if !collapsed}
        <p class="none">No projects yet.</p>
      {/if}
    </div>

    {#if spaces.status === 'ready' && (spacesOn || mine)}
      <div class="section">
        <div class="section-head">
          <span class="section-title">Spaces</span>
          <a class="all" href="/u" aria-label="All spaces" aria-current={nav.path === '/u' ? 'page' : undefined} {@attach tooltip('All spaces')}><Icon name="arrow-right" size={14} /></a>
        </div>
        <ul class="group" role="list">
          {#if !mine}
            <li>{@render link('/u', 'Create my space', 'plus', nav.path === '/u')}</li>
          {/if}
          {#each listedSpaces as s (s.id)}
            {@const href = basePath({ space: s.name })}
            {@const label = s === mine ? spaceTitle(s) : s.name}
            <li>
              <a {href} class="nav-item project" aria-current={nav.path === href ? 'page' : undefined} {@attach tooltip(collapsed ? label : '', { placement: 'right' })}>
                <Avatar user={s.owner} size={20} decorative />
                <span class="label">{label}</span>
                {#if s.access_expires_at}<Icon name="eye" size={14} /><span class="visually-hidden">{' Opened as an administrator '}</span>{/if}
              </a>
              {#if !collapsed && reading && s.id === inSpace?.id}
                {@const home = spaceHome(pageUi.space ?? s.name)}
                {#if home}<div class="page-tree under"><PageTree {home} currentId={reading} label="Pages of {home.name}" /></div>{/if}
              {/if}
            </li>
          {/each}
        </ul>
        {#if shared.length > MAX_SPACES && !collapsed}<a class="more" href="/u">All {shared.length} shared with you</a>{/if}
      </div>
    {/if}
  </div>

  <div class="foot">
    {#if session.user?.is_admin}{@render link('/admin', 'Administration', 'shield', isActive('/admin'))}{/if}
    {@render link('/settings', 'Settings', 'settings', isActive('/settings'))}
    {#if collapsed}
      <IconButton icon="sidebar" label="Expand sidebar" shortcut="[" placement="right" onclick={toggleSidebar} class="expand" />
    {:else}
      <button class="hint" type="button" onclick={() => (ui.helpOpen = true)}>
        <Icon name="keyboard" size={16} />
        <span>Keyboard shortcuts</span>
        <Kbd keys="?" subtle />
      </button>
    {/if}
  </div>
</nav>

<style>
  .sidebar {
    display: flex;
    flex-direction: column;
    width: var(--sidebar-width);
    height: 100dvh;
    position: sticky;
    top: 0;
    background: var(--surface);
    border-right: 1px solid var(--border);
    transition: width var(--dur-3) var(--ease-out);
    overflow: hidden;
    z-index: var(--z-sidebar);
  }
  .collapsed {
    width: var(--sidebar-rail);
  }
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    height: var(--topbar-height);
    padding: 0 var(--space-2) 0 var(--space-4);
    flex: none;
  }
  .collapsed .head {
    padding: 0;
    justify-content: center;
  }
  .brand {
    display: inline-flex;
    min-width: 0;
    border-radius: var(--radius-sm);
    color: var(--text);
    text-decoration: none;
    padding: var(--space-1);
    margin-left: calc(var(--space-1) * -1);
  }
  .collapsed .brand {
    margin: 0;
  }
  .scroll {
    flex: 1;
    overflow-y: auto;
    overflow-x: hidden;
    padding: var(--space-2) var(--space-2);
  }
  .group {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 1px;
  }
  .nav-item {
    position: relative;
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    height: 32px;
    padding: 0 var(--space-2-5);
    border-radius: var(--radius-sm);
    color: var(--text-muted);
    font-weight: var(--weight-medium);
    text-decoration: none;
    white-space: nowrap;
    transition:
      background-color var(--dur-1) var(--ease-out),
      color var(--dur-1) var(--ease-out);
  }
  .nav-item:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  /* The active item is "punched" like a docket stub: an accent notch on the edge. */
  .nav-item[aria-current='page'] {
    background: var(--surface-3);
    color: var(--text);
  }
  .nav-item[aria-current='page']::before {
    content: '';
    position: absolute;
    left: -8px;
    top: 50%;
    width: 8px;
    height: 16px;
    translate: 0 -50%;
    border-radius: 0 8px 8px 0;
    background: var(--accent);
  }
  .nav-item[aria-current='page'] :global(.icon) {
    color: var(--accent);
  }
  .label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .boards {
    display: grid;
    gap: 1px;
    margin: 1px 0 var(--space-1) var(--space-5);
    padding: 0 0 0 var(--space-2);
    border-left: 1px solid var(--border);
    list-style: none;
  }
  .nav-item.board {
    height: 28px;
    font-size: var(--text-sm);
    font-weight: var(--weight-regular);
  }
  .nav-item.board[aria-current='page']::before {
    left: calc(-8px - var(--space-5) - var(--space-2) - 1px);
  }
  /* Goes on with the line of the list above. */
  .page-tree {
    margin: calc(-1 * var(--space-1)) 0 var(--space-2) var(--space-5);
    padding: var(--space-1) 0 0 var(--space-1);
    border-left: 1px solid var(--border);
  }
  .page-tree.under {
    margin-top: 1px;
    padding-top: 0;
  }
  .all {
    display: grid;
    place-items: center;
    width: var(--control-sm);
    height: var(--control-sm);
    border-radius: var(--radius-sm);
    color: var(--text-muted);
  }
  .all:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  .key {
    flex-shrink: 0;
    font-size: 11px;
    color: var(--text-muted);
  }
  .collapsed .label,
  .collapsed .key {
    display: none;
  }
  .collapsed .nav-item {
    justify-content: center;
    padding: 0;
    width: 40px;
    margin: 0 auto;
  }
  .section {
    margin-top: var(--space-5);
  }
  .section-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 0 var(--space-1) var(--space-1) var(--space-2-5);
  }
  .section-title {
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    color: var(--text-muted);
  }
  .collapsed .section-head {
    justify-content: center;
    padding: 0 0 var(--space-1);
    border-top: 1px solid var(--border);
    padding-top: var(--space-3);
  }
  .collapsed .section-title {
    display: none;
  }
  .more,
  .none {
    display: block;
    padding: var(--space-1-5) var(--space-2-5);
    font-size: var(--text-sm);
    color: var(--text-muted);
  }
  .more:hover {
    color: var(--text);
  }
  .skeletons {
    display: grid;
    gap: var(--space-2-5);
    padding: var(--space-1-5) var(--space-2-5);
  }
  .sk-row {
    display: flex;
    gap: var(--space-2-5);
    align-items: center;
  }
  .collapsed .sk-row :global(.sk:last-child) {
    display: none;
  }
  .foot {
    flex: none;
    display: grid;
    gap: 1px;
    padding: var(--space-2);
    border-top: 1px solid var(--border);
  }
  .collapsed .foot {
    justify-items: center;
  }
  .hint {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    height: 32px;
    padding: 0 var(--space-2-5);
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text-muted);
    font-size: var(--text-sm);
    cursor: pointer;
    text-align: left;
  }
  .hint span {
    flex: 1;
  }
  .hint:hover {
    background: var(--surface-2);
    color: var(--text);
  }

  @media (max-width: 900px) {
    .sidebar,
    .sidebar.collapsed {
      position: fixed;
      left: 0;
      top: 0;
      width: min(var(--sidebar-width), 84vw);
      translate: -100% 0;
      transition: translate var(--dur-3) var(--ease-out);
    }
    .sidebar.open {
      translate: 0 0;
      box-shadow: var(--shadow-3);
    }
    .sidebar :global(.collapse) {
      display: none;
    }
  }
</style>
