<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import Button from '../components/Button.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import { nav } from '../state/nav.svelte.js';
  import { ui } from '../state/ui.svelte.js';
</script>

<div class="page">
  <div class="panel">
    <EmptyState level={1} icon="ticket" title="Nothing on the docket at this address">
      <span class="mono">{nav.path}</span> isn't a page here. Check the link, or search for what you need.
      {#snippet actions()}
        <Button variant="primary" icon="search" onclick={() => (ui.paletteOpen = true)}>Search</Button>
        <Button href="/">Go home</Button>
      {/snippet}
    </EmptyState>
  </div>
</div>
