<script>
  import Button from '../components/Button.svelte';
  import Avatar from '../components/Avatar.svelte';
  import Badge from '../components/Badge.svelte';
  import Icon from '../components/Icon.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import ProjectSwatch from '../components/ProjectSwatch.svelte';
  import { api, ApiError } from '../lib/api.js';
  import { page } from '../state/nav.svelte.js';
  import { formatDate, relativeTime } from '../lib/format.js';
  import { visibilityOf } from '../lib/projects.js';

  /** Project overview. The work-tracking team builds issues, boards and sprints on top of this. */
  /** @type {{ params: { key: string } }} */
  let { params } = $props();

  let project = $state(null);
  let status = $state('loading');
  let error = $state('');

  $effect(() => {
    const key = params.key;
    const ctrl = new AbortController();
    status = 'loading';
    api
      .get(`/projects/${encodeURIComponent(key)}`, { signal: ctrl.signal })
      .then((p) => {
        project = p;
        page.title = p.name;
        status = 'ready';
      })
      .catch((e) => {
        if (e.name === 'AbortError') return;
        status = e instanceof ApiError && e.status === 404 ? 'missing' : 'error';
        error = e.message;
      });
    return () => ctrl.abort();
  });

</script>

<div class="page">
  {#if status === 'loading'}
    <div class="head">
      <Skeleton width="48px" height="48px" radius="12px" />
      <div class="grow"><Skeleton width="220px" height="24px" /><div style="height:8px"></div><Skeleton width="340px" /></div>
    </div>
  {:else if status === 'missing'}
    <div class="panel">
      <EmptyState level={1} icon="search" title="No project called {params.key}">
        It may have been renamed or archived, or you might not have access.
        {#snippet actions()}<Button href="/projects">See all projects</Button>{/snippet}
      </EmptyState>
    </div>
  {:else if status === 'error'}
    <div class="panel"><EmptyState level={1} icon="alert" title="This project didn’t load">{error}</EmptyState></div>
  {:else if project}
    <header class="head">
      <ProjectSwatch {project} size={48} />
      <div class="grow">
        <div class="title-row">
          <h1>{project.name}</h1>
          <span class="mono key">{project.key}</span>
          {#if project.is_archived}<Badge>Archived</Badge>{/if}
        </div>
        {#if project.description}<p class="desc">{project.description}</p>{/if}
      </div>
    </header>

    <div class="layout">
      <section class="panel main" aria-label="Issues">
        <EmptyState icon="ticket" title="No issues yet">
          Issues in {project.key} will appear here, numbered {project.key}-1, {project.key}-2 and so on.
          {#snippet actions()}
            <Button href="/explorer/createIssue" icon="api">Create one with the API</Button>
          {/snippet}
        </EmptyState>
      </section>

      <aside class="panel details" aria-label="Details">
        <h2>Details</h2>
        <dl>
          <dt>Lead</dt>
          <dd>{#if project.lead}<span class="lead"><Avatar user={project.lead} size={22} decorative />{project.lead.display_name || project.lead.username}</span>{:else}No lead{/if}</dd>
          <dt>Visible to</dt>
          <dd>{visibilityOf(project.visibility).label}</dd>
          {#if project.my_role}<dt>Your role</dt><dd class="cap">{project.my_role}</dd>{/if}
          <dt>Created</dt>
          <dd>{formatDate(project.created_at)}</dd>
          <dt>Updated</dt>
          <dd title={project.updated_at}>{relativeTime(project.updated_at)}</dd>
        </dl>
        <a class="api-link" href="/explorer/getProject"><Icon name="api" size={14} /> GET /projects/{project.key}</a>
      </aside>
    </div>
  {/if}
</div>

<style>
  .head {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    margin-bottom: var(--space-6);
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .title-row {
    display: flex;
    align-items: baseline;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .title-row h1 {
    font-size: var(--text-3xl);
    letter-spacing: -0.03em;
  }
  .key {
    color: var(--text-muted);
  }
  .desc {
    color: var(--text-muted);
    margin-top: var(--space-1);
  }
  .layout {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 280px;
    gap: var(--space-4);
    align-items: start;
  }
  .details {
    padding: var(--space-5);
  }
  .details h2 {
    font-size: var(--text-md);
    margin-bottom: var(--space-3);
  }
  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: var(--space-2-5) var(--space-4);
    margin: 0;
  }
  dt {
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  dd {
    margin: 0;
    font-size: var(--text-sm);
  }
  .cap {
    text-transform: capitalize;
  }
  .lead {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
  }
  .api-link {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    margin-top: var(--space-5);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }
  @media (max-width: 900px) {
    .layout {
      grid-template-columns: 1fr;
    }
  }
</style>
