<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A provider's test result: a short cause in plain words, with the
  // technical error chain behind "Details".
  import Icon from '../../../components/Icon.svelte';
  import { formatDateTime, relativeTime } from '../../../lib/format.js';

  /**
   * `last`: phrase it as the last result ("Last test failed 2 h ago: …").
   * `onretest`: offer "Test now" next to it.
   * @type {{ test: { ok: boolean, message: string, detail?: string, at?: string }, last?: boolean, onretest?: (() => void) | null }}
   */
  let { test, last = false, onretest = null } = $props();
</script>

<div class="test" class:ok={test.ok} role="status">
  <Icon name={test.ok ? 'check-circle' : 'alert'} size={15} />
  <div>
    <span>
      {#if last && test.at}
        {test.ok ? 'Last test passed' : 'Last test failed'} <span title={formatDateTime(test.at)}>{relativeTime(test.at)}</span>: {test.message}
      {:else}
        {test.ok ? 'Test passed' : 'Test failed'}: {test.message}
        {#if test.at}<span class="muted" title={formatDateTime(test.at)}>({relativeTime(test.at)})</span>{/if}
      {/if}
      {#if onretest}<span class="muted" aria-hidden="true">·</span> <button type="button" class="retest" onclick={onretest}>Test now</button>{/if}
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
  .retest {
    margin: 0;
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent-soft-text);
    font: inherit;
    text-decoration: underline;
    text-underline-offset: 2px;
    cursor: pointer;
  }
  .retest:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 2px;
    border-radius: var(--radius-xs);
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
