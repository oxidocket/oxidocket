<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A screen for RouteView.svelte.test.js.
  import { onMount } from 'svelte';

  /** @type {{ params: { heading?: string, field?: boolean, button?: boolean } }} */
  let { params } = $props();
  let field = $state();
  onMount(() => field?.focus());
</script>

{#if params.heading}<h1>{params.heading}</h1>{/if}
{#if params.button}<button>Go</button>{/if}
{#if params.field}<textarea bind:this={field}></textarea>{/if}
