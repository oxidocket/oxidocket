<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Shows what is public at an address to someone who cannot see more there: a
  // visitor, or someone signed on who has no access. If there is nothing, it
  // shows nothing and says so (`onclosed`).
  import { untrack } from 'svelte';
  import Button from '../components/Button.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import { errorText } from '../state/issues.svelte.js';
  import PublicScreen from './PublicScreen.svelte';
  import { publicView } from './view.js';

  /** `inside`: within the app, for someone who is signed on. `opened`: there is something.
   * @type {{ at: { name: string, params: any, path: string }, inside?: boolean, opened?: boolean, onclosed?: () => void }} */
  let { at, inside = false, opened = $bindable(false), onclosed } = $props();

  /** @type {any} */ let view = $state.raw(null);
  let error = $state('');
  let tries = $state(0);
  const path = $derived(at.path);
  $effect(() => {
    void [path, tries];
    let left = false;
    publicView(untrack(() => at)).then(
      (found) => {
        if (left) return;
        error = '';
        view = found;
        opened = !!found;
        if (!found) onclosed?.();
      },
      (e) => {
        if (left) return;
        view = null;
        opened = false;
        error = e?.status === 429 ? 'Many people are reading here at the moment. Try again shortly.' : errorText(e);
      },
    );
    return () => (left = true);
  });
</script>

{#if view}
  <PublicScreen {view} {inside} />
{:else if error && !inside}
  <main id="main" class="problem">
    <EmptyState level={1} icon="alert" title="This did not load">
      {error}
      {#snippet actions()}<Button icon="refresh" onclick={() => tries++}>Try again</Button>{/snippet}
    </EmptyState>
  </main>
{/if}

<style>
  .problem {
    display: grid;
    place-items: center;
    min-height: 100dvh;
  }
</style>
