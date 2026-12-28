<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The admin console: /admin/:section?/:id?. Administrators only; everyone
  // else gets a friendly 403 (the API refuses them too).
  import './admin.css';
  import Icon from '../../components/Icon.svelte';
  import Button from '../../components/Button.svelte';
  import EmptyState from '../../components/EmptyState.svelte';
  import NotFound from '../NotFound.svelte';
  import Overview from './Overview.svelte';
  import Settings from './Settings.svelte';
  import Users from './Users.svelte';
  import Audit from './Audit.svelte';
  import Jobs from './Jobs.svelte';
  import Sessions from './Sessions.svelte';
  import Spaces from './Spaces.svelte';
  import AuthProviders from './AuthProviders.svelte';
  import Data from './Data.svelte';
  import { session } from '../../state/session.svelte.js';
  import { instance } from '../../state/instance.svelte.js';
  import { ADMIN_SECTIONS, adminSection } from './sections.js';
  import { adminFeatures } from './lib/adminApi.js';

  /** @type {{ params: { section?: string, id?: string }, query: Record<string,string> }} */
  let { params, query } = $props();

  const SCREENS = { overview: Overview, settings: Settings, users: Users, audit: Audit, jobs: Jobs, sessions: Sessions, spaces: Spaces, auth: AuthProviders, data: Data };

  let features = $state({ authProviders: false, identities: false });
  const isAdmin = $derived(!!session.user?.is_admin);
  $effect(() => {
    if (isAdmin) adminFeatures().then((f) => (features = f));
  });

  const section = $derived(adminSection(params.section));
  const Screen = $derived(section ? SCREENS[section.id] : null);
  // On narrow screens the sections are a sideways strip: keep the current
  // one in view (only the strip scrolls, never the page).
  let strip = $state(null);
  $effect(() => {
    const id = section?.id;
    if (!strip || !id) return;
    const a = strip.querySelector('[aria-current="page"]');
    if (!a || strip.scrollWidth <= strip.clientWidth) return;
    const left = a.offsetLeft - (strip.clientWidth - a.offsetWidth) / 2;
    strip.scrollTo({ left: Math.max(0, left), behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' });
  });
  const nav = $derived(ADMIN_SECTIONS.filter((s) => !s.optional || (s.id === 'auth' && features.authProviders) || s.id === section?.id));
</script>

{#if !isAdmin}
  <div class="page">
    <div class="panel">
      <EmptyState level={1} icon="lock" title="This area is for administrators">
        Administration lets people manage accounts and server settings for everyone, so it's limited to administrators. If you need something changed, ask one of them.
        {#snippet actions()}
          <Button variant="primary" href="/">Go home</Button>
          <Button href="/settings">Your settings</Button>
        {/snippet}
      </EmptyState>
    </div>
  </div>
{:else if !Screen}
  <NotFound />
{:else}
  <div class="page page--wide admin">
    <header class="page-header">
      <div>
        <h1>Administration</h1>
        <p>Settings, people, the audit trail and background work for {instance.name}.</p>
      </div>
    </header>
    <div class="layout">
      <nav aria-label="Administration sections" class="sections" bind:this={strip}>
        <ul role="list">
          {#each nav as s (s.id)}
            <li>
              <a href={s.id === 'overview' ? '/admin' : `/admin/${s.id}`} aria-current={section.id === s.id ? 'page' : undefined}>
                <Icon name={s.icon} size={16} />
                {s.label}
              </a>
            </li>
          {/each}
        </ul>
      </nav>
      <div class="content">
        {#key section.id}<Screen {params} {query} {features} />{/key}
      </div>
    </div>
  </div>
{/if}

<style>
  .admin {
    max-width: 1320px;
  }
  .layout {
    display: grid;
    grid-template-columns: 200px minmax(0, 1fr);
    gap: var(--space-8);
    align-items: start;
  }
  .sections {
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
    white-space: nowrap;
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
  @media (max-width: 1100px) {
    .layout {
      grid-template-columns: minmax(0, 1fr);
      gap: var(--space-5);
    }
    .sections {
      position: static;
      margin: 0 calc(var(--space-2) * -1);
      overflow-x: auto;
      border-bottom: 1px solid var(--border);
    }
    ul {
      display: flex;
      gap: var(--space-1);
      padding: 0 var(--space-2) var(--space-2);
    }
    /* Scrolling flex rows drop their end padding: a spacer keeps the last tab off the edge. */
    ul::after {
      content: '';
      flex: 0 0 var(--space-2);
    }
  }
</style>
