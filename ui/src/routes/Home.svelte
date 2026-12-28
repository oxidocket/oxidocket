<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Button from '../components/Button.svelte';
  import Icon from '../components/Icon.svelte';
  import Kbd from '../components/Kbd.svelte';
  import Skeleton from '../components/Skeleton.svelte';
  import ProjectSwatch from '../components/ProjectSwatch.svelte';
  import { api } from '../lib/api.js';
  import { relativeTime } from '../lib/format.js';
  import { session, savePrefs } from '../state/session.svelte.js';
  import { projects } from '../state/projects.svelte.js';
  import { ui } from '../state/ui.svelte.js';
  import { baseCommands } from '../state/commands.js';
  import { openCreateIssue } from '../state/issueUi.svelte.js';
  import { setupSteps } from '../lib/home.js';
  import { DEFAULT_NAME, instance } from '../state/instance.svelte.js';
  import MyWork from '../home/MyWork.svelte';
  import StarredFilters from '../home/StarredFilters.svelte';
  import { canCreateIssues } from '../lib/projects.js';
  import RecentlyViewed from '../home/RecentlyViewed.svelte';

  const hour = new Date().getHours();
  const greeting = hour < 5 ? 'Working late' : hour < 12 ? 'Good morning' : hour < 18 ? 'Good afternoon' : 'Good evening';
  const firstName = $derived((session.user?.display_name || session.user?.username || '').split(' ')[0]);

  let tokenCount = $state(null);
  $effect(() => {
    api
      .get('/me/tokens')
      .then((t) => (tokenCount = Array.isArray(t) ? t.length : (t?.items?.length ?? 0)))
      .catch(() => (tokenCount = null));
  });

  // Instance admins: what we know about the instance's own first steps.
  let adminFacts = $state({ userCount: null, providerCount: null });
  $effect(() => {
    if (!session.user?.is_admin) return;
    const count = (d) => (Array.isArray(d) ? d.length : (d?.items?.length ?? 0));
    api.get('/users?limit=2').then((d) => (adminFacts.userCount = count(d)), () => {});
    api.get('/admin/auth-providers').then((d) => (adminFacts.providerCount = count(d)), () => {});
  });
  const admin = $derived(
    session.user?.is_admin ? { ...adminFacts, branded: instance.name !== DEFAULT_NAME || !!instance.logo_url } : null,
  );

  const run = (id) => baseCommands().find((c) => c.id === id)?.run();

  // What each step's button does.
  const ACTIONS = {
    invite: { action: 'Manage users', href: '/admin/users' },
    signin: { action: 'Set up sign-on', href: '/admin/auth' },
    branding: { action: 'Edit branding', href: '/admin/settings' },
    project: { action: 'Create project', run: () => run('new-project') },
    shortcuts: { action: 'Show shortcuts', run: () => ((ui.helpOpen = true), savePrefs({ seen_shortcuts: true })) },
    theme: { action: 'Choose theme', href: '/settings/appearance' },
    token: { action: 'Create token', href: '/settings/tokens?new=1' },
  };
  const active = $derived(projects.items.filter((p) => !p.is_archived));
  const steps = $derived(
    setupSteps({ hasProjects: active.length > 0, prefs: session.prefs, tokenCount, defaultTheme: instance.default_theme, admin }).map((s) => ({ ...s, ...ACTIONS[s.id] })),
  );
  // Can you create issues anywhere (member or admin of an active project with tickets)?
  const canCreate = $derived(projects.items.some(canCreateIssues));
  const doneCount = $derived(steps.filter((s) => s.done).length);
  // Shown once projects are known (the steps depend on them), until done or hidden.
  const showSetup = $derived(projects.status === 'ready' && !session.prefs.onboarding_dismissed && doneCount < steps.length);
  const recent = $derived([...projects.items].filter((p) => !p.is_archived).sort((a, b) => (b.updated_at ?? '').localeCompare(a.updated_at ?? '')).slice(0, 6));
</script>

<div class="page">
  <header class="hello">
    <h1>{greeting}{firstName ? `, ${firstName}` : ''}</h1>
    <p>{new Date().toLocaleDateString(undefined, { weekday: 'long', month: 'long', day: 'numeric' })}</p>
  </header>

  {#if active.length}
    <div class="work">
      <MyWork {canCreate} oncreate={() => openCreateIssue()} />
      <div class="side">
        <StarredFilters />
        <RecentlyViewed />
      </div>
    </div>
  {/if}

  {#if showSetup}
    <section class="setup panel" aria-labelledby="setup-title">
      <div class="setup-head">
        <div>
          <h2 id="setup-title">Get set up</h2>
          <p>{doneCount} of {steps.length} done</p>
        </div>
        <div class="meter" role="progressbar" aria-label="Setup progress" aria-valuemin="0" aria-valuemax={steps.length} aria-valuenow={doneCount}>
          {#each steps as _, i}<span class:on={i < doneCount}></span>{/each}
        </div>
        <Button variant="ghost" size="sm" onclick={() => savePrefs({ onboarding_dismissed: true })}>Hide</Button>
      </div>
      <ol class="steps">
        {#each steps as s (s.id)}
          <li class:done={s.done}>
            <span class="check" aria-hidden="true">{#if s.done}<Icon name="check" size={14} />{/if}</span>
            <div class="step-text">
              <h3>{s.title}{#if s.done}<span class="visually-hidden"> (done)</span>{/if}</h3>
              <p>{s.body}</p>
            </div>
            {#if !s.done}
              {#if s.href}<Button size="sm" href={s.href}>{s.action}</Button>{:else}<Button size="sm" onclick={s.run}>{s.action}</Button>{/if}
            {/if}
          </li>
        {/each}
      </ol>
    </section>
  {/if}

  <!-- With no projects the setup checklist already offers "Create project"; one call to action is enough. -->
  {#if projects.status !== 'ready' || recent.length || !showSetup}
  <section class="recent" aria-labelledby="recent-title">
    <div class="section-head">
      <h2 id="recent-title">Recently updated projects</h2>
      {#if projects.items.length}<a href="/projects">All projects</a>{/if}
    </div>
    {#if projects.status !== 'ready'}
      <div class="grid">
        {#each { length: 3 } as _}<div class="tile panel"><Skeleton width="32px" height="32px" radius="9px" /><Skeleton width="60%" height="14px" /><Skeleton lines={2} /></div>{/each}
      </div>
    {:else if recent.length}
      <ul class="grid" role="list">
        {#each recent as p (p.id)}
          <li>
            <a class="tile panel" href="/projects/{encodeURIComponent(p.key)}">
              <div class="tile-top">
                <ProjectSwatch project={p} size={32} />
                <span class="mono key">{p.key}</span>
              </div>
              <h3>{p.name}</h3>
              {#if p.description}<p class="desc">{p.description}</p>{/if}
              <span class="when">Updated {relativeTime(p.updated_at)}</span>
            </a>
          </li>
        {/each}
      </ul>
    {:else}
      <div class="first panel">
        <div>
          <h3>No projects yet</h3>
          <p>Create one to start tracking work. You can import from another tracker later.</p>
        </div>
        <Button variant="primary" icon="plus" onclick={() => run('new-project')}>Create project</Button>
      </div>
    {/if}
  </section>
  {/if}

  <section class="tips" aria-label="Tips">
    <button class="tip panel" type="button" onclick={() => (ui.paletteOpen = true)}>
      <Icon name="command" size={20} />
      <span><strong>Jump anywhere</strong> Search issues, pages, settings and every API endpoint.</span>
      <Kbd keys="mod+k" />
    </button>
    <a class="tip panel" href="/explorer">
      <Icon name="api" size={20} />
      <span><strong>Everything is API</strong> Browse and call each endpoint with your session.</span>
      <Kbd keys="g a" />
    </a>
  </section>
</div>

<style>
  .hello {
    margin-bottom: var(--space-8);
  }
  .hello h1 {
    font-size: var(--text-3xl);
    letter-spacing: -0.03em;
  }
  .hello p {
    color: var(--text-muted);
    margin-top: var(--space-1);
  }
  .work {
    display: grid;
    grid-template-columns: minmax(0, 1.6fr) minmax(0, 1fr);
    gap: var(--space-6);
    align-items: start;
    margin-bottom: var(--space-10);
  }
  .side {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-6);
  }
  .work :global(h2) {
    font-size: var(--text-xl);
  }
  @media (max-width: 960px) {
    .work {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  .setup {
    padding: var(--space-5) var(--space-6) var(--space-3);
    margin-bottom: var(--space-10);
  }
  .setup-head {
    display: flex;
    align-items: center;
    gap: var(--space-5);
    margin-bottom: var(--space-3);
  }
  .setup-head > div:first-child {
    flex: 1;
  }
  .setup-head p {
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .meter {
    display: flex;
    gap: 4px;
  }
  .meter span {
    width: 28px;
    height: 6px;
    border-radius: 3px;
    background: var(--surface-3);
    transition: background-color var(--dur-3) var(--ease-out);
  }
  .meter span.on {
    background: var(--accent);
  }
  .steps {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .steps li {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-4) 0;
    border-top: 1px solid var(--border);
  }
  .check {
    display: grid;
    place-items: center;
    flex: none;
    width: 22px;
    height: 22px;
    border-radius: 50%;
    border: 1.5px dashed var(--control-border);
  }
  .done .check {
    border: 0;
    background: var(--accent-solid);
    color: var(--on-accent);
  }
  .step-text {
    flex: 1;
    min-width: 0;
  }
  .step-text h3 {
    font-family: var(--font-sans);
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
  }
  .done h3 {
    color: var(--text-muted);
    text-decoration: line-through;
    text-decoration-color: var(--text-faint);
  }
  .step-text p {
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .done .step-text p {
    display: none;
  }
  .section-head {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    margin-bottom: var(--space-4);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(240px, 1fr));
    gap: var(--space-3);
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .tile {
    display: grid;
    align-content: start;
    gap: var(--space-2);
    height: 100%;
    padding: var(--space-4);
    color: var(--text);
    text-decoration: none;
    transition:
      border-color var(--dur-2) var(--ease-out),
      transform var(--dur-2) var(--ease-out);
  }
  a.tile:hover {
    border-color: var(--control-border);
    color: var(--text);
  }
  a.tile:active {
    transform: scale(0.99);
  }
  .tile-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: var(--space-1);
  }
  .key {
    color: var(--text-muted);
    font-size: var(--text-xs);
  }
  .tile h3 {
    font-size: var(--text-lg);
  }
  .desc {
    color: var(--text-muted);
    font-size: var(--text-sm);
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .when {
    font-size: var(--text-xs);
    color: var(--text-muted);
    margin-top: var(--space-1);
  }
  .first {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-6);
    padding: var(--space-6);
    flex-wrap: wrap;
  }
  .first p {
    color: var(--text-muted);
    margin-top: var(--space-1);
  }
  .tips {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(300px, 1fr));
    gap: var(--space-3);
    margin-top: var(--space-10);
  }
  .tip {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    padding: var(--space-4) var(--space-5);
    text-align: left;
    color: var(--text-muted);
    text-decoration: none;
    font: inherit;
    cursor: pointer;
  }
  .tip :global(.icon) {
    color: var(--accent);
  }
  .tip:hover {
    border-color: var(--control-border);
    color: var(--text-muted);
  }
  .tip span {
    flex: 1;
  }
  .tip strong {
    display: block;
    color: var(--text);
    font-weight: var(--weight-semibold);
  }
  @media (max-width: 720px) {
    .setup {
      padding: var(--space-4);
    }
    .setup-head {
      flex-wrap: wrap;
    }
    .steps li {
      flex-wrap: wrap;
    }
  }
</style>
