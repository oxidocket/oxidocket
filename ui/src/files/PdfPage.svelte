<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // One page of a document: its picture, the text over it, and its links. It
  // exists only while it is in view or next to it.
  import { onDestroy, untrack } from 'svelte';
  import { paintHits } from './highlights.js';
  import { canvasSize } from './pageLayout.js';
  import { empty, maxPixels } from './pdfDocument.js';

  /**
   * @type {{ doc: any, index: number, count: number, size: { width: number, height: number }, density: number,
   *          distance: () => number, hits?: import('./findText.js').Hit[], found?: import('./findText.js').Hit|null,
   *          onsize: (index: number, size: { width: number, height: number }) => void,
   *          ongoto: (target: any) => void, onfound: (place: DOMRect) => void }}
   * `size`: on the screen. `distance` from the reader, in pages. `hits`: what was searched for, `found` the one to show.
   */
  let { doc, index, count, size, density, distance, hits, found, onsize, ongoto, onfound } = $props();

  /** @type {HTMLElement} */ let paper;
  /** @type {HTMLElement} */ let layer;
  /** @type {HTMLCanvasElement|null} */ let canvas = null;
  let page = $state.raw(null);
  let drawn = $state(false);
  /** What is wrong with this page, for the reader. */
  let failed = $state('');
  let complete = $state(true);
  /** Other pages left too little for this one. */
  let crowded = $state(false);
  /** How often it was to be drawn anew for that, and for which of them it was. */
  let anew = $state(0);
  let made = 0;
  let text = $state.raw(null);
  let links = $state.raw([]);
  let gone = false;
  const closing = new AbortController();
  /** It takes long enough to say so. */
  let slow = $state(false);
  $effect(() => {
    if (drawn || failed) return void (slow = false);
    const wait = setTimeout(() => (slow = true), 500);
    return () => clearTimeout(wait);
  });

  const fail = (e) => {
    if (gone || e?.name === 'AbortError') return;
    console.warn(`Page ${index + 1} cannot be shown`, e);
    failed = e?.reason === 'slow' ? 'This page takes too long to draw.' : 'This page cannot be shown.';
  };

  untrack(() => doc.page(index)).then((loaded) => {
    if (gone) return;
    page = loaded;
    onsize(index, loaded.size);
  }, fail);

  const note = $derived.by(() => {
    if (!drawn) return '';
    if (failed) return 'This page could not be drawn again in this size, so it is less sharp. Download the file to see it better.';
    if (!complete) return 'This page is not complete: a part of it is damaged, or too much to draw. Download the file to see all of it.';
    return text && !text.whole ? 'Not all text of this page can be selected and found: there is too much. Download the file to have it all.' : '';
  });

  function again() {
    page.release();
    crowded = false;
    anew++;
  }
  /** The one in view needs what this one has. */
  function giveWay() {
    if (gone) return;
    // The old picture has to go first: it is what takes the memory.
    empty(canvas);
    drawn = false;
    again();
  }
  // It may have been read ahead, when others had used up what there is. The
  // page in view gets all it needs.
  const here = $derived(distance() === 0);
  $effect(() => {
    if (here && crowded) untrack(again);
  });
  const wanted = $derived(canvasSize(size, density, maxPixels()));
  $effect(() => {
    const { width, height } = wanted;
    const time = anew;
    if (!page || (canvas?.width === width && canvas.height === height && made === time)) return;
    const leaving = new AbortController();
    // While someone zooms, the old picture is stretched.
    const wait = setTimeout(async () => {
      try {
        const { canvas: next, complete: all, crowded: others } = await page.draw({ width, height }, distance, leaving.signal, giveWay);
        if (leaving.signal.aborted) return empty(next);
        complete = all;
        crowded = others;
        made = time;
        failed = '';
        next.setAttribute('role', 'presentation');
        canvas ? canvas.replaceWith(next) : paper.prepend(next);
        empty(canvas);
        canvas = next;
        drawn = true;
        if (text) page.release();
      } catch (e) {
        fail(e);
      }
    }, canvas && made === time ? 150 : 0);
    return () => {
      clearTimeout(wait);
      leaving.abort();
    };
  });

  // What can be seen comes first.
  let asked = false;
  $effect(() => {
    if (!drawn || asked) return;
    asked = true;
    page.text(layer, closing.signal).then((laid) => {
      if (gone) return;
      text = laid;
      // Its pictures are in the canvas now.
      page.release();
    }, (e) => gone || console.warn(`Page ${index + 1} has no text to select`, e));
    page.links().then((all) => !gone && (links = all), () => {});
  });

  $effect(() => {
    if (text && hits?.length) return paintHits(text, hits, found, untrack(() => onfound));
  });

  onDestroy(() => {
    gone = true;
    closing.abort();
    empty(canvas);
    page?.leave();
  });

  // Dragging over a place without text would select half of the page. A block
  // after the text catches the end of the selection, as in PDF.js's viewer.
  let selecting = $state(false);
</script>

<svelte:window onpointerup={() => (selecting = false)} onpointercancel={() => (selecting = false)} />

<div class="leaf" class:drawn role="group" aria-label="Page {index + 1} of {count}" bind:this={paper} style:width="{size.width}px" style:height="{size.height}px">
  <!-- No paragraphs: those get the margins of the text around it. -->
  <div class="busy" aria-live={distance() === 0 ? 'polite' : 'off'}>{#if slow}Drawing page {index + 1}…{/if}</div>
  {#if failed && !drawn}<div class="failed">{failed} Download the file to see it.</div>{/if}
  {#if note}<div class="partly">{note}</div>{/if}
  <!-- svelte-ignore a11y_no_static_element_interactions (only for selecting text with a pointer) -->
  <div class="text" class:selecting onpointerdown={() => (selecting = true)} style:--total-scale-factor={page ? (size.width / page.size.width) * page.unit : 1}>
    <div bind:this={layer}></div>
    <div class="end"></div>
  </div>
  {#each links as { href, target, style }, i (i)}
    {#if href}
      <a class="link" {href} {style} title={href} aria-label={href} target="_blank" rel="noopener noreferrer nofollow"></a>
    {:else}
      <button type="button" class="link" {style} aria-label="Go to the linked place" onclick={() => ongoto(target)}></button>
    {/if}
  {/each}
</div>

<style>
  /* Paper is white in both themes. */
  .leaf {
    position: absolute;
    background: #fff;
    color-scheme: only light;
    box-shadow: 0 0 0 1px rgb(0 0 0 / 0.08), 0 1px 4px rgb(0 0 0 / 0.18);
  }
  /* Else it shines through at the edges of a dark page. */
  .drawn {
    background: none;
  }
  .leaf > :global(canvas) {
    display: block;
    width: 100%;
    height: 100%;
  }
  .failed {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    margin: 0;
    padding: var(--space-4);
    color: #4b5d58;
    text-align: center;
  }
  .busy {
    position: absolute;
    inset: min(30%, 160px) 0 auto;
    margin: 0;
    color: #4b5d58;
    text-align: center;
  }
  .partly {
    position: absolute;
    inset: auto 0 0;
    z-index: 2;
    margin: 0;
    padding: var(--space-2) var(--space-3);
    background: #fff6dd;
    color: #4a3a05;
    font-size: var(--text-sm);
    line-height: 1.4;
    text-align: center;
  }
  /* The text layer, after PDF.js's own style sheet. */
  .text,
  .text > :global(div) {
    position: absolute;
    inset: 0;
    transform-origin: 0 0;
  }
  .text {
    overflow: clip;
    line-height: 1;
    letter-spacing: normal;
    word-spacing: normal;
    text-align: initial;
    -webkit-text-size-adjust: none;
    text-size-adjust: none;
    forced-color-adjust: none;
    --scale-round-x: 1px;
    --scale-round-y: 1px;
  }
  .text > :global([data-main-rotation='90']) {
    transform: rotate(90deg) translateY(-100%);
  }
  .text > :global([data-main-rotation='180']) {
    transform: rotate(180deg) translate(-100%, -100%);
  }
  .text > :global([data-main-rotation='270']) {
    transform: rotate(270deg) translateX(-100%);
  }
  .text :global(:is(span, br)) {
    --font-height: 0;
    --scale-x: 1;
    --rotate: 0deg;
    position: absolute;
    z-index: 1;
    color: transparent;
    font-size: calc(var(--total-scale-factor) * var(--min-font-size) * var(--font-height));
    white-space: pre;
    cursor: text;
    transform: rotate(var(--rotate)) scaleX(var(--scale-x)) scale(calc(1 / var(--min-font-size)));
    transform-origin: 0 0;
    user-select: text;
    -webkit-user-select: text;
  }
  .text :global(::selection) {
    background: rgb(15 125 85 / 0.32);
    color: transparent;
  }
  .text :global(br::selection) {
    background: transparent;
  }
  :global(::highlight(pdf-hits)) {
    background-color: rgb(242 166 0 / 0.35);
  }
  :global(::highlight(pdf-found)) {
    background-color: rgb(231 102 36 / 0.6);
  }
  .text > .end {
    top: 100%;
    cursor: default;
    user-select: none;
    -webkit-user-select: none;
  }
  .selecting > .end {
    top: 0;
  }
  .link {
    position: absolute;
    z-index: 2;
    padding: 0;
    border: 0;
    border-radius: 2px;
    background: transparent;
    cursor: pointer;
  }
  .link:hover {
    background: rgb(15 125 85 / 0.14);
  }
  .link:focus-visible {
    outline: 2px solid #0c7650;
  }
</style>
