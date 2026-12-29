<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Every address of pages: the outline of a project or a personal space, a page to read, write
  // or look back through, a new page and the trash. `view` in the query says
  // which, so no page can have a name that collides with a screen.
  import { tick, untrack } from 'svelte';
  import Button from '../components/Button.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import { focusPageHeading } from '../lib/a11y.js';
  import { createAnnouncer } from '../lib/announce.js';
  import { newPageKey } from '../lib/pages/drafts.js';
  import { baseOf, basePath, pagesHref, shortIdIn } from '../lib/pages/paths.js';
  import { MISSING_PROJECT } from '../lib/projects.js';
  import { takeStrayKeys } from '../lib/strayKeys.js';
  import { pageUi } from '../pages/actions.svelte.js';
  import { homeOf, metaOf } from '../pages/home.svelte.js';
  import KeptDraft from '../pages/KeptDraft.svelte';
  import MoveDialog from '../pages/MoveDialog.svelte';
  import Outline from '../pages/Outline.svelte';
  import PageEditor from '../pages/PageEditor.svelte';
  import PageHistory from '../pages/PageHistory.svelte';
  import PageTrash from '../pages/PageTrash.svelte';
  import PageView from '../pages/PageView.svelte';
  import StaleNote from '../pages/StaleNote.svelte';
  import OpenedNote from '../spaces/OpenedNote.svelte';
  import SpaceSettings from '../spaces/SpaceSettings.svelte';
  import IssuePanel from '../issues/IssuePanel.svelte';
  import { toSearch } from '../lib/issueFilters.js';
  import { registerCommands } from '../state/registry.svelte.js';
  import { issueUi } from '../state/issueUi.svelte.js';
  import { live } from '../state/live.svelte.js';
  import { correctAddress, nav, navigate, page as shellPage } from '../state/nav.svelte.js';
  import { OpenPage } from '../state/openPage.svelte.js';
  import { refsHeard } from '../state/references.svelte.js';
  import { session } from '../state/session.svelte.js';
  import { instance } from '../state/instance.svelte.js';
  import { adoptSpace, CREATE_SPACE, mySpace, spaces, spaceTitle } from '../state/spaces.svelte.js';
  import AreaOff from './projects/AreaOff.svelte';

  /** @type {{ params: { key?: string, space?: string, path?: string, id?: string }, query: Record<string, string> }} */
  let { params, query } = $props();

  const open = new OpenPage();
  /** One page, or a screen about all of them. */
  const one = $derived(!!(params.path || params.id));
  const page = $derived(one ? open.page : null);
  $effect(() => {
    void [params.path, params.id];
    if (one) untrack(() => open.load(nav.path));
    else untrack(() => open.stop());
  });
  $effect(() => () => open.stop());
  /** Nothing tells us that a page or your access is back, so whoever returns to the tab, or asks, finds out. */
  function recheck() {
    if (one) open.recheck(nav.path);
    meta?.recheck();
  }

  // ---- Where the pages live ----
  // As text, which stays the same while the page is refreshed.
  const written = (base) => (base.space ? `space ${base.space}` : `project ${base.project}`);
  const read = (text) => (text.startsWith('space ') ? { space: text.slice(6) } : { project: text.slice(8) });
  const leadsTo = $derived(page ? written(baseOf(page)) : params.space ? `space ${params.space}` : params.key ? `project ${params.key.toUpperCase()}` : null);
  // An open page that moves to another project stays on the screen, with all
  // that is being written, until we know what you may do there.
  let settled = $state.raw({ page: null, at: null });
  const at = $derived(page && settled.page === page.id && ['idle', 'loading'].includes(metaOf(read(leadsTo)).status) ? settled.at : leadsTo);
  $effect(() => {
    if (at === leadsTo) settled = { page: page?.id ?? null, at };
    else metaOf(read(leadsTo)).load();
  });
  const base = $derived(at ? read(at) : null);
  const key = $derived(base?.project ?? null);
  const meta = $derived(base ? metaOf(base) : null);
  const projectId = $derived(meta?.project?.id ?? null);
  const home = $derived(base ? homeOf(base) : null);
  const space = $derived(home?.space ?? null);
  // Renamed, or written in another case: the address follows. (That of a page does by itself.)
  $effect(() => {
    if (one || !space || !params.space || space.name === params.space) return;
    const now = space;
    untrack(() => {
      adoptSpace(now);
      correctAddress(basePath({ space: now.name }) + location.search);
    });
  });
  $effect(() => {
    pageUi.openId = page?.id ?? null;
    pageUi.space = space?.name ?? null;
    return () => Object.assign(pageUi, { openId: null, space: null });
  });
  $effect(() => {
    const m = meta;
    if (!m) return;
    untrack(() => m.load());
    return m.follow();
  });
  // Your access is back: so is the page, perhaps.
  let lost = false;
  $effect(() => {
    const now = meta?.status;
    if (now === 'missing') lost = true;
    if (now !== 'ready' || !lost) return;
    lost = false;
    untrack(() => one && ['noaccess', 'missing'].includes(open.status) && open.load(nav.path));
  });
  const store = $derived(home?.store ?? null);
  $effect(() => {
    if (store) untrack(() => store.load());
  });
  $effect(() => {
    if (store && projectId) return store.follow(projectId);
  });

  // ---- Live ----
  let said = $state('');
  const announcer = createAnnouncer({ set: (t) => (said = t) });
  $effect(() => () => announcer.dispose());
  const who = (id) => {
    const u = meta?.user(id);
    return !id ? '' : id === session.user?.id ? 'You' : u ? u.display_name || u.username : 'Someone';
  };
  const openProject = $derived(page?.project.id ?? null);
  $effect(() => {
    if (!openProject) return;
    return live.subscribe([`project:${openProject}`], (ev) => {
      const { data } = ev;
      const mine = !data?.actor_id || data.actor_id === session.user?.id;
      if (!mine && data.page_id === open.page?.id) {
        const did = { 'page.updated': 'changed', 'page.moved': 'moved', 'page.deleted': 'deleted', 'page.restored': 'restored' }[ev.kind];
        if (did) announcer.say(`${who(data.actor_id)} ${did} this page`, who(data.actor_id));
      }
      refsHeard(ev);
      open.receive(ev);
    });
  });

  // ---- The shell ----
  const status = $derived(
    meta?.over ? 'over' : one && open.status !== 'ready' ? (open.status === 'idle' ? 'loading' : open.status) : meta?.status === 'missing' ? 'missing-project' : meta?.status === 'error' && !meta.project ? 'error' : meta?.project && !meta.pagesOn ? 'off' : meta?.project ? 'ready' : 'loading',
  );
  $effect(() => {
    void nav.path; // the router clears these on every new path
    if (base) issueUi.contextProject = key ?? '';
    shellPage.title = page?.title ?? '';
    // Nothing to show, but no mistake in the address either.
    const still = unmade ? spaceTitle({ owner: session.user }) : status === 'over' && !one ? spaceTitle({ name: base.space }) : '';
    shellPage.project = meta?.project?.name ?? still;
    shellPage.projectKey = key ?? '';
    shellPage.space = base?.space ?? '';
    shellPage.view = status === 'ready' ? view : status === 'loading' ? null : 'read';
    shellPage.missing = ['missing', 'missing-project', 'deleted', 'noaccess', 'over'].includes(status) && !still;
  });

  const view = $derived(one ? (query.view === 'history' ? 'history' : query.view === 'edit' && home?.mayWrite && !page?.deleted_at ? 'edit' : 'read') : query.view === 'trash' && home?.mayWrite ? 'trash' : query.view === 'new' && home?.mayWrite ? 'new' : query.view === 'settings' && space && meta?.hasSettings ? 'settings' : 'outline');

  // An issue from the text or from "Mentioned in", beside the page one reads.
  const issueKey = $derived(one && view === 'read' && query.issue ? String(query.issue).toUpperCase() : null);
  let panelOpen = $state(false);
  function closeIssue() {
    const key = issueKey;
    const { issue: _, ...rest } = nav.query;
    navigate(`${nav.path}${toSearch(rest)}`, { scroll: false });
    tick().then(() => (document.querySelector(`.reading a[href="/issues/${key}"]`) ?? document.getElementById('page-title'))?.focus({ preventScroll: true }));
  }
  $effect(() => {
    if (!panelOpen) return;
    return registerCommands([{ id: 'list-close', title: 'Close the issue', group: 'Open issue', keys: 'escape', palette: false, run: closeIssue }]);
  });

  // One editor per page, and per visit to "New page". When a new page is
  // created while someone writes on, the editor stays and the address follows.
  let visits = 0;
  let last = '';
  let made = null;
  const editor = $derived.by(() => {
    if (view === 'new' && last !== 'new') visits++;
    last = view;
    return view === 'new' || (made && page?.id === made) ? `new-${visits}` : page?.id;
  });
  function created(next) {
    made = next.id;
    correctAddress(`${next.path}?view=edit`);
    open.adopt(next);
  }

  // Writing ended without your doing: what you wrote is shown at the top.
  const wrote = (v) => ['edit', 'new'].includes(v);
  let writing = false;
  let ignoring = () => {};
  $effect(() => () => ignoring());
  $effect(() => {
    const now = status === 'ready' ? view : status;
    if (writing && !wrote(now) && now !== 'loading' && wrote(query.view)) {
      scrollTo({ top: 0, behavior: 'instant' });
      ignoring = takeStrayKeys();
    }
    if (now !== 'loading') writing = wrote(now);
  });
  const draft = $derived((one ? (page?.short_id ?? params.id ?? shortIdIn(nav.path)) : null) ?? newPageKey(home?.ref ?? key ?? ''));

  // The shell moves focus when the path changes; between the screens of one
  // path that is up to us. The editor focuses itself.
  let before = '';
  $effect(() => {
    const now = `${nav.route?.name} ${view}`;
    const place = nav.path;
    if (status !== 'ready') return;
    const [was, wasAt] = before.split('\n');
    before = `${now}\n${place}`;
    if (was && was !== now && wasAt === place && !wrote(view)) tick().then(() => focusPageHeading(document.getElementById('main')));
  });

  const byShortId = (id) => (id ? ([...home.store.tree.byId.values()].find((n) => n.short_id === id) ?? null) : null);
  const treeReady = $derived(home && !['idle', 'loading'].includes(home.store.status));

  /** Your own name, and nothing there yet. */
  const unmade = $derived(!!base?.space && base.space.toLowerCase() === session.user?.username?.toLowerCase() && spaces.status === 'ready' && !mySpace());
  const on = $derived(instance.personal_spaces_enabled !== false);

  // Missing and private look the same, down to the words.
  const GONE = $derived({
    missing: { icon: 'search', title: 'This page isn’t here', body: 'It may have been deleted, or you might not have access to it.' },
    deleted: { icon: 'trash', title: open.by ? `${who(open.by)} deleted this page` : 'This page was deleted', body: base?.space ? 'Those who can write here can bring it back from the trash for 30 days.' : 'Members of the project can bring it back from the trash for 30 days.' },
    noaccess: { icon: 'lock', title: 'You can’t see this page any more', body: 'It was moved or deleted, or your access ended while you were reading.' },
    'missing-project': unmade
      ? { icon: 'page', title: 'You have no personal project yet', body: on ? 'It is a place for your own pages. Nobody else can read it until you share it.' : 'Personal projects are switched off here. An administrator can switch them on.' }
      : base?.space
        ? { icon: 'search', title: `No personal project called ${base.space}`, body: 'Check the name in the address, or ask its owner to share it with you.' }
        : { icon: 'search', title: `No project called ${key}`, body: MISSING_PROJECT },
    over: { icon: 'lock', title: 'Your hour in this personal project is over', body: 'You can open it again with a reason. Its owner is told each time.' },
  });
</script>

<svelte:window onfocus={recheck} />

<div class="page page--wide pages" class:with-panel={panelOpen}>
  <div class="visually-hidden" aria-live="polite" aria-atomic="true">{said}</div>
  {#if GONE[status]}
    <div class="panel">
      <EmptyState level={1} icon={GONE[status].icon} title={GONE[status].title}>
        {GONE[status].body}
        {#snippet actions()}
          {#if !unmade && status !== 'over'}<Button icon="refresh" onclick={recheck}>Check again</Button>{/if}
          {#if status === 'deleted' && base}<Button href={pagesHref(base)}>See all pages</Button>{:else if status === 'over'}<Button href="/admin/spaces">Go to the list of personal projects</Button>{:else if base?.space}{#if unmade && on}<Button variant="primary" href={CREATE_SPACE}>Create my personal project</Button>{:else}<Button href="/projects">See your projects</Button>{/if}{:else}<Button href="/projects">See your projects</Button>{/if}
        {/snippet}
      </EmptyState>
    </div>
    <div class="left"><KeptDraft {draft} why="It can’t be saved here any more." /></div>
  {:else if status === 'off'}
    <div class="panel"><AreaOff area="pages" projectKey={key ?? params.key ?? ''} name={meta?.project?.name ?? key ?? 'this project'} isAdmin={meta?.isAdmin} /></div>
    <div class="left"><KeptDraft {draft} why="It can’t be saved while pages are off." /></div>
  {:else if status === 'error'}
    <div class="panel">
      <EmptyState level={1} icon="alert" title={one ? 'This page didn’t load' : 'The pages didn’t load'}>
        {open.error || meta?.error}
        {#snippet actions()}<Button icon="refresh" onclick={() => (one && open.status === 'error' ? open.load(nav.path) : meta?.load({ force: true }))}>Try again</Button>{/snippet}
      </EmptyState>
    </div>
  {:else if status === 'loading' || !home}
    <div class="wait" aria-busy="true" aria-label="Loading">
      <Skeleton width="60%" height="36px" />
      <Skeleton width="30%" />
      <div class="lines"><Skeleton lines={7} /></div>
    </div>
  {:else}
  {#if space?.access_expires_at}<OpenedNote {space} onover={() => meta.load({ force: true })} />{/if}
  {#if one && open.stale}<StaleNote what="This page" onretry={() => open.refresh()} />{/if}
  {#if view === 'read'}
    <PageView {home} {open} {who} beside={panelOpen} />
  {:else if wrote(view)}
    <!-- Where a new page goes is known once the tree is. -->
    {#if treeReady || !(query.parent || query.after)}
      {#key editor}<PageEditor {home} open={view === 'edit' ? open : null} parent={byShortId(query.parent)} after={byShortId(query.after)} oncreated={created} />{/key}
    {:else}<Skeleton lines={6} />{/if}
  {:else if view === 'history'}
    <PageHistory {home} {open} {query} />
  {:else if view === 'trash'}
    <PageTrash {home} {projectId} />
  {:else if view === 'settings'}
    <SpaceSettings {meta} />
  {:else}
    {#if home.store.stale}<StaleNote what="This list" onretry={() => home.store.load({ force: true })} />{/if}
    {#if !home.canEdit}<div class="top"><KeptDraft {draft} why="This page can’t be created now." /></div>{/if}
    <Outline {home} project={space ? null : meta?.project} {meta} />
  {/if}
  {/if}
</div>

{#if home}<MoveDialog {home} />{/if}
<IssuePanel {issueKey} onclose={closeIssue} available={status === 'ready'} bind:open={panelOpen} />

<style>
  .pages {
    max-width: 1240px;
  }
  @media (min-width: 1280px) {
    .pages.with-panel {
      max-width: none;
      padding-right: calc(var(--panel-w) + var(--space-6));
    }
  }
  .wait {
    display: grid;
    gap: var(--space-3);
    max-width: 43rem;
  }
  .top > :global(.kept) {
    margin-top: 0;
  }
  .left {
    max-width: 43rem;
    margin-inline: auto;
  }
  .lines {
    margin-top: var(--space-6);
  }
</style>
