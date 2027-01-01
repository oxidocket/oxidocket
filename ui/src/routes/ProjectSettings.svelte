<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import { tick, untrack } from 'svelte';
  // Project settings for project admins: details, members, statuses, the
  // workflow (allowed moves), issue types, and archiving.
  import Button from '../components/Button.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Icon from '../components/Icon.svelte';
  import Input from '../components/Input.svelte';
  import Select from '../components/Select.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import Textarea from '../components/Textarea.svelte';
  import Dialog from '../components/Dialog.svelte';
  import Files from '../issues/settings/Files.svelte';
  import Members from '../issues/settings/Members.svelte';
  import PausedNote from '../components/PausedNote.svelte';
  import { instance, writesPaused } from '../state/instance.svelte.js';
  import Statuses from '../issues/settings/Statuses.svelte';
  import Types from '../issues/settings/Types.svelte';
  import Workflow from '../issues/settings/Workflow.svelte';
  import { api, ApiError } from '../lib/api.js';
  import { MISSING_PROJECT, VISIBILITY, hasTickets } from '../lib/projects.js';
  import AreaSwitches from './projects/AreaSwitches.svelte';
  import PublicSwitches from './projects/PublicSwitches.svelte';
  import TicketsOff from './projects/TicketsOff.svelte';
  import { showParts } from '../state/arrival.svelte.js';
  import { nav, page } from '../state/nav.svelte.js';
  import { projectMeta } from '../state/projectMeta.svelte.js';
  import { loadProjects } from '../state/projects.svelte.js';
  import { errorText, failToast } from '../state/issues.svelte.js';
  import { guardUnsaved } from '../state/leaveGuard.js';
  import { saved, toast } from '../state/toasts.svelte.js';
  import ExportPanel from '../portability/ExportPanel.svelte';
  import { session } from '../state/session.svelte.js';

  /** @type {{ params: { key: string, tab?: string } }} */
  let { params } = $props();

  const TABS = [
    { id: 'general', label: 'Details', icon: 'projects' },
    { id: 'members', label: 'Members', icon: 'users' },
    { id: 'files', label: 'Files', icon: 'paperclip' },
    { id: 'statuses', label: 'Statuses', icon: 'layers', tickets: true },
    { id: 'workflow', label: 'Workflow', icon: 'arrow-right', tickets: true },
    { id: 'types', label: 'Issue types', icon: 'ticket', tickets: true },
  ];
  const meta = $derived(projectMeta(params.key));
  const tab = $derived(TABS.some((t) => t.id === params.tab) ? params.tab : 'general');
  const shownTabs = $derived(TABS.filter((t) => meta.ticketsOn || !t.tickets));
  const base = $derived(`/projects/${encodeURIComponent(meta.key)}`);

  let form = $state({ name: '', description: '', visibility: 'private' });
  let errors = $state({});
  let saving = $state(false);
  let areas = $state({ tickets: true, pages: true });
  let areaErrors = $state({});
  let confirmArchive = $state(false);
  let archiving = $state(false);

  $effect(() => {
    meta.load();
  });
  $effect(() => meta.follow());
  $effect(() => {
    void nav.path; // the router clears page titles on every path change (tabs too)
    if (meta.project) page.title = meta.project.name;
    page.missing = meta.status === 'missing';
  });
  // From the palette (#export) or the Projects list (#archive).
  showParts(() => !!meta.project);
  // On narrow screens the tabs scroll sideways: keep the current one in view.
  /** @type {HTMLElement} */ let tabsNav = $state();
  // (Only the strip scrolls, never the page.)
  $effect(() => {
    void tab;
    const nav = tabsNav;
    if (!nav) return;
    tick().then(() => {
      const strip = nav.querySelector('ul');
      const current = strip?.querySelector('[aria-current="page"]');
      if (!strip || !current) return;
      const s = strip.getBoundingClientRect();
      const c = current.getBoundingClientRect();
      const pad = 16;
      if (c.right > s.right) strip.scrollLeft += c.right - s.right + pad;
      else if (c.left < s.left) strip.scrollLeft -= s.left - c.left + pad;
    });
  });
  // Fill the form when the project (re)loads: a switch below or someone else
  // can cause that, so a field that was edited here keeps its text.
  let loaded = { id: '' };
  $effect(() => {
    const p = meta.project;
    if (!p) return;
    const now = { name: p.name, description: p.description ?? '', visibility: p.visibility };
    untrack(() => {
      for (const field of Object.keys(now)) {
        if (loaded.id !== p.id || form[field] === loaded[field]) form[field] = now[field];
      }
    });
    loaded = { id: p.id, ...now };
  });

  // Leaving with unsaved edits asks first.
  $effect(() =>
    guardUnsaved('Your changes to this project are not saved yet.', (href) => {
      // Its other tabs keep the form.
      if (href && new URL(href, 'http://x').pathname.startsWith(`${base}/settings`)) return false;
      return !!meta.project && loaded.id === meta.project.id && Object.keys(form).some((field) => form[field] !== loaded[field]);
    }),
  );

  $effect(() => {
    const p = meta.project;
    if (p) areas = { tickets: hasTickets(p), pages: p.pages_enabled !== false };
  });

  /** Switches one field of this project, at once. @returns {(value: boolean) => Promise<void>} */
  function setter(field) {
    const [path, shown] = [base, meta];
    return async (value) => {
      await api.patch(path, { [field]: value });
      await shown.reloadProject();
    };
  }

  /** A switch takes effect at once, and goes back when the server refuses. */
  async function saveAreas(patch) {
    areaErrors = {};
    const [[field, on]] = Object.entries(patch);
    const set = setter(field);
    try {
      await set(on);
      saved(field === 'tickets_enabled' ? 'Issues' : 'Pages', {
        verb: on ? 'turned on' : 'turned off',
        detail: on ? '' : 'Nothing was deleted.',
        undo: () => set(!on),
      });
    } catch (err) {
      areas = { tickets: meta.ticketsOn, pages: meta.project?.pages_enabled !== false };
      if (err instanceof ApiError && err.status === 422) areaErrors = err.fieldErrors;
      else failToast('', err);
    }
  }

  async function savePublic(patch) {
    const [[field, on]] = Object.entries(patch);
    const what = field === 'tickets_public' ? 'Issues' : 'Pages';
    const set = setter(field);
    try {
      await set(on);
      toast.success(on ? `${what} are public now` : `${what} are no longer public`);
    } catch (err) {
      failToast('', err);
    }
  }

  async function save(e) {
    e.preventDefault();
    saving = true;
    errors = {};
    try {
      const p = await api.patch(base, { name: form.name.trim(), description: form.description, visibility: form.visibility });
      // Nothing is unsaved now: show what the server kept.
      loaded = { id: '' };
      meta.project = p;
      loadProjects({ force: true });
      toast.success('Saved');
    } catch (err) {
      if (err instanceof ApiError && err.status === 422) errors = err.fieldErrors;
      else failToast('', err);
    } finally {
      saving = false;
    }
  }

  async function setArchived(archived) {
    archiving = true;
    try {
      if (archived) await api.delete(base);
      else await api.patch(base, { is_archived: false });
      await meta.reloadProject();
      loadProjects({ force: true });
      confirmArchive = false;
      toast.success(archived ? `Archived ${meta.project.name}` : `Restored ${meta.project.name}`);
    } catch (err) {
      failToast('', err);
    } finally {
      archiving = false;
    }
  }
</script>

<div class="page settings">
  {#if meta.status === 'loading' || meta.status === 'idle'}
    <Skeleton width="260px" height="28px" />
    <div style="height:24px"></div>
    <Skeleton lines={6} />
  {:else if meta.status !== 'ready'}
    <div class="panel"><EmptyState level={1} icon="search" title="No project called {params.key}">{MISSING_PROJECT}</EmptyState></div>
  {:else if !meta.isAdmin}
    <div class="panel">
      <EmptyState level={1} icon="lock" title="Only project admins can change settings">
        Ask an admin of {meta.project.name} to change {meta.ticketsOn ? 'members, statuses, the workflow or issue types' : 'its details or members'}.
        {#snippet actions()}<Button href="/projects/{encodeURIComponent(meta.key)}">Back to {meta.project.name}</Button>{/snippet}
      </EmptyState>
    </div>
    <!-- Anyone in the project may see the workflow: why a move is refused. -->
    {#if meta.ticketsOn}<div class="readonly"><Workflow {meta} readonly /></div>{/if}
  {:else}
    <header class="page-header">
      <div>
        <h1 tabindex="-1">Settings</h1>
        <p>How <a href="/projects/{encodeURIComponent(meta.key)}">{meta.project.name}</a> works: who's in it{meta.ticketsOn ? ', the steps issues go through and the kinds of work it tracks' : ' and what it holds'}.</p>
      </div>
    </header>

    <div class="layout">
      <nav aria-label="Project settings sections" bind:this={tabsNav}>
        <ul role="list">
          {#each shownTabs as t (t.id)}
            <li>
              <a href="/projects/{encodeURIComponent(meta.key)}/settings/{t.id}" aria-current={tab === t.id ? 'page' : undefined}>
                <Icon name={t.icon} size={16} />{t.label}
              </a>
            </li>
          {/each}
        </ul>
      </nav>

      <!-- During maintenance every control here is disabled at once (and says why). -->
      <fieldset class="content" disabled={writesPaused()}>
        <PausedNote />
        {#if tab === 'general'}
          <section class="panel card" aria-labelledby="gen-h">
            <h2 id="gen-h">Details</h2>
            <p class="lede">The key {meta.project.key} {meta.ticketsOn ? "prefixes every issue number and can't" : "can't"} be changed.</p>
            <form class="form" onsubmit={save} novalidate>
              <Input label="Name" bind:value={form.name} error={errors.name} maxlength={80} disabled={meta.project.is_archived} />
              <Textarea label="Description" bind:value={form.description} error={errors.description} optional rows={3} disabled={meta.project.is_archived} />
              <Select
                label="Who can see it"
                bind:value={form.visibility}
                error={errors.visibility}
                options={Object.entries(VISIBILITY).map(([value, v]) => ({ value, label: v.label }))}
                disabled={meta.project.is_archived}
              />
              <div class="actions"><Button variant="primary" type="submit" loading={saving} disabled={meta.project.is_archived}>Save changes</Button></div>
            </form>
          </section>

          <section class="panel card" aria-labelledby="areas-h" id="areas">
            <h2 id="areas-h" tabindex="-1">Issues and pages</h2>
            <p class="lede">Turn off what this project doesn't need. It is hidden from everyone, kept as it is, and comes back when you turn it on again.</p>
            <AreaSwitches bind:tickets={areas.tickets} bind:pages={areas.pages} errors={areaErrors} legend="What this project holds" hideLegend disabled={meta.project.is_archived} onchange={saveAreas} />
          </section>

          <section class="panel card" aria-labelledby="public-h" id="public">
            <h2 id="public-h" tabindex="-1">Access without signing on</h2>
            <p class="lede">Let anyone with the address read this project, also search engines. They see a “Team member” in place of each person. Email addresses are hidden, but names that someone typed in a text stay.</p>
            <PublicSwitches project={meta.project} allowed={instance.public_access_enabled} tickets={meta.ticketsOn} pages={meta.project.pages_enabled !== false} disabled={meta.project.is_archived} onchange={savePublic} />
          </section>

          <section class="panel card" aria-labelledby="export-h" id="export">
            <h2 id="export-h" tabindex="-1">Export</h2>
            <p class="lede">Download everything in {meta.project.key} as an archive, also what is turned off: issues, comments, history, boards and sprints, pages with all their versions, the files in them, and the people they mention. It is an open format you can read with standard tools or import into another OxiDocket.</p>
            <ExportPanel
              storageKey="project-{meta.project.id}"
              options={session.user?.is_admin ? [{ id: 'include_emails', label: 'Include email addresses', hint: 'Helps match people to existing accounts when importing elsewhere.', sensitive: true }] : []}
              start={(o) => api.post(`/projects/${encodeURIComponent(meta.key)}/export${o.include_emails ? '?include_emails=true' : ''}`)}
            />
          </section>

          <section id="archive" class="panel card danger-zone" aria-labelledby="arch-h">
            <h2 id="arch-h" tabindex="-1">{meta.project.is_archived ? 'Restore project' : 'Archive project'}</h2>
            {#if meta.project.is_archived}
              <p class="lede">This project is archived: its issues are read-only and it's hidden from the sidebar. Restoring makes it editable again.</p>
              <Button icon="refresh" loading={archiving} onclick={() => setArchived(false)}>Restore project</Button>
            {:else}
              <p class="lede">Archiving makes every issue read-only and hides the project from the sidebar. Nothing is deleted, and you can restore it here.</p>
              <Button variant="danger" icon="archive" onclick={() => (confirmArchive = true)}>Archive project</Button>
            {/if}
          </section>
        {:else if tab === 'members'}
          <Members {meta} />
        {:else if tab === 'files'}
          <Files {meta} />
        {:else if !meta.ticketsOn}
          <div class="panel"><TicketsOff projectKey={meta.key} name={meta.project.name} isAdmin level={2} /></div>
        {:else if tab === 'statuses'}
          <Statuses {meta} />
        {:else if tab === 'workflow'}
          <Workflow {meta} />
        {:else}
          <Types {meta} />
        {/if}
      </fieldset>
    </div>
  {/if}
</div>

<Dialog bind:open={confirmArchive} title="Archive {meta.project?.name}?" size="sm" description="Its issues become read-only and it leaves the sidebar. You can restore it from these settings.">
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (confirmArchive = false)}>Keep it active</Button>
    <Button variant="danger" loading={archiving} onclick={() => setArchived(true)}>Archive project</Button>
  {/snippet}
</Dialog>

<style>
  .readonly {
    margin-top: var(--space-6);
  }
  .layout {
    display: grid;
    grid-template-columns: 200px minmax(0, 1fr);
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
  nav a {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    padding: var(--space-2) var(--space-3);
    border-radius: var(--radius-sm);
    color: var(--text-muted);
    font-weight: var(--weight-medium);
    text-decoration: none;
  }
  nav a:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  nav a[aria-current='page'] {
    background: var(--surface-3);
    color: var(--text);
  }
  nav a[aria-current='page'] :global(.icon) {
    color: var(--accent);
  }
  .content {
    margin: 0;
    padding: 0;
    border: 0;
    min-inline-size: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-6);
    min-width: 0;
  }
  .content :global(.card),
  .readonly :global(.card) {
    padding: var(--space-6);
  }
  .content :global(.card > h2),
  .readonly :global(.card > h2) {
    font-size: var(--text-lg);
  }
  .content :global(.card > .lede),
  .readonly :global(.card > .lede) {
    color: var(--text-muted);
    margin: var(--space-1) 0 var(--space-5);
    max-width: 62ch;
  }
  .form {
    display: grid;
    gap: var(--space-4);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
  }
  /* Linked to by hash: clear of the top bar. */
  section[id] {
    scroll-margin-top: calc(var(--topbar-height) + var(--space-4));
  }
  .danger-zone {
    border-color: color-mix(in srgb, var(--danger) 35%, var(--border));
  }
  @media (max-width: 900px) {
    .layout {
      /* minmax(0, …): the tab row scrolls within itself, not the page. */
      grid-template-columns: minmax(0, 1fr);
      gap: var(--space-4);
    }
    nav {
      position: static;
      min-width: 0;
    }
    ul {
      grid-auto-flow: column;
      overflow-x: auto;
      /* A thin bar shows there is more to scroll to. */
      scrollbar-width: thin;
      scroll-padding-inline: var(--space-4);
    }
    nav a {
      white-space: nowrap;
    }
  }
</style>
