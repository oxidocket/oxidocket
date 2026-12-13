<!-- SPDX-License-Identifier: MPL-2.0 -->

<script>
  // A side sheet for details (a user, a job): Dialog's `side` variant, so it
  // shares Dialog's open/close, focus return and Escape handling.
  import Dialog from './Dialog.svelte';

  /**
   * @type {{ open?: boolean, title: string, description?: string, width?: number, onclose?: () => void,
   *          children?: import('svelte').Snippet, footer?: import('svelte').Snippet, header?: import('svelte').Snippet }}
   */
  let { open = $bindable(false), title, description, width = 520, onclose, children, footer, header } = $props();
</script>

<Dialog bind:open side {width} {title} {description} {onclose} {header} {footer} class="drawer">
  {@render children?.()}
</Dialog>
