<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  /** A compact count or tag, e.g. sidebar counts or token scopes. */
  /** @type {{ tone?: 'neutral'|'accent', mono?: boolean, children: import('svelte').Snippet }} */
  let { tone = 'neutral', mono = false, children } = $props();
</script>

<span class="badge {tone}" class:mono>{@render children()}</span>

<style>
  .badge {
    display: inline-flex;
    align-items: center;
    min-width: 20px;
    height: 20px;
    padding: 0 var(--space-1-5);
    justify-content: center;
    border-radius: var(--radius-full);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    font-variant-numeric: tabular-nums;
    line-height: 1;
  }
  .neutral {
    background: var(--neutral-soft);
    color: var(--neutral-soft-text);
  }
  .accent {
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .mono {
    font-family: var(--font-mono);
    font-weight: var(--weight-medium);
    border-radius: var(--radius-xs);
  }
</style>
