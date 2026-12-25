<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // What a ticket screen shows while the project's tickets are off, also at a
  // direct link to an issue or a board.
  import AreaOff from './AreaOff.svelte';

  /** @type {{ projectKey: string, name?: string, isAdmin?: boolean, level?: 1|2, onclose?: () => void }} */
  let props = $props();
</script>

<AreaOff area="tickets" {...props} />
