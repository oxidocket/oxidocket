<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The instance announcement strip. Used above every page (shell) and as the
  // live preview in the admin settings. The message is Markdown from an
  // administrator; lib/markdown.js sanitizes it before it becomes HTML.
  // Other notices in the same strip pass `children` instead of a message.
  import Icon from './Icon.svelte';
  import IconButton from './IconButton.svelte';
  import { pageMain } from '../lib/a11y.js';
  import { keepSame } from '../lib/trustedTypes.js';

  const ICONS = { info: 'info', warning: 'alert', critical: 'alert' };
  const LABELS = { info: 'Announcement', warning: 'Warning', critical: 'Important' };

  /** @type {{ banner: { message?: string, severity: 'info'|'warning'|'critical' }, ondismiss?: () => void, preview?: boolean,
   *           label?: string, dismissLabel?: string, role?: string, children?: import('svelte').Snippet }} */
  let { banner, ondismiss, preview = false, label, dismissLabel = 'Dismiss announcement', role, children } = $props();
  const severity = $derived(ICONS[banner.severity] ? banner.severity : 'info');
  // Markdown is large and few instances have an announcement: loaded with the
  // first one, which shows once it is there.
  let render = $state.raw(/** @type {typeof import('../lib/banner.js').renderBanner | null} */ (null));
  let failed = $state(false);
  $effect(() => {
    if (children || render) return;
    import('../lib/banner.js').then((m) => (render = m.renderBanner), () => (failed = true));
  });
  const same = keepSame();
  const html = $derived(children || !render ? '' : same(render(banner.message)));
  // The button goes away with the notice: focus moves on to the page.
  function dismiss() {
    ondismiss();
    pageMain()?.focus({ preventScroll: true });
  }
</script>

{#if children || render || failed}
<div class="banner {severity}" class:preview role={preview ? undefined : (role ?? (severity === 'info' ? 'status' : 'alert'))} aria-label={label ?? LABELS[severity]}>
  <Icon name={ICONS[severity]} size={16} class="lead" />
  <div class="msg">{#if children}{@render children()}{:else if failed}{banner.message}{:else}{@html html}{/if}</div>
  {#if ondismiss}
    <IconButton icon="x" label={dismissLabel} size="sm" class="dismiss" onclick={dismiss} />
  {/if}
</div>
{/if}

<style>
  .banner {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2-5);
    padding: var(--space-2) var(--space-4) var(--space-2) var(--space-6);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    line-height: 1.45;
    border-bottom: 1px solid var(--border);
  }
  .preview {
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    padding-left: var(--space-4);
  }
  .banner :global(.lead) {
    flex: none;
    margin-top: 2px;
  }
  .msg {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
    padding: 1px 0;
  }
  .msg :global(p),
  .msg :global(ul),
  .msg :global(ol) {
    margin: 0;
  }
  .msg :global(p + p) {
    margin-top: var(--space-1);
  }
  .msg :global(a) {
    color: inherit;
    text-decoration: underline;
    font-weight: var(--weight-semibold);
  }
  .msg :global(code) {
    padding: 0 4px;
    border-radius: var(--radius-xs);
    background: color-mix(in srgb, currentColor 14%, transparent);
  }
  .info {
    background: var(--info-soft);
    color: var(--info);
  }
  .warning {
    background: var(--warn-soft);
    color: var(--warn);
  }
  .critical {
    background: var(--danger-solid);
    color: var(--on-danger);
    border-bottom-color: transparent;
  }
  .banner :global(.dismiss) {
    flex: none;
    margin: -3px -6px -3px 0;
    color: inherit;
  }
  @media (max-width: 900px) {
    .banner:not(.preview) {
      padding-left: var(--space-4);
    }
  }
</style>
