<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Your files that no text uses, over all projects and spaces.
  import { projects, loadProjects } from '../../state/projects.svelte.js';
  import { loadSpaces, spaces, spaceTitle } from '../../state/spaces.svelte.js';
  import UnusedFiles from '../../uploads/UnusedFiles.svelte';

  $effect(() => {
    loadProjects();
    loadSpaces();
  });
  const places = $derived([...projects.items.map(({ id, name }) => ({ id, name })), ...spaces.items.map((s) => ({ id: s.id, name: spaceTitle(s) }))]);
  let counts = $state({});
  const isDone = $derived(projects.status === 'ready' && spaces.status !== 'loading' && places.every(({ id }) => id in counts));
  const isEmpty = $derived(isDone && places.every(({ id }) => counts[id] === 0));
</script>

<section class="panel card" aria-labelledby="files-title">
  <h2 id="files-title">Unused files</h2>
  <p class="lede">Files you uploaded that no text uses, for example because you did not save it. Only you can open them. They are deleted 30 days after their last use, and until then they count toward the space of their project.</p>
  {#each places as { id, name } (id)}
    <UnusedFiles project={id} own title={name} onloaded={(n) => (counts[id] = n)} />
  {/each}
  <p role="status">{isEmpty ? 'You have no unused files.' : isDone ? '' : 'Looking for your files…'}</p>
</section>

<style>
  p[role='status'] {
    margin: 0;
    color: var(--text-muted);
  }
</style>
