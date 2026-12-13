<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // Why a single sign-on attempt failed, read once from `?sso_error=` (the
  // parameter is then removed from the address bar). Self-contained so the
  // sign-on page only has to place it.
  import Icon from './Icon.svelte';
  import { takeSsoError } from '../lib/ssoErrors.js';

  let message = $state(takeSsoError());

  // After dismissing, carry on where people sign in.
  function dismiss() {
    message = null;
    document.querySelector('input[autocomplete="username"]')?.focus();
  }
</script>

{#if message}
  <div class="sso-error" role="alert">
    <Icon name="alert" size={16} />
    <span>{message}</span>
    <button type="button" class="close" aria-label="Dismiss" onclick={dismiss}><Icon name="x" size={14} /></button>
  </div>
{/if}

<style>
  .sso-error {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    padding: var(--space-2-5) var(--space-3);
    border-radius: var(--radius-sm);
    background: var(--danger-soft);
    color: var(--danger);
    font-weight: var(--weight-medium);
  }
  .sso-error > :global(.icon) {
    flex: none;
    margin-top: 3px;
  }
  .sso-error span {
    flex: 1;
  }
  .close {
    flex: none;
    display: grid;
    place-items: center;
    width: 22px;
    height: 22px;
    margin: 0;
    padding: 0;
    border: 0;
    border-radius: var(--radius-xs);
    background: none;
    color: inherit;
    cursor: pointer;
  }
  .close:hover {
    background: color-mix(in srgb, currentColor 12%, transparent);
  }
  .close:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 1px;
  }
</style>
