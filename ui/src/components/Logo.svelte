<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The OxiDocket mark (single source: docs/brand/oxidocket-mark.svg, copied
  // here by docs/brand/build.rb) with an optional live-text wordmark.
  import raw from '../assets/oxidocket-mark.svg?raw';

  // Decorative inside the logo: the wordmark text (or the label) names it.
  const mark = raw
    .replace(/<title[^>]*>.*?<\/title>/s, '')
    .replace(/<!--.*?-->/gs, '')
    .replace(/role="img" aria-labelledby="[^"]*"/, 'aria-hidden="true" focusable="false"');

  import { isSafeUrl } from '../lib/format.js';

  /** `name` and `src` brand an instance: its name as the wordmark, its logo image instead of the mark. */
  /** @type {{ size?: number, wordmark?: boolean, stamp?: boolean, label?: string, name?: string, src?: string|null }} */
  let { size = 28, wordmark = true, stamp = false, name = 'OxiDocket', label = name, src = null } = $props();
  let broken = $state(false);
  const image = $derived(!broken && isSafeUrl(src) ? src : null);
</script>

<span class="logo" class:stamp style:--size="{size}px" role="img" aria-label={label}>
  {#if image}
    <img class="mark" src={image} alt="" onerror={() => (broken = true)} />
  {:else}
    <span class="mark">{@html mark}</span>
  {/if}
  {#if wordmark}<span class="word" aria-hidden="true">{name}</span>{/if}
</span>

<style>
  .logo {
    display: inline-flex;
    align-items: center;
    gap: calc(var(--size) * 0.28);
    min-width: 0;
    max-width: 100%;
    color: var(--text);
  }
  .mark {
    display: block;
    width: var(--size);
    height: var(--size);
    flex: none;
  }
  img.mark {
    object-fit: contain;
    border-radius: calc(var(--size) * 0.18);
  }
  .mark :global(svg) {
    display: block;
    width: 100%;
    height: 100%;
  }
  .word {
    font-family: var(--font-display);
    font-weight: var(--weight-bold);
    font-size: calc(var(--size) * 0.66);
    letter-spacing: -0.025em;
    line-height: 1.1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  /* The one orchestrated entrance: the ticket is stamped onto the page. */
  .stamp .mark {
    animation: stamp var(--dur-4) var(--ease-spring) both;
    animation-delay: 80ms;
  }
  .stamp .word {
    animation: settle var(--dur-4) var(--ease-out) both;
    animation-delay: 200ms;
  }
  @keyframes stamp {
    from {
      opacity: 0;
      transform: scale(1.35) rotate(-14deg);
    }
    60% {
      opacity: 1;
    }
  }
  @keyframes settle {
    from {
      opacity: 0;
      transform: translateX(-6px);
    }
  }
</style>
