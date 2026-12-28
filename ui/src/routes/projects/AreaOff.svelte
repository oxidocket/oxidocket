<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // What the screens of tickets or pages show while a project has them
  // switched off, also at a direct link.
  import Button from '../../components/Button.svelte';
  import EmptyState from '../../components/EmptyState.svelte';

  const AREAS = {
    tickets: { icon: 'ticket', title: 'Issues', word: 'issues', what: 'They are hidden with their boards, not deleted.' },
    pages: { icon: 'page', title: 'Pages', word: 'pages', what: 'They are hidden, not deleted.' },
  };

  /** @type {{ area: 'tickets'|'pages', projectKey: string, name?: string, isAdmin?: boolean, level?: 1|2, onclose?: () => void }} */
  let { area, projectKey, name = projectKey, isAdmin = false, level = 1, onclose } = $props();
  const text = $derived(AREAS[area]);
</script>

<EmptyState {level} icon={text.icon} title="{text.title} are off in {name}">
  {text.what}
  {isAdmin ? `Turn ${text.word} on in the project settings to bring them back.` : 'A project admin can turn them back on.'}
  {#snippet actions()}
    {#if isAdmin}<Button variant="primary" icon="settings" href="/projects/{encodeURIComponent(projectKey)}/settings#areas">Open settings</Button>{/if}
    {#if onclose}<Button onclick={onclose}>Close</Button>{:else}<Button href="/projects">See your projects</Button>{/if}
  {/snippet}
</EmptyState>
