<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The text of a page: Markdown with headings you can link to.
  import '../styles/page.css';
  import { untrack } from 'svelte';
  import Markdown from '../issues/Markdown.svelte';
  import { findSection, linkHeadings, linkPages, reachScrolling } from '../lib/pages/headings.js';

  /** `visitor`: see Markdown. @type {{ source: string, project?: string, headings?: import('../lib/pages/headings.js').Heading[], links?: boolean, visitor?: any[]|null }} */
  let { source, project = '', headings = $bindable([]), links = true, visitor = null } = $props();
  /** @type {HTMLElement} */ let root = $state();

  // The reading view may render again on its own (a mention became a chip),
  // so watch the document rather than the source.
  $effect(() => {
    if (!root || !links) return;
    const observer = new MutationObserver(prepare);
    function prepare() {
      const next = linkHeadings(root);
      linkPages(root);
      reachScrolling(root);
      observer.takeRecords(); // our own changes
      if (JSON.stringify(next) !== JSON.stringify(untrack(() => headings))) headings = next;
    }
    untrack(prepare);
    observer.observe(root, { childList: true, subtree: true });
    // What fits on a wide screen scrolls on a narrow one.
    const sizes = new ResizeObserver(() => reachScrolling(root));
    sizes.observe(root);
    return () => (observer.disconnect(), sizes.disconnect());
  });

  /** Go to the section an address names. @returns {boolean} whether there is one */
  export function goTo(hash) {
    const h = root && findSection(root, hash);
    if (!h) return false;
    h.scrollIntoView({ block: 'start' });
    h.tabIndex = -1;
    h.focus({ preventScroll: true });
    h.classList.remove('arrived');
    void h.offsetWidth; // start the animation again
    h.classList.add('arrived');
    return true;
  }
  /** What holds the paragraphs. */
  export const blocks = () => root?.querySelector('.markdown');
  /** The headings as they stand on the screen, for the table of contents. */
  export const element = () => root?.querySelector('.markdown');
  export const positions = () => headings.map((h) => findSection(root, h.slug)?.getBoundingClientRect().top ?? Infinity);
</script>

<div class="page-text" dir="auto" bind:this={root}>
  <Markdown {source} {project} {visitor} />
</div>
