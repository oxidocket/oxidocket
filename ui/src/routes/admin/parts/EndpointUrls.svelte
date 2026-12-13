<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The URLs to register at the identity provider (redirect URI, or SAML
  // ACS URL, SP metadata URL and entity ID), each with a copy button.
  import IconButton from '../../../components/IconButton.svelte';
  import { copyText } from '../../../lib/clipboard.js';

  /** @type {{ kind: string, urls: { callback_url?: string|null, sp_entity_id?: string|null, sp_metadata_url?: string|null } }} */
  let { kind, urls } = $props();
</script>

{#snippet copyable(label, value)}
  <div class="url">
    <span class="k">{label}</span>
    <code>{value}</code>
    <IconButton icon="copy" label="Copy {label.toLowerCase()}" size="sm" onclick={() => copyText(value, `${label} copied`)} />
  </div>
{/snippet}

{#if urls.callback_url}{@render copyable(kind === 'saml' ? 'Reply (ACS) URL' : 'Redirect URI', urls.callback_url)}{/if}
{#if urls.sp_metadata_url}{@render copyable('SP metadata URL', urls.sp_metadata_url)}{/if}
{#if urls.sp_entity_id && urls.sp_entity_id !== urls.sp_metadata_url}{@render copyable('SP entity ID', urls.sp_entity_id)}{/if}

<style>
  .url {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
    font-size: var(--text-sm);
  }
  .url .k {
    flex: none;
    width: 130px;
    color: var(--text-muted);
  }
  .url code {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  @media (max-width: 640px) {
    .url {
      flex-wrap: wrap;
    }
    .url .k {
      width: 100%;
    }
  }
</style>
