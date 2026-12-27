<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The pages of an open PDF, one under the other, with page controls, zoom and
  // search. Only the pages in view are there; the others are empty space.
  import { tick, untrack } from 'svelte';
  import IconButton from '../components/IconButton.svelte';
  import Spinner from '../components/Spinner.svelte';
  import { hitsIn, MAX_HITS, readQuery } from './findText.js';
  import { arrange, GAP, MAX_ZOOM, MIN_ZOOM, pageAt, pagesToDraw, placeAt, topOf, zoomBy, zoomStep } from './pageLayout.js';
  import { MAX_PAGES } from './pdfDocument.js';
  import PdfPage from './PdfPage.svelte';
  import ViewerFrame from './ViewerFrame.svelte';

  /**
   * @type {{ doc: any, label: string, href: string, cut?: boolean, incomplete?: boolean, name?: string, full?: boolean, paused?: boolean, start?: number,
   *          onpage?: (index: number) => void, ontoggle: (e: MouseEvent) => void }}
   * `cut`: the document is only the beginning of the file. `incomplete`: it lacks something that the file shows. `name`: for its regions, no two alike. `paused`: the full-screen view shows it now.
   * `start`: the page to begin with, from 0. `ontoggle`: into or out of the full-screen view.
   */
  let { doc, label, href, cut = false, incomplete = false, name = label, full = false, paused = false, start = 0, onpage, ontoggle } = $props();

  const uid = $props.id();
  const noteId = $derived(incomplete && `${uid}-incomplete`);
  const EDGE = 10;
  const count = untrack(() => Math.min(doc.pageCount, MAX_PAGES));
  const first = untrack(() => doc.size);
  const clampPage = (index) => Math.min(Math.max(index, 0), count - 1);

  /** @type {HTMLElement} */ let scroller;
  let density = $state(globalThis.devicePixelRatio || 1);
  /** The sizes of the pages we have met. */
  let known = $state.raw([first]);
  /** @type {import('./pageLayout.js').Zoom} */ let zoom = $state.raw('width');
  /** What is in view. */
  let view = $state.raw({ top: 0, width: 0, height: 0 });
  let layout = $state.raw(untrack(() => arrange([first], count, 'width', 1)));
  let current = $state(untrack(() => clampPage(start)));

  // The place that stays where it is when sizes change: `at` pixels below the top.
  let hold = untrack(() => ({ place: { index: current, part: 0 }, at: GAP }));
  let middle = 0.5;
  // Where we scrolled to ourselves: that is no reason to look where we are.
  let expected = NaN;
  /** Counts the times that we have to scroll ourselves. */
  let moves = $state(0);
  // Runs while someone scrolls. Keys and wheels move smoothly, and WebKit ends
  // such a movement when anyone sets the place.
  const REST = 150;
  let scrolling;
  /** Pages whose size we met during that, and which would move what is in view. @type {Map<number, import('./pageLayout.js').Size>} */
  const late = new Map();
  // Someone pressed End. WebKit goes to where the end was then, and the last
  // pages may turn out larger on the way.
  let toEnd = false;
  /** @type {HTMLElement|undefined} */ let ending = $state();

  const drawn = $derived(paused || !view.width ? [] : pagesToDraw(layout, view.top, view.top + view.height));
  const spreadOf = (layout, width) => Math.max(layout.width + 2 * EDGE, width);
  const spread = $derived(spreadOf(layout, view.width));
  const scale = $derived(layout.scales[current]);

  /**
   * Change sizes without losing the place. We scroll only if someone `asked`
   * for another place, or if what is in view would move. With `patient` that
   * waits until nobody scrolls: then it changes nothing, and returns false.
   */
  function resize({ sizes = known, zoom: wanted = zoom, width = view.width, height = view.height }, { asked = false, patient = false } = {}) {
    if (asked) sizes = withLate(sizes);
    const next = arrange(sizes, count, wanted, Math.max(width - 2 * EDGE, 40));
    // At once, so that no other pages are drawn in between.
    const most = Math.max(0, next.height + (ending?.offsetHeight ?? 0) - height);
    const top = Math.min(Math.max(topOf(next, hold.place) - hold.at, 0), most);
    const stays = !asked && Math.abs(top - view.top) < 0.5 && spreadOf(next, width) === spread;
    if (patient && scrolling && !stays) return false;
    known = sizes;
    zoom = wanted;
    layout = next;
    view = { width, height, top };
    if (!stays) moves++;
    return true;
  }
  function withLate(sizes) {
    if (!late.size) return sizes;
    const all = sizes.slice();
    for (const [index, size] of late) all[index] = size;
    late.clear();
    return all;
  }
  function rested() {
    scrolling = undefined;
    if (toEnd) {
      toEnd = false;
      hold = { place: { index: count - 1, part: 1 }, at: 0 };
      turnTo(count - 1);
      resize({}, { asked: true });
    } else if (late.size) resize({ sizes: withLate(known) });
  }
  $effect(() => () => clearTimeout(scrolling));
  $effect(() => {
    void moves;
    untrack(settle);
  });
  /** Put the scroller where `view` says; also after it was moved in the page. */
  export function settle() {
    if (!view.width || !scroller) return;
    scroller.scrollTop = view.top;
    scroller.scrollLeft = middle * spread - view.width / 2;
    expected = scroller.scrollTop;
  }

  export function focus() {
    scroller?.focus({ preventScroll: true });
  }

  function scrolled() {
    // Closing a document scrolls it, and tells us when it is gone.
    if (!scroller?.clientHeight) return;
    const top = scroller.scrollTop;
    middle = (scroller.scrollLeft + view.width / 2) / spread;
    if (Math.abs(top - expected) < 2) return;
    expected = NaN;
    clearTimeout(scrolling);
    scrolling = setTimeout(rested, REST);
    view = { ...view, top };
    hold = { place: placeAt(layout, top), at: 0 };
    const atEnd = top + view.height >= layout.height - 2;
    turnTo(top <= 1 ? 0 : atEnd ? count - 1 : pageAt(layout, top + view.height * 0.4));
  }
  function turnTo(index) {
    if (index === current) return;
    current = index;
    entry = String(index + 1);
    onpage?.(index);
  }

  /** Watch the room there is. */
  function measure(node) {
    const observer = new ResizeObserver(() => {
      const { clientWidth: width, clientHeight: height } = node;
      if (width && (width !== view.width || height !== view.height)) resize({ width, height });
    });
    observer.observe(node);
    return () => observer.disconnect();
  }

  // ---- pages ------------------------------------------------------------
  let entry = $state(untrack(() => String(current + 1)));
  let said = $state('');
  /** Show the page at `index` from its top. */
  export function show(index) {
    toEnd = false;
    const to = clampPage(index);
    hold = { place: { index: to, part: 0 }, at: GAP };
    turnTo(to);
    entry = String(to + 1);
    resize({}, { asked: true });
  }
  function goTo(index) {
    show(index);
    said = `Page ${current + 1} of ${count}`;
  }
  function enter() {
    const n = Number.parseInt(entry, 10);
    if (Number.isNaN(n) || n === current + 1) entry = String(current + 1);
    else goTo(n - 1);
  }
  async function follow(target) {
    const index = await doc.pageOfLink(target);
    if (index !== null) goTo(index);
  }
  function sized(index, size) {
    const now = known[index] ?? first;
    if (now.width === size.width && now.height === size.height) return;
    const sizes = known.slice();
    sizes[index] = size;
    if (!resize({ sizes }, { patient: true })) late.set(index, size);
  }

  // ---- zoom -------------------------------------------------------------
  /** `at`: what stays in its place, in pixels below the top. */
  function zoomTo(next, at = 0) {
    hold = { place: placeAt(layout, view.top + at), at };
    resize({ zoom: next }, { asked: true });
  }
  const step = (direction) => zoomTo(zoomStep(scale, direction));
  /** Pinching on a touch pad arrives as a wheel with Ctrl. */
  function wheel(e) {
    toEnd = false;
    if (!e.ctrlKey) return;
    e.preventDefault();
    zoomTo(zoomBy(scale, Math.exp(-e.deltaY / 100)), e.clientY - scroller.getBoundingClientRect().top);
  }
  function key(e) {
    toEnd = e.key === 'End';
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    const wide = scroller.scrollWidth > scroller.clientWidth + 1;
    const does = {
      '+': () => step(1),
      '=': () => step(1),
      '-': () => step(-1),
      0: () => zoomTo('width'),
      // Some browsers would go back, away from a text that is being written.
      Backspace: () => {},
      ...(!wide && { ArrowRight: () => goTo(current + 1), ArrowLeft: () => goTo(current - 1) }),
    }[e.key];
    if (!does) return;
    e.preventDefault();
    e.stopPropagation();
    does();
  }

  // ---- search -----------------------------------------------------------
  let finding = $state(false);
  let query = $state('');
  let searching = $state(false);
  /** @type {import('./findText.js').Hit[]} */ let hits = $state.raw([]);
  /** @type {import('./findText.js').Hit|null} */ let found = $state.raw(null);
  /** @type {HTMLInputElement} */ let field = $state();
  let search = 0;
  let timer;
  const hitsByPage = $derived.by(() => {
    const pages = new Map();
    for (const h of hits) pages.get(h.page)?.push(h) ?? pages.set(h.page, [h]);
    return pages;
  });
  const outcome = $derived.by(() => {
    if (!readQuery(query)) return '';
    if (hits.length) return `${hits.indexOf(found) + 1} of ${hits.length}${hits.length === MAX_HITS ? '+' : ''}`;
    return searching ? 'Searching…' : 'Not found';
  });

  function typed() {
    clearTimeout(timer);
    timer = setTimeout(run, 200);
  }
  /** Look through the pages, from the one in view to the end and then from the beginning. */
  async function run() {
    clearTimeout(timer);
    const mine = ++search;
    const words = readQuery(query);
    hits = [];
    found = null;
    searching = !!words;
    if (!words) return;
    const from = current;
    const [before, after] = [[], []];
    for (let i = 0; i < count && before.length + after.length < MAX_HITS; i++) {
      const index = (from + i) % count;
      const text = await doc.textOf(index).catch(() => null);
      if (mine !== search) return;
      const here = text ? hitsIn(text, words, index, MAX_HITS - before.length - after.length) : [];
      if (!here.length) continue;
      (index < from ? before : after).push(...here);
      hits = [...before, ...after];
      if (!found) reveal(here[0]);
    }
    searching = false;
    said = hits.length ? `${hits.length} found` : 'Not found';
  }
  function reveal(hit) {
    found = hit;
    const { top, height } = view;
    const box = [layout.tops[hit.page], layout.tops[hit.page] + layout.sizes[hit.page].height];
    if (box[0] > top + height || box[1] < top) show(hit.page);
  }
  function next(by) {
    if (!hits.length) return void run();
    const index = (hits.indexOf(found) + by + hits.length) % hits.length;
    reveal(hits[index]);
    said = `${index + 1} of ${hits.length}, page ${hits[index].page + 1}`;
  }
  /** Bring the words themselves into view; their page is. */
  function bring(place) {
    if (!scroller) return;
    const box = scroller.getBoundingClientRect();
    if (place.top >= box.top + 8 && place.bottom <= box.bottom - 8 && place.left >= box.left && place.right <= box.right) return;
    scroller.scrollBy(place.left < box.left || place.right > box.right ? place.left - box.left - box.width / 3 : 0, place.top - box.top - box.height / 3);
  }
  async function toggleFind() {
    finding = !finding;
    if (finding) {
      await tick();
      field?.focus();
      if (query) run();
    } else closeFind();
  }
  function closeFind() {
    finding = false;
    search++;
    hits = [];
    found = null;
    searching = false;
    scroller.focus({ preventScroll: true });
  }
  function findKey(e) {
    if (e.key === 'Enter') {
      e.preventDefault();
      next(e.shiftKey ? -1 : 1);
    } else if (e.key === 'Escape') {
      // Only this closes, not the full-screen view.
      e.preventDefault();
      closeFind();
    } else return;
    e.stopPropagation();
  }
  $effect(() => () => {
    clearTimeout(timer);
    search++;
  });
</script>

<svelte:window onresize={() => (density = globalThis.devicePixelRatio || 1)} />

<ViewerFrame {label} {href} {full} tall={first.height / first.width} incomplete={noteId}>
  {#snippet pages()}
    <IconButton icon="chevron-left" size="sm" label="Previous page" tip={!full} disabled={current === 0} onclick={() => goTo(current - 1)} />
    <label class="entry">
      <span class="visually-hidden">Page</span>
      <input
        type="text"
        inputmode="numeric"
        autocomplete="off"
        maxlength="5"
        bind:value={entry}
        style:width="{String(count).length + 2.2}ch"
        onfocus={(e) => e.currentTarget.select()}
        onchange={enter}
        onkeydown={(e) => {
          if (e.key === 'Enter') (e.preventDefault(), enter());
          else if (e.key === 'Escape') entry = String(current + 1);
          else return;
          e.stopPropagation();
        }}
      />
    </label>
    <span class="count">of {count}</span>
    <IconButton icon="chevron-right" size="sm" label="Next page" tip={!full} disabled={current === count - 1} onclick={() => goTo(current + 1)} />
  {/snippet}
  {#snippet zoom()}
    <IconButton icon="minus" size="sm" label="Zoom out" tip={!full} disabled={scale <= MIN_ZOOM} onclick={() => step(-1)} />
    <span class="percent"><span class="visually-hidden">Zoom</span> {Math.round(scale * 100)}%</span>
    <IconButton icon="plus" size="sm" label="Zoom in" tip={!full} disabled={scale >= MAX_ZOOM} onclick={() => step(1)} />
    <IconButton icon="fit-width" size="sm" label="Fit to width" tip={!full} pressed={zoom === 'width'} onclick={() => zoomTo('width')} />
  {/snippet}
  {#snippet more()}
    <IconButton icon="search" size="sm" label="Search in this document" tip={!full} aria-expanded={finding} onclick={toggleFind} />
  {/snippet}
  {#snippet last()}
    <IconButton icon={full ? 'x' : 'maximize'} size="sm" label={full ? 'Close the full-screen view' : 'Full screen'} tip={!full} onclick={ontoggle} />
  {/snippet}
  {#snippet under()}
    {#if finding}
      <div class="find" role="search" aria-label="Search in {name}">
        <input type="text" aria-label="Search for" placeholder="Search in this document" autocomplete="off" spellcheck="false" bind:this={field} bind:value={query} oninput={typed} onkeydown={findKey} />
        <span class="outcome">{#if searching}<Spinner size={13} />{/if}{outcome}</span>
        <IconButton icon="arrow-up" size="sm" label="Previous match" tip={false} disabled={!hits.length} onclick={() => next(-1)} />
        <IconButton icon="arrow-down" size="sm" label="Next match" tip={false} disabled={!hits.length} onclick={() => next(1)} />
        <IconButton icon="x" size="sm" label="Close the search" tip={false} onclick={closeFind} />
      </div>
    {/if}
  {/snippet}

  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (it scrolls, by keyboard too) -->
  <div class="scroller" role="region" aria-label="Pages of {name}" aria-describedby={noteId || undefined} tabindex="0" data-autofocus data-pages bind:this={scroller} {@attach measure} onscroll={scrolled} onwheel={wheel} onpointerdown={() => (toEnd = false)} onkeydown={key}>
    <div class="pages" style:width="{spread}px" style:height="{layout.height}px">
      {#each drawn as index (index)}
        <div class="place" style:top="{layout.tops[index]}px" style:left="{(spread - layout.sizes[index].width) / 2}px">
          <PdfPage
            {doc}
            {index}
            {count}
            {density}
            size={layout.sizes[index]}
            distance={() => Math.abs(index - current)}
            hits={hitsByPage.get(index)}
            found={found?.page === index ? found : null}
            onsize={sized}
            ongoto={follow}
            onfound={bring}
          />
        </div>
      {/each}
    </div>
    {#if cut || count < doc.pageCount}
      <div class="cut" bind:this={ending}>The preview ends after {count} pages. <!-- Not on the way through the page: the focus would jump to the end. The bar has the same link. -->
        <a {href} download target="_blank" rel="noopener" tabindex={current === count - 1 ? 0 : -1}>Download the file</a> to read the rest.</div>
    {/if}
  </div>
  <p class="visually-hidden" role="status">{said}</p>
</ViewerFrame>

<style>
  .scroller {
    position: absolute;
    inset: 0;
    overflow: auto;
    /* The browser would move the pages once more after we did. */
    overflow-anchor: none;
  }
  .scroller:focus-visible {
    outline: none;
  }
  .pages,
  .place {
    position: relative;
    /* With reduced motion every element has a very short transition. A height
       that is not there yet would cut off the place we scroll to. */
    transition: none !important;
  }
  .place {
    position: absolute;
  }
  .entry input,
  .find input {
    height: 24px;
    padding: 0 var(--space-1);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-xs);
    background: var(--surface);
    color: var(--text);
    font: inherit;
  }
  .entry input {
    text-align: center;
  }
  .count,
  .percent,
  .outcome {
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .count {
    margin-left: var(--space-1);
  }
  .percent {
    min-width: 4.4ch;
    text-align: center;
  }
  .find {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    padding: var(--space-1) var(--space-1-5) var(--space-1) var(--space-2);
    border-bottom: 1px solid var(--border);
    color: var(--text-muted);
  }
  .find input {
    flex: 1;
    min-width: 0;
    height: 28px;
    padding: 0 var(--space-2);
  }
  .outcome {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    padding: 0 var(--space-1);
  }
  .cut {
    position: sticky;
    left: 0;
    margin: 0;
    padding: var(--space-2) var(--space-4) var(--space-5);
    color: var(--text-muted);
    text-align: center;
  }
  .cut a {
    color: var(--accent);
  }
  @media (pointer: coarse) {
    /* iOS zooms into fields with smaller text. */
    .entry input,
    .find input {
      height: 32px;
      font-size: 16px;
    }
  }
</style>
