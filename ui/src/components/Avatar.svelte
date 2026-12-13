<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  import { initials, hueFor, isSafeUrl } from '../lib/format.js';

  /** @type {{ user?: { id?: string, username?: string, display_name?: string, avatar_url?: string|null } | null,
   *           size?: number, decorative?: boolean }} */
  let { user, size = 28, decorative = false } = $props();

  const name = $derived(user?.display_name || user?.username || 'Unknown');
  let broken = $state(false);
  const src = $derived(!broken && isSafeUrl(user?.avatar_url) ? user.avatar_url : null);
</script>

<span
  class="avatar"
  style:--size="{size}px"
  style:--hue={hueFor(user?.id ?? name)}
  role={decorative ? undefined : 'img'}
  aria-label={decorative ? undefined : name}
  aria-hidden={decorative || undefined}
>
  {#if src}
    <img {src} alt="" onerror={() => (broken = true)} />
  {:else}
    <span class="initials">{initials(name)}</span>
  {/if}
</span>

<style>
  .avatar {
    display: inline-grid;
    place-items: center;
    flex: none;
    width: var(--size);
    height: var(--size);
    border-radius: var(--radius-full);
    overflow: hidden;
    background: hsl(var(--hue) 32% 26%);
    color: hsl(var(--hue) 55% 86%);
    box-shadow: inset 0 0 0 1px rgb(255 255 255 / 0.06);
    font-family: var(--font-display);
    font-weight: var(--weight-semibold);
    font-size: calc(var(--size) * 0.4);
    letter-spacing: 0.01em;
    user-select: none;
  }
  :global(:root[data-theme='light']) .avatar {
    background: hsl(var(--hue) 45% 87%);
    color: hsl(var(--hue) 55% 24%);
    box-shadow: inset 0 0 0 1px rgb(0 0 0 / 0.05);
  }
  img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
</style>
