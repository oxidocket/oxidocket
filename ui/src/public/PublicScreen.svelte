<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The frame of what is public of a project: its name, its areas, and the way to
  // sign on. Within the app, which has a frame, only the areas.
  import Button from '../components/Button.svelte';
  import Logo from '../components/Logo.svelte';
  import ProjectSwatch from '../components/ProjectSwatch.svelte';
  import { arriveAtHeading } from '../lib/a11y.js';
  import { instance } from '../state/instance.svelte.js';
  import { nav, page as shellPage } from '../state/nav.svelte.js';
  import PublicIssue from './PublicIssue.svelte';
  import PublicIssues from './PublicIssues.svelte';
  import PublicPages from './PublicPages.svelte';

  /** @type {{ view: any, inside?: boolean }} */
  let { view, inside = false } = $props();
  const project = $derived(view.project);
  const base = $derived(`/projects/${encodeURIComponent(project.key)}`);
  const inPages = $derived(view.kind === 'page' || view.kind === 'pages');

  $effect(() => {
    void nav.path; // the router clears page titles on every path change
    const title = view.issue ? `${view.issue.key} ${view.issue.summary}` : (view.page?.title ?? project.name);
    Object.assign(shellPage, { title, project: project.name, projectKey: project.key, missing: false });
  });

  // Going on to another issue or page is silent to assistive tech unless we act.
  /** @type {HTMLElement} */ let main = $state();
  let first = true;
  $effect(() => {
    void view;
    if (!first) {
      if (!nav.arrival?.returning) scrollTo({ top: 0, behavior: 'instant' });
      arriveAtHeading(main);
    }
    first = false;
  });
</script>

{#snippet areas()}
  {#if project.issues && project.pages}
    <nav class="areas" aria-label="Project">
      <a href={base} aria-current={inPages ? undefined : 'true'}>Issues</a>
      <a href="{base}/pages" aria-current={inPages ? 'true' : undefined}>Pages</a>
    </nav>
  {/if}
{/snippet}

{#snippet content()}
  {#if view.kind === 'issue'}
    {#key view.issue.key}<PublicIssue issue={view.issue} first={view.comments} {base} />{/key}
  {:else if view.kind === 'issues'}
    {#key project.key}<PublicIssues {project} />{/key}
  {:else}
    <PublicPages {project} nodes={view.nodes} page={view.page} />
  {/if}
{/snippet}

{#if inside}
  <div class="page" bind:this={main}>
    <p class="note">You are not a member of {project.name}. This is what everyone can read.</p>
    {@render areas()}
    {@render content()}
  </div>
{:else}
  <a class="skip" href="#main">Skip to content</a>
  <header class="bar">
    <a class="project" href={base}><ProjectSwatch {project} size={24} /><span dir="auto">{project.name}</span></a>
    {@render areas()}
    <span class="end">
      <span class="instance"><Logo size={20} name={instance.name} src={instance.logo_url} /></span>
      <Button size="sm" href="/login?next={encodeURIComponent(nav.href)}">Sign on</Button>
    </span>
  </header>
  <main id="main" tabindex="-1" bind:this={main}>{@render content()}</main>
{/if}

<style>
  .bar {
    position: sticky;
    top: 0;
    z-index: var(--z-topbar);
    display: flex;
    align-items: center;
    gap: var(--space-2) var(--space-6);
    min-height: var(--topbar-height);
    padding: var(--space-2) var(--space-6);
    border-bottom: 1px solid var(--border);
    background: var(--surface);
  }
  .project {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    min-width: 0;
    color: var(--text);
    font-weight: var(--weight-semibold);
    text-decoration: none;
  }
  .project > span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .areas {
    display: flex;
    gap: var(--space-1);
  }
  .page .areas {
    margin-bottom: var(--space-6);
  }
  .areas a {
    padding: var(--space-1-5) var(--space-3);
    border-radius: var(--radius-md);
    color: var(--text-muted);
    text-decoration: none;
  }
  .areas a:hover {
    color: var(--text);
  }
  .areas a[aria-current] {
    background: var(--accent-soft);
    color: var(--text);
  }
  .instance {
    display: flex;
  }
  .end {
    display: flex;
    flex: none;
    align-items: center;
    gap: var(--space-4);
    margin-left: auto;
  }
  main {
    max-width: var(--content-max);
    margin: 0 auto;
    padding: var(--space-8) var(--space-6) var(--space-16);
    outline: none;
  }
  .note {
    margin-bottom: var(--space-4);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .skip {
    position: absolute;
    left: -999px;
  }
  .skip:focus {
    top: var(--space-2);
    left: var(--space-2);
    z-index: calc(var(--z-topbar) + 1);
    padding: var(--space-2) var(--space-3);
    background: var(--surface);
  }
  @media (max-width: 640px) {
    .bar {
      flex-wrap: wrap;
      padding-inline: var(--space-4);
    }
    .bar .areas {
      order: 1;
      width: 100%;
    }
    .instance {
      display: none;
    }
    main {
      padding: var(--space-6) var(--space-4) var(--space-12);
    }
  }
</style>
