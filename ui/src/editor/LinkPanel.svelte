<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // The address of a link, next to the text it is for.
  import IconButton from '../components/IconButton.svelte';
  import FieldPanel from './FieldPanel.svelte';
  import { linkAddress, openLink } from './linkAddress.js';

  /** `href`: the link at the caret, if any. `onset('')` removes it.
   * @type {{ href: string, style: string, onset: (href: string) => void, onclose: () => void }} */
  let { href, ...rest } = $props();
</script>

<FieldPanel
  title={href ? 'Edit link' : 'Add link'}
  label="Address"
  value={href}
  action={href ? 'Update' : 'Add'}
  placeholder="Paste or type an address"
  problem="Enter a web address, an email address or a path like /projects."
  remove={href ? 'Remove link' : ''}
  address
  read={linkAddress}
  {...rest}
>
  {#if href}<IconButton icon="external" size="sm" label="Open in a new tab" onclick={() => openLink(href)} />{/if}
</FieldPanel>
