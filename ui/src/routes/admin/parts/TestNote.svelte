<script>
  // A provider's test result: a short cause in plain words, with the
  // technical error chain behind "Details".
  import Icon from '../../../components/Icon.svelte';
  import { formatDateTime, relativeTime } from '../../../lib/format.js';

  /** @type {{ test: { ok: boolean, message: string, detail?: string, at?: string } }} */
  let { test } = $props();
</script>

<div class="test" class:ok={test.ok} role="status">
  <Icon name={test.ok ? 'check-circle' : 'alert'} size={15} />
  <div>
    <span>
      {test.ok ? 'Test passed' : 'Test failed'}: {test.message}
      {#if test.at}<span class="muted" title={formatDateTime(test.at)}>({relativeTime(test.at)})</span>{/if}
    </span>
    {#if test.detail && test.detail !== test.message}
      <details>
        <summary>Details</summary>
        <pre>{test.detail}</pre>
      </details>
    {/if}
  </div>
</div>

<style>
  .test {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    font-size: var(--text-sm);
    color: var(--danger);
  }
  .test.ok {
    color: var(--accent-soft-text);
  }
  .test > :global(.icon) {
    flex: none;
    margin-top: 2px;
  }
  .test > div {
    min-width: 0;
  }
  summary {
    width: fit-content;
    margin-top: var(--space-1);
    color: var(--text-muted);
    cursor: pointer;
  }
  pre {
    margin: var(--space-1-5) 0 0;
    padding: var(--space-2) var(--space-2-5);
    border-radius: var(--radius-sm);
    background: var(--surface-2);
    color: var(--text);
    font-size: var(--text-xs);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
</style>
