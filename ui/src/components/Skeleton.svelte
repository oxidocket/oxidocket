<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  /** Placeholder while content loads. `lines` renders a paragraph of bars. */
  /** @type {{ width?: string, height?: string, radius?: string, lines?: number, circle?: boolean }} */
  let { width = '100%', height = '12px', radius = 'var(--radius-xs)', lines = 0, circle = false } = $props();
</script>

{#if lines}
  <span class="stack" aria-hidden="true">
    {#each { length: lines } as _, i}
      <span class="sk" style:width={i === lines - 1 ? '62%' : '100%'} style:height style:border-radius={radius}></span>
    {/each}
  </span>
{:else}
  <span class="sk" aria-hidden="true" style:width={circle ? height : width} style:height style:border-radius={circle ? '50%' : radius}></span>
{/if}

<style>
  .stack {
    display: grid;
    gap: var(--space-2);
    width: 100%;
  }
  .sk {
    display: block;
    flex: none;
    background: linear-gradient(90deg, var(--surface-2) 0%, var(--surface-3) 40%, var(--surface-2) 80%) 0 0 / 300% 100%;
    animation: shimmer 1.6s var(--ease-in-out) infinite;
  }
  @keyframes shimmer {
    from {
      background-position: 100% 0;
    }
    to {
      background-position: 0 0;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .sk {
      animation: none;
    }
  }
</style>
