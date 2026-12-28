<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A document over the whole window. A dialog and not the browser's full-screen
  // mode, which iPhones have only for videos.
  import Dialog from '../components/Dialog.svelte';
  import PdfView from './PdfView.svelte';

  /** `view`: the properties of the PdfView. `opener` gets the focus back.
   * @type {{ view: any, label: string, opener: () => HTMLElement|null, onclose: () => void }} */
  let { view, label, opener, onclose } = $props();
  let open = $state(true);
</script>

<Dialog bind:open title={label} bare side width={100_000} returnFocus={opener} {onclose}>
  <PdfView {...view} {label} full ontoggle={() => (open = false)} />
</Dialog>
