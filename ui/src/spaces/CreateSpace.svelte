<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Create your own personal project: a name, and who can read it.
  import Button from '../components/Button.svelte';
  import Choices from '../components/Choices.svelte';
  import Dialog from '../components/Dialog.svelte';
  import DocsLink from '../components/DocsLink.svelte';
  import PausedNote from '../components/PausedNote.svelte';
  import { api, ApiError } from '../lib/api.js';
  import { focusFirstInvalid } from '../lib/forms.js';
  import { pagesHref } from '../lib/pages/paths.js';
  import { writesPaused } from '../state/instance.svelte.js';
  import { failToast } from '../state/issues.svelte.js';
  import { navigate } from '../state/nav.svelte.js';
  import { session } from '../state/session.svelte.js';
  import { adoptSpace, loadSpaces, mySpace } from '../state/spaces.svelte.js';
  import NameField from './NameField.svelte';
  import { HONEST, SPACE_VISIBILITY, suggestions } from './words.js';

  /** @type {{ open?: boolean }} */
  let { open = $bindable(false) } = $props();

  const username = session.user?.username ?? '';
  let name = $state(username);
  /** The username is not available: we suggest another name. */
  let another = $state(false);
  let visibility = $state('private');
  let errors = $state(/** @type {string[]} */ ([]));
  let busy = $state(false);

  $effect(() => {
    if (!open) return;
    let gone = false;
    (async () => {
      for (const s of suggestions(username)) {
        const free = await api.get(`/me/space/name?name=${encodeURIComponent(s)}`).then((r) => r?.available, (e) => (e?.status === 422 ? false : null));
        // Unknown, or one is typing already: leave it.
        if (gone || free === null || name !== username) return;
        if (free) return void ((another = s !== username), (name = s));
      }
    })();
    return () => (gone = true);
  });

  async function create(e) {
    e.preventDefault();
    const form = e.currentTarget;
    busy = true;
    errors = [];
    try {
      const space = await api.post('/me/space', { name: name.trim(), visibility });
      open = false;
      adoptSpace(space);
      navigate(pagesHref({ space: space.name }));
    } catch (err) {
      if (err instanceof ApiError && err.status === 422) {
        errors = err.fieldErrors.name ?? [err.message];
        focusFirstInvalid(form);
      } else {
        failToast('Your personal project wasn’t created', err);
        // Made in another tab, perhaps.
        if (err?.status === 409) await loadSpaces({ force: true });
        if (mySpace()) open = false;
      }
    } finally {
      busy = false;
    }
  }
</script>

<Dialog bind:open title="Create your personal project" description="For notes, drafts and plans that are yours. Write pages as you do in any project, keep them to yourself, or share them.">
  <form id="create-space" onsubmit={create} novalidate>
    <fieldset disabled={writesPaused()}>
      <div>
        <NameField bind:value={name} {errors} />
        {#if another}<p class="note">Your username is not available as its name, so this is a suggestion.</p>{/if}
      </div>
      <div>
        <p class="legend" id="create-vis">Who can read it</p>
        <Choices name="space-visibility" items={SPACE_VISIBILITY} value={visibility} onchange={(v) => (visibility = v)} labelledby="create-vis" />
        <p class="note">You can change this and share it with people later.</p>
      </div>
      <p class="note">{HONEST[0]} <DocsLink path="personal-projects.md">What administrators can do</DocsLink></p>
    </fieldset>
  </form>
  {#snippet footer()}
    <PausedNote />
    <Button variant="ghost" onclick={() => (open = false)}>Cancel</Button>
    <Button variant="primary" type="submit" form="create-space" loading={busy} disabled={!name.trim() || writesPaused()}>Create my personal project</Button>
  {/snippet}
</Dialog>

<style>
  fieldset {
    display: grid;
    gap: var(--space-5);
    min-width: 0;
    margin: 0;
    padding: 0;
    border: 0;
  }
  .note {
    margin: var(--space-2) 0 0;
    max-width: 62ch;
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  fieldset > .note {
    margin: 0;
  }
  .legend {
    margin: 0 0 var(--space-1-5);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
</style>
