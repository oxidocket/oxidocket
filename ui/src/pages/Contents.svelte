<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // "On this page": the headings of a long text, with the one you are at marked.
  /** @type {{ headings: import('../lib/pages/headings.js').Heading[], positions: () => number[], label?: boolean }} */
  let { headings, positions, label = true } = $props();
  const top = $derived(Math.min(...headings.map((h) => h.level)));
  let at = $state(-1);

  // The last heading that has passed under the top bar.
  const LINE = 120;
  $effect(() => {
    void headings;
    let raf = 0;
    const look = () => {
      raf = 0;
      const bottom = innerHeight + scrollY >= document.documentElement.scrollHeight - 2;
      const tops = positions();
      at = bottom && scrollY > 0 ? headings.length - 1 : tops.findLastIndex((y) => y < LINE);
    };
    const later = () => (raf ||= requestAnimationFrame(look));
    later();
    addEventListener('scroll', later, { passive: true });
    return () => (cancelAnimationFrame(raf), removeEventListener('scroll', later));
  });
</script>

<nav aria-label="On this page">
  {#if label}<p class="label" aria-hidden="true">On this page</p>{/if}
  <ol role="list">
    {#each headings as h, i (h.slug)}
      <li><a href="#{h.slug}" style:padding-left="{12 + 12 * Math.min(h.level - top, 3)}px" aria-current={i === at ? 'location' : undefined} dir="auto">{h.text}</a></li>
    {/each}
  </ol>
</nav>

<style>
  .label {
    margin: 0 0 var(--space-2);
    padding-left: 13px;
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
  }
  ol {
    margin: 0;
    padding: 0;
    border-left: 1px solid var(--border);
    list-style: none;
  }
  a {
    display: block;
    margin-left: -1px;
    padding: var(--space-1) 0;
    border-left: 2px solid transparent;
    color: var(--text-muted);
    font-size: var(--text-sm);
    line-height: 1.4;
    text-align: left;
    overflow-wrap: anywhere;
    text-decoration: none;
  }
  a:hover {
    color: var(--text);
  }
  a[aria-current] {
    border-color: var(--accent);
    color: var(--text);
  }
</style>
