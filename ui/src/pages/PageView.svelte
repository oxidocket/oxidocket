<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A page as it reads.
  import { tick, untrack } from 'svelte';
  import Avatar from '../components/Avatar.svelte';
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';
  import IconButton from '../components/IconButton.svelte';
  import Menu from '../components/Menu.svelte';
  import PausedNote from '../components/PausedNote.svelte';
  import { formatDateTime, relativeTime } from '../lib/format.js';
  import { buildPath, pagesHref } from '../lib/pages/paths.js';
  import { placeIn } from '../lib/pages/place.js';
  import { childrenOf } from '../lib/pages/tree.js';
  import { shouldIntercept } from '../lib/router.js';
  import { tooltip } from '../lib/tooltip.js';
  import { writesPaused } from '../state/instance.svelte.js';
  import { contentReady, navigate, returningToPlace } from '../state/nav.svelte.js';
  import MentionedIn from '../links/MentionedIn.svelte';
  import { recordView } from '../search/recent.js';
  import { registerCommands } from '../state/registry.svelte.js';
  import { copyLink, newPage, pageMenu, pageUi } from './actions.svelte.js';
  import Contents from './Contents.svelte';
  import KeptDraft from './KeptDraft.svelte';
  import PageText from './PageText.svelte';
  import TicketFromText from './TicketFromText.svelte';
  import TrashedNote from './TrashedNote.svelte';

  /** @type {{ home: import('./home.svelte.js').Home, open: import('../state/openPage.svelte.js').OpenPage, who: (id: string|null) => string, beside?: boolean }} `beside`: an issue is open beside it, whose shortcuts count */
  let { home, open, who, beside = false } = $props();
  const page = $derived(open.page);
  const canEdit = $derived(home.canEdit && !page.deleted_at);

  /** @type {PageText} */ let text = $state();
  let headings = $state.raw([]);
  /** Short pages need no table of contents. */
  const long = $derived(headings.length >= 3);

  const pathOf = (line) => buildPath(home.base, line.map((n) => n.slug), line.at(-1).short_id);
  const trail = $derived(page.ancestors.map((a, i) => ({ id: a.id, title: a.title, href: pathOf(page.ancestors.slice(0, i + 1)) })));
  const children = $derived(page.deleted_at ? [] : childrenOf(home.store.tree, page.id));
  const name = $derived(page.updated_by ? page.updated_by.display_name || page.updated_by.username : 'Someone');
  /** Why what someone wrote here can't be saved now. */
  const why = $derived(page.deleted_at ? 'The page is in the trash.' : home.archived ? 'The project is archived.' : !home.mayWrite ? home.readOnly || 'You can only read this page now.' : 'Changes are paused for maintenance.');

  function edit() {
    pageUi.place = placeIn(text?.blocks());
    navigate(`${page.path}?view=edit`);
  }
  const history = () => navigate(`${page.path}?view=history`);
  async function trash() {
    const up = trail.at(-1)?.href ?? pagesHref(home.base);
    if (await home.store.trash(page.id, page.title)) navigate(up);
  }
  const menu = $derived(pageMenu(home, page, { href: page.path, trash }));

  // An address with a section: go there once the text is in place. The text
  // renders at once, but pictures and fonts may still push it down.
  const id = $derived(page.id);
  const trashed = $derived(!!page.deleted_at);
  $effect(() => {
    if (!trashed) recordView({ page: id });
  });
  $effect(() => {
    void id;
    const { hash } = location;
    // Back leads to where one was, also when the address names a section.
    if (returningToPlace()) return void tick().then(contentReady);
    if (!hash) return;
    // After the shell has moved focus to the title of the new screen.
    const timers = [60, 400].map((ms, i) => setTimeout(() => (i === 0 || Math.abs(scrollY - was) < 2) && (untrack(() => text?.goTo(hash)), (was = scrollY)), ms));
    let was = -1;
    return () => timers.forEach(clearTimeout);
  });
  function onClick(e) {
    const a = e.target.closest?.('a[href^="#"]');
    if (!a || !shouldIntercept(e, a, location.origin)) return;
    // The address first: the place we leave belongs to the one before.
    e.preventDefault();
    navigate(a.href);
    text?.goTo(a.hash);
  }
  let contentsOpen = $state(false);
  /** @type {HTMLElement} */ let contents = $state();
  /** Attention went elsewhere, also to the section one chose. */
  const closeContents = (e) => contentsOpen && !contents?.contains(e.target) && (contentsOpen = false);
  /** Safari focuses what surrounds a link that is pressed: that is no turning away. */
  const onFocusIn = (e) => !e.target.contains?.(contents) && closeContents(e);
  function onContentsKey(e) {
    if (e.key !== 'Escape' || !contentsOpen) return;
    e.preventDefault();
    e.stopPropagation();
    contentsOpen = false;
    contents.querySelector('summary').focus();
  }

  // An address typed by hand; Back and Forward have a place to return to.
  const onPop = () => location.hash && !returningToPlace() && text?.goTo(location.hash);

  // Text that changes above what you read must not move it: hold on to the
  // element at the top of the window while a new version comes in.
  let hold = null;
  $effect.pre(() => {
    void page.body;
    const lines = untrack(() => text)?.positions() ?? [];
    const i = lines.findIndex((y) => y > 0 && y < innerHeight);
    hold = scrollY > 0 && i >= 0 ? { slug: untrack(() => headings[i].slug), y: lines[i] } : null;
  });
  $effect(() => {
    void page.body;
    const was = hold;
    if (!was) return;
    tick().then(() => {
      const i = headings.findIndex((h) => h.slug === was.slug);
      const y = text?.positions()[i];
      if (Number.isFinite(y) && Math.abs(y - was.y) > 1) scrollBy({ top: y - was.y, behavior: 'instant' });
    });
  });

  $effect(() => {
    const can = canEdit;
    if (beside) return;
    return registerCommands([
      ...(can
        ? [
            { id: 'page-edit', title: 'Edit page', group: 'Open page', keys: 'e', icon: 'pencil', keywords: 'write change', run: edit },
            { id: 'page-move', title: 'Move page', group: 'Open page', keys: 'm', icon: 'arrow-right', keywords: 'parent project', run: () => (pageUi.moving = { id: page.id, title: page.title }) },
            { id: 'page-child', title: 'New page inside this one', group: 'Open page', icon: 'plus', keywords: 'child create', run: () => newPage(home, { parent: page }) },
            { id: 'page-trash', title: 'Move page to trash', group: 'Open page', icon: 'trash', keywords: 'delete remove', run: trash },
          ]
        : []),
      { id: 'page-history', title: 'Page history', group: 'Open page', keys: 'h', icon: 'history', keywords: 'versions changes', run: history },
      { id: 'page-link', title: 'Copy permanent link', group: 'Open page', keys: 'y', icon: 'link', keywords: 'url share', run: () => copyLink(page) },
    ]);
  });
</script>

<svelte:window onpopstate={onPop} onpointerdown={closeContents} onfocusin={onFocusIn} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions (links inside handle keys) -->
<article class="reading" onclick={onClick} aria-labelledby="page-title">
  <div class="column">
    {#if page.deleted_at}<TrashedNote {home} {open} by={who(open.by)} />{/if}
    <header>
      <div class="top">
        <nav class="trail" aria-label="Pages above this one">
          <!-- On a phone, one name you can read rather than four you cannot. -->
          <a class="up" href={trail.at(-1)?.href ?? pagesHref(home.base)}><Icon name="chevron-left" size={14} /><span dir="auto">{trail.at(-1)?.title ?? home.title ?? 'Pages'}</span></a>
          <span class="all">
          <a href={pagesHref(home.base)}>{home.title ?? 'Pages'}</a>
          {#each trail.length > 2 ? [trail[0], null, trail.at(-1)] : trail as t (t?.id ?? '')}
            <Icon name="chevron-right" size={13} />
            {#if t}
              <a href={t.href} dir="auto">{t.title}</a>
            {:else}
              <Menu label="{trail.length - 2} more pages above" placement="bottom-start" triggerClass="between" items={trail.slice(1, -1).map((m) => ({ label: m.title, icon: 'page', href: m.href }))}>
                {#snippet trigger()}<Icon name="more" size={16} />{/snippet}
              </Menu>
            {/if}
          {/each}
          </span>
        </nav>
        <div class="tools">
          <IconButton icon="link" label="Copy permanent link" shortcut="Y" onclick={() => copyLink(page)} />
          {#if !page.deleted_at}
            <Menu label="More actions for {page.title}" items={menu} triggerClass="page-actions">
              {#snippet trigger()}<Icon name="more" size={18} />{/snippet}
            </Menu>
          {/if}
          {#if canEdit}<Button icon="pencil" onclick={edit} {@attach tooltip('Edit page', { shortcut: 'E' })}>Edit</Button>{/if}
        </div>
      </div>
      <h1 id="page-title" tabindex="-1" dir="auto">{page.title}</h1>
      <div class="by">
        <Avatar user={page.updated_by} size={20} decorative />
        <span>{name} {page.version > 1 ? 'changed this' : 'wrote this'} <time datetime={page.updated_at} title={formatDateTime(page.updated_at)}>{relativeTime(page.updated_at)}</time></span>
        {#if long}
          <!-- Where there is no room beside the text; it opens over it. -->
          <details class="contents-small" bind:open={contentsOpen} bind:this={contents} onkeydown={onContentsKey}>
            <summary><Icon name="bullets" size={16} /><span>On this page</span></summary>
            <div class="drop"><Contents {headings} positions={() => text?.positions() ?? []} label={false} /></div>
          </details>
        {/if}
      </div>
      {#if writesPaused()}<PausedNote />{/if}
      <KeptDraft draft={page.short_id} {why} href={canEdit ? `${page.path}?view=edit` : ''} />
    </header>

    {#if page.body.trim()}
      <div class="text">
        <PageText bind:this={text} bind:headings source={page.body} project={home.project} />
        {#key page.id}<TicketFromText {open} {canEdit} element={() => text?.element()} />{/key}
      </div>
    {:else}
      <div class="blank">
        <p>This page has no text yet.</p>
        {#if canEdit}<Button icon="pencil" onclick={edit}>Write something</Button>{/if}
      </div>
    {/if}

    {#if children.length}
      <section class="inside" aria-labelledby="page-inside">
        <h2 id="page-inside">Inside this page</h2>
        <ul role="list">
          {#each children as c (c.id)}
            <li>
              <a href={pathOf([...page.ancestors, page, c])}><Icon name="page" size={16} /><span class="name" dir="auto">{c.title}</span><time datetime={c.updated_at}>{relativeTime(c.updated_at)}</time></a>
            </li>
          {/each}
        </ul>
      </section>
    {/if}
    {#if !page.deleted_at}<MentionedIn path="/pages/{page.id}/backlinks" project={page.project.id} big />{/if}
  </div>
  <aside class="rail">
    {#if long}<Contents {headings} positions={() => text?.positions() ?? []} />{/if}
  </aside>
</article>

<style>
  /* The text keeps its measure; the contents stand beside it where there is
     room, whether there are any or not, so pages do not jump sideways. */
  .reading {
    display: grid;
    grid-template-columns: minmax(0, 43rem) minmax(0, 1fr);
    gap: var(--space-16);
  }
  .column {
    min-width: 0;
  }
  .rail {
    min-width: 0;
  }
  .rail > :global(nav) {
    position: sticky;
    top: calc(var(--topbar-height) + var(--space-8));
    max-width: 240px;
    max-height: calc(100dvh - var(--topbar-height) - var(--space-16));
    overflow-y: auto;
  }
  /* As tall as what stands above the text in the editor. */
  header {
    margin-bottom: 38px;
  }
  .top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-4);
    margin-bottom: var(--space-4);
  }
  .trail,
  .all {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    min-width: 0;
  }
  .trail {
    color: var(--text-faint);
    font-size: var(--text-sm);
  }
  .trail :global(.icon) {
    flex: none;
  }
  .trail a {
    overflow: hidden;
    color: var(--text-muted);
    text-decoration: none;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .trail .up {
    display: none;
  }
  .trail a:hover {
    color: var(--text);
    text-decoration: underline;
  }
  .trail :global(.between) {
    height: 20px;
    padding: 0 var(--space-1);
    color: var(--text-muted);
  }
  h1 {
    font-size: 2.375rem;
    line-height: 1.12;
    letter-spacing: -0.03em;
    overflow-wrap: anywhere;
    text-wrap: wrap; /* as in the editor */
  }
  h1:focus {
    outline: none;
  }
  .tools {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    flex: none;
  }
  .tools :global(.page-actions) {
    justify-content: center;
    width: var(--control-md);
    height: var(--control-md);
    color: var(--text-muted);
  }
  .tools :global(.page-actions:hover) {
    background: var(--surface-2);
    color: var(--text);
  }
  .by {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin: var(--space-3) 0 0;
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .text {
    position: relative;
  }
  .blank {
    display: grid;
    justify-items: start;
    gap: var(--space-3);
    color: var(--text-muted);
  }
  .blank p {
    margin: 0;
  }
  .inside {
    margin-top: var(--space-12);
  }
  .inside h2 {
    margin-bottom: var(--space-2);
    font-size: var(--text-lg);
  }
  .inside ul {
    margin: 0;
    padding: 0;
    border-top: 1px solid var(--border);
    list-style: none;
  }
  .inside a {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    min-height: 44px;
    border-bottom: 1px solid var(--border);
    color: var(--text-muted);
    text-decoration: none;
  }
  .inside a:hover .name {
    text-decoration: underline;
  }
  .inside a :global(.icon) {
    flex: none;
  }
  .name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    color: var(--text);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .inside time {
    font-size: var(--text-sm);
    white-space: nowrap;
  }
  .contents-small {
    display: none;
    position: relative;
    margin: -5px 0 -5px auto;
  }
  .contents-small summary {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    height: 30px;
    padding: 0 var(--space-2-5);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    color: var(--text);
    list-style: none;
    white-space: nowrap;
    cursor: pointer;
  }
  .contents-small summary::-webkit-details-marker {
    display: none;
  }
  .contents-small summary:hover,
  .contents-small[open] summary {
    background: var(--surface-2);
  }
  .drop {
    position: absolute;
    top: calc(100% + var(--space-1));
    right: 0;
    z-index: 2;
    width: min(320px, calc(100vw - 2 * var(--space-4)));
    max-height: 60dvh;
    padding: var(--space-3);
    overflow-y: auto;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    background: var(--overlay);
    box-shadow: var(--shadow-3);
  }
  @media (max-width: 1200px) {
    .reading {
      grid-template-columns: minmax(0, 43rem);
    }
    .rail {
      display: none;
    }
    .contents-small {
      display: block;
    }
  }
  @media (max-width: 560px) {
    header {
      margin-bottom: 34px;
    }
    .all {
      display: none;
    }
    .trail .up {
      display: flex;
      align-items: center;
      gap: var(--space-1-5);
      min-height: 34px;
    }
    /* The mark alone: the name of who changed it needs the room. */
    .contents-small summary span {
      position: absolute;
      width: 1px;
      height: 1px;
      overflow: hidden;
      clip-path: inset(50%);
    }
    .up span {
      overflow: hidden;
      text-overflow: ellipsis;
    }
    h1 {
      font-size: 1.75rem;
    }
  }
</style>
