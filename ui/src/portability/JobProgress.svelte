<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A background job's progress: a bar (indeterminate while queued or at
  // 0%), and where it is in words, announced politely.
  import { jobView } from '../lib/portability/jobs.js';

  /** @type {{ job: any, label: string }} */
  let { job, label } = $props();
  const view = $derived(jobView(job));
</script>

<div class="progress {view.state}">
  <div
    class="bar"
    role="progressbar"
    aria-label={label}
    aria-valuemin="0"
    aria-valuemax="100"
    aria-valuenow={view.percent ?? undefined}
    aria-valuetext={view.text}
    class:indeterminate={view.percent == null || (view.state === 'running' && view.percent === 0)}
  >
    <span style:width="{view.percent ?? 0}%"></span>
  </div>
  <p class="text" aria-live="polite">{view.text}</p>
</div>

<style>
  .progress {
    display: grid;
    gap: var(--space-1-5);
  }
  .bar {
    position: relative;
    height: 6px;
    overflow: hidden;
    border-radius: var(--radius-full);
    background: var(--surface-3);
  }
  .bar span {
    display: block;
    height: 100%;
    border-radius: inherit;
    background: var(--accent);
    transition: width var(--dur-3) var(--ease-out);
  }
  .bar.indeterminate span {
    position: absolute;
    width: 30% !important;
    animation: slide 1.2s var(--ease-in-out) infinite;
  }
  .failed .bar span {
    background: var(--danger);
  }
  @keyframes slide {
    from {
      left: -30%;
    }
    to {
      left: 100%;
    }
  }
  .text {
    margin: 0;
    color: var(--text-muted);
    font-size: var(--text-sm);
  }
  .failed .text {
    color: var(--danger);
  }
  @media (prefers-reduced-motion: reduce) {
    .bar.indeterminate span {
      animation: none;
      left: 0;
      opacity: 0.5;
    }
    .bar span {
      transition: none;
    }
  }
</style>
