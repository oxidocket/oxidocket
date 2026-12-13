<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Status lozenge. `category` maps the three workflow status categories onto
  // tones so every team renders statuses the same way.
  const CATEGORY_TONE = { todo: 'neutral', in_progress: 'info', done: 'accent' };

  /** @type {{ tone?: 'neutral'|'accent'|'info'|'warn'|'danger', category?: 'todo'|'in_progress'|'done',
   *           dot?: boolean, dotColor?: string|null, children: import('svelte').Snippet }} */
  let { tone, category, dot = true, dotColor = null, children } = $props();
  // A status colour from the API: only plain hex values are used.
  const dc = $derived(/^#[0-9a-f]{6}$/i.test(dotColor ?? '') ? dotColor : null);
  const t = $derived(tone ?? CATEGORY_TONE[category] ?? 'neutral');
</script>

<span class="lozenge {t}" class:with-dot={dot} style:--dot={dc}>{@render children()}</span>

<style>
  .lozenge {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    height: 22px;
    padding: 0 var(--space-2);
    border-radius: var(--radius-xs);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    letter-spacing: 0.01em;
    line-height: 1;
    white-space: nowrap;
  }
  .with-dot::before {
    content: '';
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--dot, currentColor);
  }
  .neutral {
    background: var(--neutral-soft);
    color: var(--neutral-soft-text);
  }
  .accent {
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .info {
    background: var(--info-soft);
    color: var(--info);
  }
  .warn {
    background: var(--warn-soft);
    color: var(--warn);
  }
  .danger {
    background: var(--danger-soft);
    color: var(--danger);
  }
</style>
