<script>
  // Loads the current route's chunk and keeps the previous screen (with its
  // own params) visible until the next one is ready. A slim progress bar
  // appears only for slow loads.
  import { nav } from '../state/nav.svelte.js';
  import { toast } from '../state/toasts.svelte.js';

  /** @type {{ C: any, name: string, params: any, query: any } | null} */
  let view = $state.raw(null);
  let loading = $state(false);
  let token = 0;

  $effect(() => {
    const { route, params, query } = nav;
    if (!route) return;
    const mine = ++token;
    const slow = setTimeout(() => mine === token && (loading = true), 120);
    route
      .load()
      .then((m) => {
        if (mine === token) view = { C: m.default, name: route.name, params, query };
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
