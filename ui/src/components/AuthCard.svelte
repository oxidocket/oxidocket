<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The centred card on dotted "docket paper" used by the public account
  // screens (sign-up, the forced password change). Matches the sign-on page.
  import Logo from './Logo.svelte';
  import { instance } from '../state/instance.svelte.js';

  /** @type {{ title: string, lede?: string, children: import('svelte').Snippet }} */
  let { title, lede = '', children } = $props();
</script>

<div class="auth">
  <div class="backdrop" aria-hidden="true"></div>
  <main class="card">
    <Logo size={34} stamp name={instance.name} src={instance.logo_url} />
    <div class="intro">
      <h1>{title}</h1>
      {#if lede}<p>{lede}</p>{/if}
    </div>
    {@render children()}
  </main>
</div>

<style>
  .auth {
    position: relative;
    display: grid;
    place-items: center;
    min-height: 100dvh;
    padding: var(--space-6) var(--space-4);
    overflow: hidden;
  }
  .backdrop {
    position: absolute;
    inset: 0;
    background-image: radial-gradient(circle at 1px 1px, color-mix(in srgb, var(--accent) 30%, transparent) 1px, transparent 0);
    background-size: 22px 22px;
    mask-image: radial-gradient(ellipse 70% 55% at 50% 0%, #000 10%, transparent 75%);
    pointer-events: none;
  }
  .card {
    position: relative;
    display: grid;
    gap: var(--space-5);
    width: min(440px, 100%);
    padding: var(--space-8);
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--radius-xl);
    box-shadow: var(--shadow-3), var(--hairline-highlight);
  }
  .intro h1 {
    font-size: var(--text-3xl);
    letter-spacing: -0.03em;
  }
  .intro p {
    color: var(--text-muted);
    margin-top: var(--space-1);
  }
  /* Shared by the screens inside the card. */
  .card :global(.auth-form) {
    display: grid;
    gap: var(--space-4);
  }
  .card :global(.auth-error),
  .card :global(.auth-note) {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    padding: var(--space-2-5) var(--space-3);
    border-radius: var(--radius-sm);
    font-weight: var(--weight-medium);
  }
  .card :global(.auth-error) {
    background: var(--danger-soft);
    color: var(--danger);
  }
  .card :global(.auth-note) {
    background: var(--info-soft);
    color: var(--info);
  }
  .card :global(.auth-error .icon),
  .card :global(.auth-note .icon) {
    flex: none;
    margin-top: 3px;
  }
  .card :global(.auth-foot) {
    color: var(--text-muted);
    font-size: var(--text-sm);
    text-align: center;
  }
  @media (max-width: 480px) {
    .card {
      padding: var(--space-6) var(--space-5);
    }
  }
</style>
