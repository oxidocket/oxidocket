<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // What a ticket screen shows while the project's tickets are off, also at a
  // direct link to an issue or a board.
  import Button from '../../components/Button.svelte';
  import EmptyState from '../../components/EmptyState.svelte';

  /** @type {{ projectKey: string, name?: string, isAdmin?: boolean, level?: 1|2, onclose?: () => void }} */
  let { projectKey, name = projectKey, isAdmin = false, level = 1, onclose } = $props();
</script>

<EmptyState {level} icon="ticket" title="Tickets are off in {name}">
  Its issues and boards are hidden, not deleted.
  {isAdmin ? 'Turn tickets on in the project settings to bring them back.' : 'A project admin can turn them back on.'}
  {#snippet actions()}
    {#if isAdmin}<Button variant="primary" icon="settings" href="/projects/{encodeURIComponent(projectKey)}/settings#areas">Open settings</Button>{/if}
    {#if onclose}<Button onclick={onclose}>Close</Button>{:else}<Button href="/projects">See your projects</Button>{/if}
  {/snippet}
</EmptyState>
