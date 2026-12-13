<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import { flip } from 'svelte/animate';
  import { fly } from 'svelte/transition';
  import Icon from './Icon.svelte';
  import { toasts, dismiss } from '../state/toasts.svelte.js';

  const ICON = { success: 'check-circle', error: 'alert', info: 'info' };
  const reduced = typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;

  // Each toast auto-dismisses; hovering or focusing the stack pauses all timers.
  let paused = $state(false);
  /** @type {Map<number, { left: number, started: number, handle: any }>} */
  const timers = new Map();

  function start(id, tm) {
    tm.started = Date.now();
    tm.handle = setTimeout(() => dismiss(id), Math.max(tm.left, 800));
  }

  // New toasts start their own countdown; existing countdowns are untouched.
  $effect(() => {
    for (const t of toasts.items) {
      const known = timers.get(t.id);
      if (known) {
        // Shown again (a duplicate): give it its full time from now.
        if (known.renew !== t.renew) {
          known.renew = t.renew;
          clearTimeout(known.handle);
          known.left = t.duration;
          if (!paused) start(t.id, known);
        }
        continue;
      }
      const tm = { left: t.duration, started: 0, handle: 0, renew: t.renew };
      timers.set(t.id, tm);
      if (!paused) start(t.id, tm);
    }
    for (const [id, tm] of timers) {
      if (toasts.items.some((t) => t.id === id)) continue;
      clearTimeout(tm.handle);
      timers.delete(id);
    }
  });

  function setPaused(value) {
    if (value === paused) return;
    paused = value;
    for (const [id, tm] of timers) {
      if (value) {
        clearTimeout(tm.handle);
        tm.left -= Date.now() - tm.started;
      } else start(id, tm);
    }
  }
</script>

<section
  class="toaster"
  aria-label="Notifications"
  onpointerenter={() => setPaused(true)}
  onpointerleave={() => setPaused(false)}
  onfocusin={() => setPaused(true)}
  onfocusout={() => setPaused(false)}
>
  <div role="status" aria-live="polite" class="stack">
    {#each toasts.items as t (t.id)}
      <div class="toast {t.tone}" animate:flip={{ duration: reduced ? 0 : 200 }} transition:fly={{ y: 16, duration: reduced ? 0 : 220 }}>
        <Icon name={ICON[t.tone]} size={18} class="lead" />
        <p>{t.message}</p>
        {#if t.action}
          <button
            class="action"
            type="button"
            onclick={() => {
              t.action.run();
              dismiss(t.id);
            }}>{t.action.label}</button
          >
        {/if}
        <button class="close" type="button" aria-label="Dismiss notification" onclick={() => dismiss(t.id)}>
          <Icon name="x" size={14} />
        </button>
      </div>
    {/each}
  </div>
</section>

<style>
  .toaster {
    position: fixed;
    right: var(--space-5);
    bottom: var(--space-5);
    z-index: var(--z-toast);
    pointer-events: none;
  }
  .stack {
    display: grid;
    gap: var(--space-2);
    justify-items: end;
  }
  .toast {
    pointer-events: auto;
    display: flex;
    align-items: center;
    gap: var(--space-3);
    min-width: 280px;
    max-width: min(420px, calc(100vw - 32px));
    padding: var(--space-2-5) var(--space-2) var(--space-2-5) var(--space-4);
    background: var(--overlay);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-3), var(--hairline-highlight);
  }
  .toast :global(.lead) {
    color: var(--accent);
  }
  .error :global(.lead) {
    color: var(--danger);
  }
  .info :global(.lead) {
    color: var(--info);
  }
  p {
    flex: 1;
    font-weight: var(--weight-medium);
  }
  .action {
    border: 0;
    background: none;
    color: var(--accent);
    font-weight: var(--weight-semibold);
    cursor: pointer;
    padding: var(--space-1) var(--space-2);
    border-radius: var(--radius-xs);
  }
  .action:hover {
    background: var(--surface-2);
  }
  .close {
    display: grid;
    place-items: center;
    width: 24px;
    height: 24px;
    border: 0;
    border-radius: var(--radius-xs);
    background: none;
    color: var(--text-muted);
    cursor: pointer;
  }
  .close:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  @media (max-width: 560px) {
    .toaster {
      left: var(--space-4);
      right: var(--space-4);
      bottom: var(--space-4);
    }
    .toast {
      min-width: 0;
      width: 100%;
    }
  }
</style>
