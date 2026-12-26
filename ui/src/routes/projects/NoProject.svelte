<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // What a project's screens show when there is no such project for you.
  import Button from '../../components/Button.svelte';
  import EmptyState from '../../components/EmptyState.svelte';
  import { MISSING_PROJECT } from '../../lib/projects.js';

  /** `had`: it was here a moment ago. @type {{ projectKey: string, had?: boolean, onretry: () => void }} */
  let { projectKey, had = false, onretry } = $props();
</script>

{#if had}
  <EmptyState level={1} icon="lock" title="You no longer have access to this project">
    You were removed from {projectKey}, or it became private. Ask a project admin if you still need it.
    {#snippet actions()}<Button icon="refresh" onclick={onretry}>Check again</Button><Button href="/projects">See your projects</Button>{/snippet}
  </EmptyState>
{:else}
  <EmptyState level={1} icon="search" title="No project called {projectKey}">
    {MISSING_PROJECT}
    {#snippet actions()}<Button href="/projects">See all projects</Button>{/snippet}
  </EmptyState>
{/if}
