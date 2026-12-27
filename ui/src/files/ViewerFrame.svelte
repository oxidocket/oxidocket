<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The frame of a preview: a bar with the name of the file, room for the
  // controls, and the document below. It is there before the document is, so
  // that nothing moves when the document comes.
  import Icon from '../components/Icon.svelte';
  import { extensionOf } from '../lib/fileNames.js';
  import { tooltip } from '../lib/tooltip.js';

  /**
   * @type {{ label: string, href: string, full?: boolean, tall?: number, incomplete?: string|false,
   *          pages?: import('svelte').Snippet, zoom?: import('svelte').Snippet, more?: import('svelte').Snippet, last?: import('svelte').Snippet,
   *          under?: import('svelte').Snippet, children: import('svelte').Snippet }}
   * `incomplete`: say that the document lacks something of the file, in an element with this id.
   * `href`: the file itself, to download. `tall`: height of a page for a width of 1.
   */
  let { label, href, full = false, tall = Math.SQRT2, incomplete = false, pages, zoom, more, last, under, children } = $props();
</script>

<div class="viewer" class:full>
  <div class="bar">
    <div class="name">
      <span class="md-file-type">{extensionOf(label)}</span>
      <span class="label" title={label}>{label}</span>
    </div>
    <div class="group pages">{@render pages?.()}</div>
    <div class="group zoom">{@render zoom?.()}</div>
    <div class="group more">
      {@render more?.()}
      <a class="download" {href} download target="_blank" rel="noopener" aria-label="Download {label}" {@attach tooltip(full ? '' : 'Download')}>
        <Icon name="download" size={16} />
      </a>
      {@render last?.()}
    </div>
  </div>
  {@render under?.()}
  {#if incomplete}
    <!-- No paragraph: those get the margins of the text around it. -->
    <div class="incomplete" id={incomplete}>
      This preview lacks something, such as a chart or a form field.
      <a {href} download target="_blank" rel="noopener">Download the file</a> to see all of it.
    </div>
  {/if}
  <div class="body" style:--tall={tall}>{@render children()}</div>
</div>

<style>
  .incomplete {
    flex: none;
    margin: 0;
    padding: var(--space-1-5) var(--space-2);
    border-bottom: 1px solid var(--border);
    color: var(--text-muted);
    line-height: 1.45;
  }
  .incomplete a {
    color: var(--accent);
  }
  .viewer {
    container-type: inline-size;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--surface-2);
    font-size: var(--text-sm);
    line-height: var(--leading-normal);
  }
  .bar {
    flex: none;
    display: grid;
    grid-template: 'name pages zoom more' var(--control-md) / minmax(0, 1fr) auto auto auto;
    align-items: center;
    gap: 0 var(--space-3);
    padding: var(--space-1) var(--space-1-5) var(--space-1) var(--space-2);
    border-bottom: 1px solid var(--border);
  }
  .name {
    grid-area: name;
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
  }
  .name .md-file-type {
    min-width: 34px;
    height: 24px;
  }
  .label {
    overflow: hidden;
    color: var(--text);
    font-weight: var(--weight-medium);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .group {
    display: flex;
    align-items: center;
    gap: 2px;
    color: var(--text-muted);
  }
  .pages {
    grid-area: pages;
  }
  .zoom {
    grid-area: zoom;
  }
  .more {
    grid-area: more;
    justify-self: end;
  }
  .download {
    display: grid;
    place-items: center;
    width: var(--control-sm);
    height: var(--control-sm);
    border-radius: var(--radius-sm);
    color: var(--text-muted);
  }
  .download:hover {
    background: var(--surface-3);
    color: var(--text);
  }
  /* Not enough room for all of it in one row. */
  @container (max-width: 620px) {
    .bar {
      grid-template: 'name name more' var(--control-md) 'pages . zoom' var(--control-md) / auto minmax(0, 1fr) auto;
    }
  }
  @container (max-width: 330px) {
    .bar {
      grid-template: 'name more' var(--control-md) 'pages pages' var(--control-md) / minmax(0, 1fr) auto;
      gap: 0;
      padding-inline: var(--space-1);
    }
    /* In line with the arrows below. */
    .name {
      padding-left: var(--space-1-5);
    }
    .name .md-file-type,
    .zoom {
      display: none;
    }
  }
  .body {
    position: relative;
    height: min((100cqw - 20px) * var(--tall) + 24px, 72vh, 680px);
    min-height: 120px;
    background: var(--surface-3);
  }
  /* Around the pages: they would hide the outline of what scrolls. */
  .body:has(> :global([data-pages]:focus-visible))::after {
    content: '';
    position: absolute;
    inset: 0;
    z-index: 3;
    outline: 2px solid var(--focus);
    outline-offset: -2px;
    pointer-events: none;
  }
  :global([data-theme='dark']) .body {
    background: var(--overlay);
  }
  .full {
    height: 100%;
    border: 0;
    border-radius: 0;
  }
  .full .body {
    flex: 1;
    height: auto;
    min-height: 0;
  }
  @media (pointer: coarse) {
    .bar {
      --control-sm: 36px;
      --control-md: 40px;
    }
  }
</style>
