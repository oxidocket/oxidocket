<!-- SPDX-License-Identifier: MPL-2.0 -->

<script module>
  import { api } from '../lib/api.js';

  /** Where the documentation is, if this server says so (`docs_url`). */
  let asked;
  const root = () => (asked ??= api.get('/meta', { anyone: true }).then((m) => m?.docs_url ?? null, () => (asked = null)));
</script>

<script>
  // A link into the documentation, where this server has one.
  import { docsUrl } from '../routes/admin/lib/doctor.js';

  /** @type {{ path: string, children: import('svelte').Snippet }} */
  let { path, children } = $props();
  let href = $state(/** @type {string|null} */ (null));
  $effect(() => {
    root().then((r) => (href = docsUrl(path, r)));
  });
</script>

{#if href}<a {href} target="_blank" rel="noopener">{@render children()}</a>{/if}
