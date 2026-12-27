<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Loads the current route's chunk and keeps the previous screen (with its
  // own params) visible until the next one is ready. A slim progress bar
  // appears only for slow loads.
  import { tick } from 'svelte';
  import { nav } from '../state/nav.svelte.js';
  import { toast } from '../state/toasts.svelte.js';
  import { arriveAtHeading } from '../lib/a11y.js';

  /** @type {{ C: any, name: string, params: any, query: any } | null} */
  let view = $state.raw(null);
  let loading = $state(false);
  let token = 0;

  // Client-side navigation is silent to assistive tech unless we act: move
  // focus to the new page's h1, unless the screen has put it in a field of its
  // own, and announce its title. Query-only changes (filters, ?new=1) keep
  // focus where it is.
  let announcement = $state('');
  let lastPath = null;
  /** `had`: what had the focus before the new screen. */
  async function arrive(path, isPublic, had) {
    const same = path === lastPath || nav.corrected;
    lastPath = path;
    if (same) return;
    await tick();
    const main = document.getElementById('main');
    const has = document.activeElement;
    const isTaken = has !== had && has !== main && !!main?.contains(has);
    if (!isPublic && !isTaken && !document.querySelector('dialog[open]')) arriveAtHeading(main);
    // Let App update document.title first, then announce it.
    setTimeout(() => (announcement = document.title), 50);
  }

  $effect(() => {
    const { route, params, query } = nav;
    if (!route) return;
    const mine = ++token;
    const slow = setTimeout(() => mine === token && (loading = true), 120);
    route
      .load()
      .then((m) => {
        if (mine !== token) return;
        const had = document.activeElement;
        view = { C: m.default, name: route.name, params, query };
        arrive(nav.path, !!route.public, had);
      })
      .catch(() => {
        if (mine === token) toast.error('This screen failed to load. Reload the page to get the latest version.');
      })
      .finally(() => {
        clearTimeout(slow);
        if (mine === token) loading = false;
      });
  });
</script>

{#if loading}<div class="progress" role="progressbar" aria-label="Loading"></div>{/if}
<div class="visually-hidden" aria-live="polite" aria-atomic="true">{announcement}</div>
{#if view}
  {#key view.name}
    <view.C params={view.params} query={view.query} />
  {/key}
{/if}

<style>
  .progress {
    position: fixed;
    top: 0;
    left: 0;
    right: 0;
    z-index: calc(var(--z-topbar) + 1);
    height: 2px;
    background: linear-gradient(90deg, transparent, var(--accent), transparent) 0 0 / 40% 100% no-repeat;
    animation: sweep 1s var(--ease-in-out) infinite;
  }
  @keyframes sweep {
    from {
      background-position: -40% 0;
    }
    to {
      background-position: 140% 0;
    }
  }
</style>
