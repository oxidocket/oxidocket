<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A secret shown exactly once (a generated password), with the same
  // warning and copy affordance as new API tokens.
  import Icon from '../../../components/Icon.svelte';
  import IconButton from '../../../components/IconButton.svelte';
  import { copyText } from '../../../lib/clipboard.js';

  /** @type {{ secret: string, label?: string, note?: string, copied?: boolean }} */
  let { secret, label = 'Password', note = 'This is the only time the password is shown. Pass it on over a channel you trust; they can change it after signing in.', copied = $bindable(false) } = $props();
</script>

<div class="reveal">
  <div class="adm-note warn" role="note"><Icon name="alert" size={16} /> <span>{note}</span></div>
  <div class="adm-secret">
    <code aria-label={label}>{secret}</code>
    <IconButton icon={copied ? 'check' : 'copy'} label={copied ? 'Copied' : `Copy ${label.toLowerCase()}`} variant="secondary" onclick={async () => (copied = await copyText(secret, `${label} copied`))} />
  </div>
</div>

<style>
  .reveal {
    display: grid;
    gap: var(--space-3);
  }
</style>
